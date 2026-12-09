//! Which viewer a listing entry gets, and how the overlay describes it.
//!
//! A port of the old Solid `components/viewer/preview.ts`. Both halves are
//! decisions the overlay must make before it renders anything, and both are
//! pure: no DOM, no router. `BrowserView` already reads `?preview=` through
//! the router (`route::preview_path_from_query`); the overlay hands an
//! `Item` to [`viewer_for`].
//!
//! The query is the *only* record that a preview is open, and the listing
//! entry behind it ([`find_item`]) is the only source for the caption, the
//! saved progress — a deep link whose
//! directory never listed falls back to what the *suffix* implies
//! ([`viewer_for_path`]) and to an id-less snapshot whose writes the gates
//! below refuse.

use crate::api::ApiError;
use crate::lib::path::{display_name, same_name};
use crate::types::{Item, ItemKind, Progress};

/// The overlay's five states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewerKind {
    Image,
    Video,
    Audio,
    Pdf,
    Text,
}

/// Whether a listing entry should ask `/api/thumb` for a card thumbnail:
/// only images and videos (spec §7.3). The endpoint 404s when the drive has
/// no thumbnail, and the caller handles that fallback to the icon.
pub fn wants_thumbnail(kind: ItemKind) -> bool {
    matches!(kind, ItemKind::Image | ItemKind::Video)
}

/// The extension fallback table, in check order. Deliberately short: only
/// suffixes a browser `<img>`/`<video>`/`<audio>` can actually play, plus
/// PDF.
///
/// `.svg` is **not** an image here on purpose: in proxy mode the backend
/// downgrades a scriptable type to `text/plain` and sandboxes it, so an
/// `<img>` of it cannot render — showing it as text is the truth. A `.svg`
/// that a real listing tags `image` still goes to the lightbox via `kind`.
///
/// `.ts` is **not** a video for the same kind of reason: to a player it is
/// MPEG-TS, to anyone with a code folder it is TypeScript. A real MPEG-TS
/// still plays when the drive tags it `video`, because [`viewer_for`]
/// consults `kind` first.
const VIEWER_BY_EXTENSION: &[(&[&str], ViewerKind)] = &[
    (
        &[
            ".jpg", ".jpeg", ".png", ".gif", ".webp", ".bmp", ".avif", ".heic", ".heif", ".ico",
            ".tif", ".tiff",
        ],
        ViewerKind::Image,
    ),
    (
        &[
            ".mp4", ".m4v", ".mov", ".webm", ".mkv", ".avi", ".wmv", ".flv", ".mpg", ".mpeg",
            ".3gp",
        ],
        ViewerKind::Video,
    ),
    (
        &[
            ".mp3", ".m4a", ".aac", ".wav", ".flac", ".ogg", ".oga", ".opus", ".wma", ".amr",
            ".mid", ".midi",
        ],
        ViewerKind::Audio,
    ),
    (&[".pdf"], ViewerKind::Pdf),
];

fn viewer_by_extension(name: &str) -> Option<ViewerKind> {
    let lower = name.to_lowercase();
    for (extensions, viewer) in VIEWER_BY_EXTENSION {
        if extensions
            .iter()
            .any(|extension| lower.ends_with(extension))
        {
            return Some(*viewer);
        }
    }
    // Compressed archives are binary containers, never text: reading one
    // through the text preview only ever showed garbage (or a 413 past
    // the size cap). They — and every other unrecognised suffix — have
    // no viewer; the listing downloads them instead.
    if ARCHIVE_EXTENSIONS
        .iter()
        .any(|extension| lower.ends_with(extension))
    {
        return None;
    }
    if TEXT_EXTENSIONS
        .iter()
        .any(|extension| lower.ends_with(extension))
    {
        return Some(ViewerKind::Text);
    }
    // No suffix at all (LICENSE, Makefile, Dockerfile…): plain text is
    // still the honest reading, and the raw endpoint's own failure
    // answers for the exceptions.
    if !name.contains('.') {
        return Some(ViewerKind::Text);
    }
    None
}

/// Archive suffixes with no preview, shared with the flat listing icons
/// so the two never disagree about what a `.zip` is.
pub const ARCHIVE_EXTENSIONS: &[&str] = &[
    ".zip", ".rar", ".7z", ".tar", ".gz", ".tgz", ".bz2", ".xz", ".zst", ".cab", ".iso", ".dmg",
];

/// Text suffixes the text preview honestly renders: prose, markup and
/// the usual code/config zoo. Anything not listed here (and not a known
/// media suffix above) has no viewer.
const TEXT_EXTENSIONS: &[&str] = &[
    ".txt",
    ".text",
    ".md",
    ".markdown",
    ".log",
    ".json",
    ".jsonc",
    ".xml",
    ".html",
    ".htm",
    ".css",
    ".scss",
    ".less",
    ".js",
    ".mjs",
    ".cjs",
    ".jsx",
    ".ts",
    ".tsx",
    ".mts",
    ".vue",
    ".svelte",
    ".rs",
    ".py",
    ".rb",
    ".php",
    ".java",
    ".c",
    ".h",
    ".cpp",
    ".hpp",
    ".cc",
    ".hh",
    ".cs",
    ".go",
    ".swift",
    ".kt",
    ".kts",
    ".scala",
    ".pl",
    ".pm",
    ".lua",
    ".r",
    ".jl",
    ".dart",
    ".sh",
    ".bash",
    ".zsh",
    ".fish",
    ".ps1",
    ".bat",
    ".cmd",
    ".yml",
    ".yaml",
    ".toml",
    ".ini",
    ".cfg",
    ".conf",
    ".env",
    ".sql",
    ".csv",
    ".tsv",
    ".svg",
    ".graphql",
    ".proto",
    ".gitignore",
    ".dockerignore",
    ".editorconfig",
];

/// The viewer for one entry, or `None` when there is nothing to preview.
///
/// `kind` decides first — that is what the drive says the file is. A `file`
/// falls back to its suffix; a folder is `None` because entering one is a
/// navigation, not a preview.
pub fn viewer_for(item: &Item) -> Option<ViewerKind> {
    match item.kind {
        ItemKind::Folder => None,
        ItemKind::Image => Some(ViewerKind::Image),
        ItemKind::Video => Some(ViewerKind::Video),
        ItemKind::Audio => Some(ViewerKind::Audio),
        ItemKind::File => viewer_by_extension(&item.name),
    }
}

/// The viewer for a path with no listing entry behind it (a deep link):
/// the suffix decides, and an unrecognised suffix (archives included)
/// gets no viewer at all.
pub fn viewer_for_path(path: &str) -> Option<ViewerKind> {
    viewer_by_extension(display_name(path))
}

/// Whether the path names a Markdown document (`.md` / `.markdown`, any
/// case) — the only text previews that offer a rendered/raw toggle. The
/// check is on the final component, so `notes.md.bak` does not qualify.
pub fn is_markdown_path(path: &str) -> bool {
    let lower = path.to_lowercase();
    lower.ends_with(".md") || lower.ends_with(".markdown")
}

/// The listing entry a preview path names, if this directory holds it.
///
/// Matched by **name**, not `Item.id` (a Graph identifier, never a drive
/// path), folded the way the server folds case, so a hand-typed query still
/// finds the file on screen. A listing is one directory deep and a folder
/// cannot hold two entries with one name, so the name identifies it.
pub fn find_item(items: &[Item], path: &str) -> Option<Item> {
    let wanted = display_name(path);
    items
        .iter()
        .find(|item| same_name(&item.name, wanted))
        .cloned()
}

/// The kind label the overlay caption shows.
pub fn viewer_label(kind: ViewerKind) -> &'static str {
    match kind {
        ViewerKind::Image => "图片",
        ViewerKind::Video => "视频",
        ViewerKind::Audio => "音频",
        ViewerKind::Pdf => "PDF",
        ViewerKind::Text => "文本",
    }
}

/// Why a proxied read failed, in the visitor's words. Branching is on
/// `ApiError.code`, never the message: `too_large` is the 413 the text
/// preview must name 文件过大 itself; `locked` points at the lock prompt the
/// listing will show once this closes; `unauthorized` is a dead session.
/// Anything else keeps the backend's own (already Chinese) message, or
/// 读取失败 when it has none.
pub fn describe_preview_failure(error: &ApiError) -> String {
    match error.code.as_str() {
        "too_large" => "文件过大".to_string(),
        "locked" => "该目录已加锁，关闭预览后输入口令即可查看。".to_string(),
        "unauthorized" => "登录已过期，请重新登录。".to_string(),
        _ => {
            if error.message.is_empty() {
                "读取失败".to_string()
            } else {
                error.message.clone()
            }
        }
    }
}

/// The share of the file watched, 0–100, clamped. An unknown duration (0)
/// is 0: the only number a bar can draw without lying.
///
/// This and [`watched_label`] are thin adapters over the canonical
/// implementations in `state::progress` (which take the row by value, the
/// shape `MediaProgress` wants); this module keeps the reference-taking
/// spellings its existing callers and tests were written against.
pub fn progress_percent(progress: &Progress) -> u32 {
    crate::state::progress::progress_percent(Some(*progress)) as u32
}

/// `已观看 42%` for the overlay caption, or `""` when nothing is saved or
/// the length is unknown (a duration of 0 is the live-stream case).
pub fn watched_label(progress: Option<&Progress>) -> String {
    crate::state::progress::watched_label(progress.copied())
}

/// The id the players report progress against, or `""` when the listing
/// cannot name this file — the flag the players read to skip reporting.
pub fn player_item_id(item: Option<&Item>) -> String {
    item.map(|item| item.id.clone()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lib::sort::{sort_items, SortBy, SortDir};

    fn item(name: &str, kind: ItemKind) -> Item {
        Item {
            id: format!("id-{name}"),
            name: name.to_string(),
            kind,
            size: Some(10),
            modified: None,
            progress: None,
        }
    }

    fn api_error(code: &str, message: &str, status: u16) -> ApiError {
        ApiError {
            code: code.to_string(),
            message: message.to_string(),
            status,
        }
    }

    #[test]
    fn wants_thumbnail_only_for_image_and_video() {
        assert!(wants_thumbnail(ItemKind::Image));
        assert!(wants_thumbnail(ItemKind::Video));
        assert!(!wants_thumbnail(ItemKind::Folder));
        assert!(!wants_thumbnail(ItemKind::Audio));
        assert!(!wants_thumbnail(ItemKind::File));
    }

    #[test]
    fn viewer_for_gives_media_its_own_player_and_folder_nothing() {
        assert_eq!(
            viewer_for(&item("a.jpg", ItemKind::Image)),
            Some(ViewerKind::Image)
        );
        assert_eq!(
            viewer_for(&item("a.mp4", ItemKind::Video)),
            Some(ViewerKind::Video)
        );
        assert_eq!(
            viewer_for(&item("a.mp3", ItemKind::Audio)),
            Some(ViewerKind::Audio)
        );
        assert_eq!(viewer_for(&item("2024", ItemKind::Folder)), None);
    }

    #[test]
    fn viewer_for_file_follows_extension_case_insensitively() {
        assert_eq!(
            viewer_for(&item("报告.PDF", ItemKind::File)),
            Some(ViewerKind::Pdf)
        );
        assert_eq!(
            viewer_for(&item("scan.pdf", ItemKind::File)),
            Some(ViewerKind::Pdf)
        );
        assert_eq!(
            viewer_for(&item("photo.heic", ItemKind::File)),
            Some(ViewerKind::Image)
        );
        assert_eq!(
            viewer_for(&item("notes.txt", ItemKind::File)),
            Some(ViewerKind::Text)
        );
        assert_eq!(
            viewer_for(&item("main.rs", ItemKind::File)),
            Some(ViewerKind::Text)
        );
        // A drive-tagged kind decides first, whatever the suffix says.
        assert_eq!(
            viewer_for(&item("photo.bin", ItemKind::Image)),
            Some(ViewerKind::Image)
        );
        assert_eq!(
            viewer_for(&item("clip.ts", ItemKind::Video)),
            Some(ViewerKind::Video)
        );
    }

    #[test]
    fn ts_and_svg_are_not_media_by_suffix() {
        // `.ts` is TypeScript to a code folder; `.svg` is downgraded to
        // text/plain by a proxied backend, so neither suffix plays.
        assert_eq!(
            viewer_for(&item("main.ts", ItemKind::File)),
            Some(ViewerKind::Text)
        );
        assert_eq!(viewer_for_path("/code/main.ts"), Some(ViewerKind::Text));
        assert_eq!(viewer_for_path("/draw/logo.svg"), Some(ViewerKind::Text));
        assert_eq!(viewer_for_path("/draw/LOGO.SVG"), Some(ViewerKind::Text));
    }

    #[test]
    fn viewer_for_path_reads_suffix_and_defaults_to_text() {
        assert_eq!(
            viewer_for_path("/相册/IMG_0042.JPG"),
            Some(ViewerKind::Image)
        );
        assert_eq!(viewer_for_path("/相册/a.jpg"), Some(ViewerKind::Image));
        assert_eq!(viewer_for_path("/视频/b.mkv"), Some(ViewerKind::Video));
        assert_eq!(viewer_for_path("/音乐/c.flac"), Some(ViewerKind::Audio));
        assert_eq!(viewer_for_path("/文档/d.pdf"), Some(ViewerKind::Pdf));
        assert_eq!(viewer_for_path("/文档/D.PDF"), Some(ViewerKind::Pdf));
        assert_eq!(viewer_for_path("/dev/main.rs"), Some(ViewerKind::Text));
        assert_eq!(viewer_for_path("/no-extension"), Some(ViewerKind::Text));
        assert_eq!(viewer_for_path("/"), Some(ViewerKind::Text));
    }

    #[test]
    fn hidden_files_fall_through_the_same_suffix_rule() {
        // A dotfile with a known text suffix is text, like any other name;
        // a dotfile *with* a media suffix is still that media (the
        // endsWith rule). `.password` is not a text suffix anyone lists:
        // it now has no viewer, like every other unknown suffix.
        assert_eq!(viewer_for_path("/相册/.password"), None);
        assert_eq!(viewer_for(&item(".password", ItemKind::File)), None);
        assert_eq!(viewer_for_path("/相册/.env"), Some(ViewerKind::Text));
        assert_eq!(
            viewer_for_path("/相册/.hidden.JPG"),
            Some(ViewerKind::Image)
        );
        assert_eq!(
            viewer_for(&item(".photo.PNG", ItemKind::File)),
            Some(ViewerKind::Image)
        );
    }

    #[test]
    fn archives_and_unknown_suffixes_have_no_viewer() {
        // Compressed archives are binary containers, not text: reading one
        // through the text preview only ever showed garbage or a 413.
        for name in [
            "backup.zip",
            "release.RAR",
            "x.7z",
            "src.tar.gz",
            "a.tgz",
            "d.xz",
        ] {
            assert_eq!(
                viewer_for(&item(name, ItemKind::File)),
                None,
                "{name} must not preview"
            );
            assert_eq!(viewer_for_path(&format!("/{name}")), None, "{name}");
        }
        // Unknown suffixes generally: no viewer, so the listing downloads
        // them instead of previewing.
        for name in ["data.xyz", "blob.bin", "setup.exe"] {
            assert_eq!(viewer_for(&item(name, ItemKind::File)), None, "{name}");
        }
        // Recognised text stays previewable, archives aside.
        for name in ["notes.txt", "app.log", "README.md", "data.json", "main.py"] {
            assert_eq!(
                viewer_for(&item(name, ItemKind::File)),
                Some(ViewerKind::Text),
                "{name}"
            );
        }
    }

    #[test]
    fn find_item_matches_by_name_ignoring_case() {
        let items = vec![
            item("a.jpg", ItemKind::Image),
            item("b.mp4", ItemKind::Video),
            item("2024", ItemKind::Folder),
        ];
        assert_eq!(
            find_item(&items, "/相册/b.mp4").map(|each| each.name),
            Some("b.mp4".to_string())
        );
        assert_eq!(
            find_item(&items, "/相册/A.JPG").map(|each| each.name),
            Some("a.jpg".to_string())
        );
        assert_eq!(find_item(&items, "/别的/gone.mp4"), None);
        assert_eq!(find_item(&[], "/相册/a.jpg"), None);
        // The directory part is not re-checked: a listing is one deep.
        assert_eq!(
            find_item(&items, "/other/a.jpg").map(|each| each.name),
            Some("a.jpg".to_string())
        );
    }

    #[test]
    fn find_item_works_on_a_resorted_listing_and_nasty_names() {
        let raw = vec![
            item("a.jpg", ItemKind::Image),
            item("b.jpg", ItemKind::Image),
            item("c.jpg", ItemKind::Image),
        ];
        let desc = sort_items(&raw, SortBy::Name, SortDir::Desc);
        assert_eq!(
            find_item(&desc, "/相册/a.jpg").map(|each| each.name),
            Some("a.jpg".to_string())
        );

        let nasty = vec![item("100% #1.mp4", ItemKind::Video)];
        assert_eq!(
            find_item(&nasty, "/相册/100% #1.mp4").map(|each| each.name),
            Some("100% #1.mp4".to_string())
        );
    }

    #[test]
    fn describe_preview_failure_branches_on_code_not_message() {
        assert_eq!(
            describe_preview_failure(&api_error("too_large", "文件超过 1 MiB，无法在线预览", 413)),
            "文件过大"
        );
        assert_eq!(
            describe_preview_failure(&api_error("too_large", "登录已过期", 413)),
            "文件过大",
            "the 413 copy wins whatever the message says"
        );
        assert!(
            describe_preview_failure(&api_error("locked", "该目录已加锁", 403)).contains("口令")
        );
        assert!(
            describe_preview_failure(&api_error("locked", "文件超过 1 MiB", 403)).contains("口令")
        );
        assert!(
            describe_preview_failure(&api_error("unauthorized", "请先登录", 401)).contains("登录")
        );
        assert_eq!(
            describe_preview_failure(&api_error("not_found", "资源不存在", 404)),
            "资源不存在"
        );
        assert_eq!(
            describe_preview_failure(&api_error("internal", "", 500)),
            "读取失败"
        );
    }

    #[test]
    fn viewer_labels_cover_every_kind() {
        assert_eq!(viewer_label(ViewerKind::Image), "图片");
        assert_eq!(viewer_label(ViewerKind::Video), "视频");
        assert_eq!(viewer_label(ViewerKind::Audio), "音频");
        assert_eq!(viewer_label(ViewerKind::Pdf), "PDF");
        assert_eq!(viewer_label(ViewerKind::Text), "文本");
    }

    #[test]
    fn markdown_path_detection() {
        assert!(is_markdown_path("/docs/README.md"));
        assert!(is_markdown_path("/docs/NOTES.MD"));
        assert!(is_markdown_path("guide.markdown"));
        assert!(!is_markdown_path("/docs/readme.md.bak"));
        assert!(!is_markdown_path("/docs/readme.mdx"));
        assert!(!is_markdown_path("/docs/plain.txt"));
        assert!(!is_markdown_path("/docs/"));
    }

    #[test]
    fn watched_label_and_percent_are_honest_about_zero_duration() {
        assert_eq!(watched_label(None), "");
        assert_eq!(
            watched_label(Some(&Progress {
                position_ms: 0,
                duration_ms: 0
            })),
            ""
        );
        assert_eq!(
            watched_label(Some(&Progress {
                position_ms: 42,
                duration_ms: 100
            })),
            "已观看 42%"
        );
        assert_eq!(
            progress_percent(&Progress {
                position_ms: 150,
                duration_ms: 100
            }),
            100
        );
        assert_eq!(
            progress_percent(&Progress {
                position_ms: 5,
                duration_ms: 0
            }),
            0
        );
    }

    #[test]
    fn player_id_comes_from_the_listing_item_only() {
        let entry = item("clip.mp4", ItemKind::Video);
        assert_eq!(player_item_id(Some(&entry)), "id-clip.mp4");
        // Without an entry (deep link) there is no id to report progress
        // against — `""` is the flag the players read to skip reporting.
        assert_eq!(player_item_id(None), "");
        let idless = Item {
            id: String::new(),
            ..item("a.jpg", ItemKind::Image)
        };
        assert_eq!(player_item_id(Some(&idless)), "");
    }
}
