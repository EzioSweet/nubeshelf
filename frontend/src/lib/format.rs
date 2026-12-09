//! Display helpers for a listing: how a size, a date and a kind are shown.
//!
//! Pure and Chinese, so the copy is one place and the formatting is testable without a DOM.
//! Nothing here decides *what* to show — only how a value the server already sent reads to a
//! person. Dates take an explicit east offset in minutes (the browser-zone adaptation belongs
//! to the component layer, which hands the visitor's own offset in).

use crate::types::ItemKind;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

/// The units a byte count is scaled through; 1024-based, as file managers conventionally are.
const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];

fn trim_zero(text: &str) -> &str {
    text.strip_suffix(".0").unwrap_or(text)
}

/// A byte count as a short label, or `""` when there is no size to show.
///
/// A folder reports `None`, and printing `0 B` for one would be a claim the drive never made.
pub fn format_size(bytes: Option<u64>) -> String {
    let Some(bytes) = bytes else {
        return String::new();
    };
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    // Bytes are whole; a scaled value gets one decimal, and a whole one does not get a `.0`.
    // Scaling is by powers of two, so values like 1.25 are exact binary fractions:
    // JavaScript's `toFixed(1)` rounds those half up ("1.3"), where Rust's `{:.1}` formatting
    // rounds half to even ("1.2"). Round the tenths explicitly to keep the TS behaviour.
    let text = if unit == 0 {
        bytes.to_string()
    } else {
        let tenths = (value * 10.0).round();
        trim_zero(&format!("{:.1}", tenths / 10.0)).to_string()
    };
    format!("{text} {}", UNITS[unit])
}

/// Whether a saved row (收藏 / 最近访问) came back with its name and path hidden.
///
/// The server blanks both fields when the row's directory carries a `.password` this browser
/// has not unlocked. An empty name is therefore a fact about the lock, not a missing value.
pub fn is_hidden_row(name: &str, path: &str) -> bool {
    name.is_empty() && path.is_empty()
}

/// What a hidden row says instead of a name.
pub const HIDDEN_ROW_LABEL: &str = "已加锁目录中的文件";

/// What a hidden row says instead of a path.
pub const HIDDEN_ROW_HINT: &str = "解锁所在目录后即可看到文件名";

/// The site logo as an image URL, or `None` when the value is not one.
///
/// Two spellings count as an address: an absolute `http(s)` URL, and a root-relative path
/// (`/logo.png`, but not `//host/path`). Any other scheme (`javascript:`, `data:`) is refused
/// outright — the value ends up in an `img src`.
pub fn logo_image(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.starts_with('/') {
        if trimmed.starts_with("//") {
            None
        } else {
            Some(trimmed.to_string())
        }
    } else if trimmed
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
        || trimmed
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
    {
        Some(trimmed.to_string())
    } else {
        None
    }
}

/// The visitor's own zone, minutes east of UTC — the component layer's half
/// of [`format_date`] / [`format_ago`] (JS `Date.getTimezoneOffset` counts
/// west, hence the sign). One definition shared by every list surface, so a
/// whole listing computes it once per render (in `FileList` / the panels)
/// and hands the same value to every row instead of rebuilding it per card.
#[cfg(target_arch = "wasm32")]
pub fn east_offset_minutes() -> i32 {
    -(js_sys::Date::new_0().get_timezone_offset() as i32)
}

/// Off the host there is no browser zone to read; `0` (UTC) keeps the pure
/// helpers deterministic in tests.
#[cfg(not(target_arch = "wasm32"))]
pub fn east_offset_minutes() -> i32 {
    0
}

fn format_in_offset(instant: OffsetDateTime, east_offset_minutes: i32) -> String {
    // Shift the absolute instant, then read the fields of the UTC representation: adding a
    // `Duration` to an `OffsetDateTime` keeps its original offset, so the wall-clock fields
    // would not move. Going through unix nanos makes the target zone explicit.
    let nanos = instant.unix_timestamp_nanos() + i128::from(east_offset_minutes) * 60_000_000_000;
    match OffsetDateTime::from_unix_timestamp_nanos(nanos) {
        Ok(shifted) => format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            shifted.year(),
            shifted.month() as u8,
            shifted.day(),
            shifted.hour(),
            shifted.minute()
        ),
        Err(_) => String::new(),
    }
}

/// An ISO timestamp as `YYYY-MM-DD HH:MM` in the zone `east_offset_minutes` east of UTC.
///
/// An unparseable value yields `""` — the drive passes Graph's strings through, and a listing
/// must not break over one odd item.
pub fn format_date_at(iso: &str, east_offset_minutes: i32) -> String {
    match OffsetDateTime::parse(iso, &Rfc3339) {
        Ok(instant) => format_in_offset(instant, east_offset_minutes),
        Err(_) => String::new(),
    }
}

/// [`format_date_at`] over an optional timestamp: `None` (the drive reported no date) is `""`.
pub fn format_date(iso: Option<&str>, east_offset_minutes: i32) -> String {
    match iso {
        Some(iso) => format_date_at(iso, east_offset_minutes),
        None => String::new(),
    }
}

/// A media clock as `m:ss`, or `h:mm:ss` past an hour.
///
/// `""` for nothing to show — an unknown duration must not read as "0:00".
pub fn format_clock(seconds: Option<f64>) -> String {
    match seconds {
        Some(seconds) if seconds.is_finite() && seconds >= 0.0 => {
            let total = seconds.floor() as u64;
            let hours = total / 3600;
            let minutes = (total % 3600) / 60;
            let secs = total % 60;
            if hours == 0 {
                format!("{minutes}:{secs:02}")
            } else {
                format!("{hours}:{minutes:02}:{secs:02}")
            }
        }
        _ => String::new(),
    }
}

/// An epoch-milliseconds timestamp as a Chinese relative label.
///
/// `now_ms` is a parameter rather than a clock read so the boundaries are testable — and so a
/// caller that renders a whole list cannot have each row compute a slightly different "now".
/// Past a week the label falls back to the date at `east_offset_minutes`; a future timestamp
/// reads as 刚刚 rather than a negative count.
pub fn format_ago(epoch_ms: i64, now_ms: i64, east_offset_minutes: i32) -> String {
    let diff_ms = i128::from(now_ms) - i128::from(epoch_ms);
    let seconds: i128 = if diff_ms <= 0 { 0 } else { diff_ms / 1000 };
    if seconds < 60 {
        "刚刚".to_string()
    } else if seconds < 3600 {
        format!("{} 分钟前", seconds / 60)
    } else if seconds < 86_400 {
        format!("{} 小时前", seconds / 3600)
    } else if seconds < 604_800 {
        format!("{} 天前", seconds / 86_400)
    } else {
        match OffsetDateTime::from_unix_timestamp_nanos(i128::from(epoch_ms) * 1_000_000) {
            Ok(instant) => format_in_offset(instant, east_offset_minutes),
            Err(_) => String::new(),
        }
    }
}

/// The icon per kind. Emoji, because no icon font dependency is added.
pub fn kind_icon(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Folder => "📁",
        ItemKind::Image => "🖼️",
        ItemKind::Video => "🎬",
        ItemKind::Audio => "🎵",
        ItemKind::File => "📄",
    }
}

/// The icon for a kind that may not be one of the five the listing uses.
///
/// `Favorite.kind` and `Recent.kind` are free strings on the wire, so a row saved by anything
/// that is not this frontend can name a kind the drive never produces. An unknown kind gets
/// the document icon rather than an empty cell.
pub fn kind_icon_for(kind: &str) -> &'static str {
    match kind {
        "folder" => kind_icon(ItemKind::Folder),
        "image" => kind_icon(ItemKind::Image),
        "video" => kind_icon(ItemKind::Video),
        "audio" => kind_icon(ItemKind::Audio),
        _ => kind_icon(ItemKind::File),
    }
}

/// The Chinese name per kind, used as the accessible label behind each icon.
pub fn kind_label(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Folder => "文件夹",
        ItemKind::Image => "图片",
        ItemKind::Video => "视频",
        ItemKind::Audio => "音频",
        ItemKind::File => "文件",
    }
}

/// [`kind_label`] for a free-string kind; unknown kinds read as 文件, like [`kind_icon_for`].
pub fn kind_label_for(kind: &str) -> &'static str {
    match kind {
        "folder" => kind_label(ItemKind::Folder),
        "image" => kind_label(ItemKind::Image),
        "video" => kind_label(ItemKind::Video),
        "audio" => kind_label(ItemKind::Audio),
        _ => kind_label(ItemKind::File),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ItemKind;

    #[test]
    fn format_size_cases() {
        assert_eq!(format_size(None), "");
        assert_eq!(format_size(Some(0)), "0 B");
        assert_eq!(format_size(Some(1)), "1 B");
        assert_eq!(format_size(Some(1023)), "1023 B");
        assert_eq!(format_size(Some(1024)), "1 KB");
        assert_eq!(format_size(Some(1536)), "1.5 KB");
        assert_eq!(format_size(Some(1024 * 1024)), "1 MB");
        assert_eq!(format_size(Some(1024 * 1024 * 1024)), "1 GB");
        assert_eq!(format_size(Some(1024u64.pow(4))), "1 TB");
        assert_eq!(format_size(Some(1536 * 1024)), "1.5 MB");
        assert_eq!(
            format_size(Some(1024 * 1024 * 100 + 1024 * 1024 * 50)),
            "150 MB"
        );
        assert_eq!(format_size(Some(2 * 1024 * 1024)), "2 MB");
        // Exact binary halves round half-up like JS `toFixed(1)`, not half-to-even:
        // 1280 B = 1.25 KB -> "1.3 KB" (Rust's `{:.1}` alone would give "1.2").
        assert_eq!(format_size(Some(1280)), "1.3 KB");
        assert_eq!(format_size(Some(2304)), "2.3 KB");
    }

    #[test]
    fn format_clock_cases() {
        // Brief-verbatim cases.
        assert_eq!(format_clock(Some(3661.9)), "1:01:01");
        assert_eq!(format_clock(Some(f64::NAN)), "");
        assert_eq!(format_clock(None), "");
        assert_eq!(format_clock(Some(f64::INFINITY)), "");
        assert_eq!(format_clock(Some(-1.0)), "");
        assert_eq!(format_clock(Some(0.0)), "0:00");
        assert_eq!(format_clock(Some(9.0)), "0:09");
        assert_eq!(format_clock(Some(65.0)), "1:05");
        assert_eq!(format_clock(Some(599.9)), "9:59");
        assert_eq!(format_clock(Some(3600.0)), "1:00:00");
        assert_eq!(format_clock(Some(3725.0)), "1:02:05");
        assert_eq!(format_clock(Some(7325.0)), "2:02:05");
    }

    #[test]
    fn format_date_at_cases() {
        // Brief-verbatim case: 00:33Z at UTC+8 is 08:33 the same day.
        assert_eq!(
            format_date_at("2024-06-01T00:33:00Z", 480),
            "2024-06-01 08:33"
        );
        assert_eq!(
            format_date_at("2024-06-01T12:33:00Z", 0),
            "2024-06-01 12:33"
        );
        // Negative offset crosses back over midnight.
        assert_eq!(
            format_date_at("2024-06-01T00:33:00Z", -300),
            "2024-05-31 19:33"
        );
        // An explicit non-Z offset in the input is honoured before conversion.
        assert_eq!(
            format_date_at("2024-06-01T08:33:00+08:00", 0),
            "2024-06-01 00:33"
        );
        assert_eq!(format_date_at("not a date", 480), "");
        assert_eq!(format_date_at("", 480), "");
        // Single-digit fields stay zero-padded: 2024-01-05 04:07.
        assert_eq!(
            format_date_at("2024-01-05T04:07:00Z", 0),
            "2024-01-05 04:07"
        );
    }

    #[test]
    fn format_ago_cases() {
        const NOW: i64 = 1_700_000_000_000;
        const MIN: i64 = 60_000;
        const HOUR: i64 = 3_600_000;
        const DAY: i64 = 86_400_000;
        assert_eq!(format_ago(NOW, NOW, 0), "刚刚");
        assert_eq!(format_ago(NOW - 59_000, NOW, 0), "刚刚");
        assert_eq!(format_ago(NOW - MIN, NOW, 0), "1 分钟前");
        assert_eq!(format_ago(NOW - 59 * MIN, NOW, 0), "59 分钟前");
        assert_eq!(format_ago(NOW - HOUR, NOW, 0), "1 小时前");
        assert_eq!(format_ago(NOW - 23 * HOUR, NOW, 0), "23 小时前");
        assert_eq!(format_ago(NOW - DAY, NOW, 0), "1 天前");
        assert_eq!(format_ago(NOW - 6 * DAY, NOW, 0), "6 天前");
        // Past a week: falls back to the date (2023-11-07 22:13:20Z at offset 0).
        assert_eq!(format_ago(NOW - 7 * DAY, NOW, 0), "2023-11-07 22:13");
        // Same instant at UTC+8.
        assert_eq!(format_ago(NOW - 7 * DAY, NOW, 480), "2023-11-08 06:13");
        assert_eq!(format_ago(NOW - (2 * HOUR - 1000), NOW, 0), "1 小时前");
        assert_eq!(format_ago(NOW + 5 * MIN, NOW, 0), "刚刚");
    }

    #[test]
    fn kind_icon_and_label_cases() {
        let kinds = [
            ItemKind::Folder,
            ItemKind::Image,
            ItemKind::Video,
            ItemKind::Audio,
            ItemKind::File,
        ];
        let icons: Vec<&str> = kinds.iter().map(|k| kind_icon(*k)).collect();
        assert!(icons.iter().all(|i| !i.is_empty()));
        let mut dedup = icons.clone();
        dedup.sort();
        dedup.dedup();
        assert_eq!(dedup.len(), kinds.len());
        for kind in kinds {
            assert!(!kind_label(kind).is_empty());
        }
        assert_eq!(kind_label(ItemKind::Folder), "文件夹");
        assert_eq!(kind_label(ItemKind::Video), "视频");
        assert_eq!(kind_icon_for("video"), kind_icon(ItemKind::Video));
        assert_eq!(kind_icon_for("hologram"), kind_icon(ItemKind::File));
        assert_eq!(kind_icon_for(""), kind_icon(ItemKind::File));
    }

    #[test]
    fn logo_image_cases() {
        assert_eq!(
            logo_image("https://cdn.example.com/logo.png"),
            Some("https://cdn.example.com/logo.png".to_string())
        );
        assert_eq!(
            logo_image("http://10.0.0.5:8080/a.png"),
            Some("http://10.0.0.5:8080/a.png".to_string())
        );
        assert_eq!(
            logo_image("  https://example.com/x.png  "),
            Some("https://example.com/x.png".to_string())
        );
        assert_eq!(logo_image("/logo.png"), Some("/logo.png".to_string()));
        for text in ["", "   ", "🗂️", "云", "My Drive"] {
            assert_eq!(logo_image(text), None, "text={text}");
        }
        for hostile in [
            "javascript:alert(1)",
            "data:text/html;base64,PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==",
            "//evil.example/logo.png",
            "HTTPSX://example/logo.png",
        ] {
            assert_eq!(logo_image(hostile), None, "hostile={hostile}");
        }
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn east_offset_is_zero_off_wasm() {
        assert_eq!(east_offset_minutes(), 0);
    }

    #[test]
    fn hidden_row_cases() {
        assert!(is_hidden_row("", ""));
        assert!(!is_hidden_row("a.mp4", "/相册/a.mp4"));
        assert!(!is_hidden_row("", "/相册/a.mp4"));
        assert!(!is_hidden_row("a.mp4", ""));
        assert!(!HIDDEN_ROW_LABEL.is_empty());
        assert!(HIDDEN_ROW_HINT.contains("解锁"));
    }
}
