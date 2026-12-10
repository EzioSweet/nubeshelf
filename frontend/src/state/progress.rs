//! 播放进度 (spec §7.3): when to report it, what it means, and where to resume from.
//!
//! A port of the old Solid `stores/progress.ts`, compressed into the one
//! controller both native players share ([`MediaProgress`]). The decisions
//! live here rather than in the components because a media element is the
//! worst possible place to test a boundary: `timeupdate` fires several times
//! a second against a real file, and "did that pause save the right
//! position?" is a question about arithmetic, not about playback. The
//! players read the clock, hand the numbers to the controller, and send
//! whatever comes back.
//!
//! All times are **milliseconds**, because that is the unit the API takes
//! (`positionMs`/`durationMs`) and the unit a browser's `currentTime` has to
//! be multiplied into.
//!
//! ### The one backend rule this file exists to respect
//!
//! `PUT /api/progress` deletes the row only when
//! `durationMs > 0 && positionMs >= durationMs`. A `durationMs: 0` report is
//! read as "no completion signal" — a live stream — and is **stored**, not
//! dropped. So "finished" is never `position >= 0`, and a zero-duration item
//! must not be called finished anywhere in this file: the frontend would
//! promise a deletion the server will not perform.

use crate::api::{ApiError, put_progress};
use crate::types::Progress;

/// The interval the spec names for a progress report while playing (§7.3).
pub const REPORT_INTERVAL_MS: u64 = 10_000;

/// The tolerance for "has the resume seek landed?", in milliseconds.
///
/// A media element lands a seek on a frame boundary and a proxied stream
/// reports a position a few milliseconds short of what it was asked for, so
/// an exact comparison would hold the guard forever — and a guard held
/// forever suppresses every report this session makes.
const RESUME_LANDING_TOLERANCE_MS: u64 = 50;

/// Milliseconds from a media clock in seconds, or `None` when the element
/// has nothing to give (NaN/Infinity mid-load, or a nonsense negative).
pub fn media_position_ms(seconds: f64) -> Option<u64> {
    if seconds.is_finite() && seconds >= 0.0 {
        Some((seconds * 1000.0).round() as u64)
    } else {
        None
    }
}

/// The same for the length; `0` while the metadata has not arrived, for a
/// live stream (Infinity), or for any nonsense value.
pub fn media_duration_ms(seconds: f64) -> u64 {
    if seconds.is_finite() && seconds > 0.0 {
        (seconds * 1000.0).round() as u64
    } else {
        0
    }
}

/// The position to seek a media element to, in seconds, once it has
/// reported a real length.
///
/// [`resume_position_ms`] (inside [`MediaProgress::new`]) clamps against
/// the duration *saved in the row*, which is all that is known before an
/// element exists. A plain media element needs the second half of that
/// clamp too, against the length the element actually reported: a row left
/// by a longer version of the same file must not seek past the end, which
/// is how an element ends up showing 0:00 and never firing `ended`.
///
/// An unknown length (0, NaN, Infinity — a stream) leaves the target
/// alone: there is nothing to clamp against, and refusing the seek would
/// drop the listener at the start of the track they came to continue.
pub fn resume_seek_target_seconds(start_ms: u64, duration_seconds: f64) -> f64 {
    let seconds = start_ms as f64 / 1000.0;
    if !duration_seconds.is_finite() || duration_seconds <= 0.0 {
        seconds
    } else {
        seconds.min(duration_seconds)
    }
}

/// Whether this position deserves a report, given the last one sent.
///
/// - The previous position is `None` only for the first report of a
///   session. A `0` is a real position (the very start), not "nothing yet",
///   so it is compared like any other number: that is what stops a player
///   sitting at 0:00 from reporting on every `timeupdate`.
/// - A position identical to the last keeps quiet even when `force`d —
///   pausing where you already are is not news.
/// - Otherwise `force` (pause / seek / close / hide / teardown) always
///   flushes, and an unforced tick needs the ten-second interval:
///   `timeupdate` fires several times a second, so this gate is what makes
///   it one request per ten seconds of watching.
/// - A position that went *backwards* across the interval counts as a
///   change: seeking to the start must overwrite the saved position, or
///   someone who restarts a film is told next time they are still
///   40 minutes into it.
/// - `force` does not rescue a first `0`: a file opened and closed without
///   being watched has nothing to remember, and storing 0 would hang a
///   `已看 0%` bar on every card someone double-clicked by mistake. A
///   *later* 0 (after a non-zero report) is a rewind and goes through.
pub fn report_gate(previous_ms: Option<u64>, position_ms: u64, force: bool) -> bool {
    match previous_ms {
        None => position_ms > 0,
        Some(previous) => {
            position_ms != previous
                && (force || previous.abs_diff(position_ms) >= REPORT_INTERVAL_MS)
        }
    }
}

/// The share of the file watched, 0–100, clamped.
///
/// Clamped in both directions because a media element overshoots:
/// `currentTime` can sit a fraction past `duration` on the last tick.
/// An unknown duration (0) is 0: the only number a bar can draw without
/// lying.
pub fn progress_percent(progress: Option<Progress>) -> u8 {
    match progress {
        Some(progress) if progress.duration_ms > 0 => {
            let percent =
                (progress.position_ms as f64 / progress.duration_ms as f64 * 100.0).round();
            percent.clamp(0.0, 100.0) as u8
        }
        _ => 0,
    }
}

/// `已看 42%`, or `""` when there is nothing honest to show: no saved row,
/// or a duration of zero, which the backend refuses to call finished.
pub fn progress_label(progress: Option<Progress>) -> String {
    match progress {
        Some(progress) if progress.duration_ms > 0 => {
            format!("已看 {}%", progress_percent(Some(progress)))
        }
        _ => String::new(),
    }
}

/// `已观看 42%` for the overlay caption, or `""` when nothing is saved or
/// the length is unknown.
pub fn watched_label(progress: Option<Progress>) -> String {
    match progress {
        Some(progress) if progress.duration_ms > 0 => {
            format!("已观看 {}%", progress_percent(Some(progress)))
        }
        _ => String::new(),
    }
}

/// Where a file opens, in milliseconds: the saved position clamped to the
/// duration it was saved against (`0` stands for the beginning).
fn resume_position_ms(progress: Option<Progress>) -> u64 {
    match progress {
        None => 0,
        Some(progress) => {
            if progress.position_ms == 0 {
                0
            } else if progress.duration_ms > 0 && progress.position_ms >= progress.duration_ms {
                progress.duration_ms
            } else {
                progress.position_ms
            }
        }
    }
}

/// Whether the player has reached the position it was told to start from,
/// within one frame of slack. The target is the shorter of the saved
/// start and the length the element actually reported; with no duration
/// yet there is nothing to compare against and holding on is safe.
fn resume_landed(start_ms: u64, position_ms: Option<u64>, duration_ms: u64) -> bool {
    if start_ms == 0 {
        return true;
    }
    let Some(position) = position_ms else {
        return false;
    };
    let target = if duration_ms > 0 {
        start_ms.min(duration_ms)
    } else {
        start_ms
    };
    position.saturating_add(RESUME_LANDING_TOLERANCE_MS) >= target
}

/// Saves a position, and refuses to make noise when it cannot.
///
/// The id is the OneDrive item id, not a path — a rename keeps the position
/// attached to the file rather than to its name. An empty id sends nothing:
/// the backend answers 400 for it, and a deep link whose listing never
/// arrived has no id to key a row on anyway.
///
/// Failures never reach the player. A progress report is a background
/// write on a media pipeline: a 401 (the site session expired mid-film) or
/// a 502 from the store must not pause playback or reject into the media
/// pipeline. They are *logged* when the visitor can act on them (a dead
/// session silences every later report for the rest of the session);
/// anything else stays quiet, and the next report tries again.
pub async fn report_progress(item_id: &str, progress: Progress) {
    if item_id.is_empty() {
        return;
    }
    if let Err(error) = put_progress(item_id, progress.position_ms, progress.duration_ms).await {
        if let Some(message) = progress_failure_message(&error) {
            #[cfg(target_arch = "wasm32")]
            web_sys::console::warn_1(&format!("[progress] {message}").into());
            #[cfg(not(target_arch = "wasm32"))]
            let _ = message;
        }
    }
}

/// What a failed progress write means, or `None` for "say nothing".
///
/// Branching is on `ApiError.code`, never the message: only a dead site
/// session is worth surfacing. A 404 for a file deleted mid-play is a fact
/// about the file, and a 502 from the store would put a line in the log on
/// every ten-second tick.
fn progress_failure_message(error: &ApiError) -> Option<&'static str> {
    if error.code == "unauthorized" {
        Some("登录已过期，播放进度未保存。")
    } else {
        None
    }
}

/// One playback session's reporting state: where the file opens, what has
/// already been sent, and whether the opening resume seek has landed yet.
///
/// The guard is the data-loss window this type exists for: a media element
/// refuses a `currentTime` write before its metadata arrives (and the old
/// player library sought only once the duration was known), so for a
/// moment after construction the element reports a position of 0 while
/// the saved row says, say, 30 minutes. Without the guard, the first
/// `timeupdate` — or a visitor who closes the overlay immediately — would
/// write 0 over the row they came to continue.
///
/// The guard comes off three ways, mirroring the old players:
///
/// - the position reaches the seek target ([`resume_landed`], within a
///   frame of slack, clamped to the real duration) — the fallback for a
///   seek that landed silently;
/// - a `seeked` event arrives with the clock actually moved — a seek
///   that left the position at 0 when 30:00 was asked for did *not* land,
///   and releasing there would write the very 0 the guard exists to stop;
/// - a deliberate seek by the visitor ([`clear_resume`](Self::clear_resume)):
///   a rewind to the start is a position worth saving, not a resume.
///
/// `last_reported_ms` starts at the resume point (the old `playerResume`
/// rule), which is what stops a reopened file from writing its own saved
/// position back: the first *new* stretch of watching earns a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaProgress {
    pub start_ms: u64,
    pub last_reported_ms: Option<u64>,
    pub awaiting_resume: bool,
}

impl MediaProgress {
    /// A fresh session for one file, from its saved row (`None` plays from
    /// the beginning and reports its first real position).
    pub fn new(progress: Option<Progress>) -> Self {
        let start_ms = resume_position_ms(progress);
        MediaProgress {
            start_ms,
            last_reported_ms: progress.map(|_| start_ms),
            awaiting_resume: start_ms > 0,
        }
    }

    /// One report decision. `position_ms` is the element's clock right
    /// now (`None` when it has nothing to give — never a report);
    /// `duration_ms` is read at the moment of the report rather than
    /// cached, because a stream's length can arrive after the first tick
    /// and a report built from a stale 0 would be stored as "no completion
    /// signal" instead of the position it means to save. `force` is the
    /// pause/seek/close/hide flush flag; `seeked` says a seek just
    /// completed. Returns the progress to send, if the guard has lifted
    /// and [`report_gate`] lets it through.
    pub fn report(
        &mut self,
        position_ms: Option<u64>,
        duration_ms: u64,
        force: bool,
        seeked: bool,
    ) -> Option<Progress> {
        let position = position_ms?;
        if self.awaiting_resume {
            let seek_evidence = seeked && position != 0;
            if !seek_evidence && !resume_landed(self.start_ms, Some(position), duration_ms) {
                return None;
            }
            self.awaiting_resume = false;
        }
        if !report_gate(self.last_reported_ms, position, force) {
            return None;
        }
        self.last_reported_ms = Some(position);
        Some(Progress {
            position_ms: position,
            duration_ms,
        })
    }

    /// The end of the file: the duration as the position, the only pair
    /// the backend reads as "watched" (a `durationMs: 0` report would be
    /// *stored* as a live stream instead of deleting the row). An unknown
    /// duration reports nothing — better to leave the row alone than to
    /// store a fake completion. A completion already sent (a `pause`
    /// flush racing the `ended` event) is not sent twice.
    pub fn finish(&mut self, duration_ms: u64) -> Option<Progress> {
        if duration_ms == 0 {
            return None;
        }
        self.awaiting_resume = false;
        if self.last_reported_ms == Some(duration_ms) {
            return None;
        }
        self.last_reported_ms = Some(duration_ms);
        Some(Progress {
            position_ms: duration_ms,
            duration_ms,
        })
    }

    /// A deliberate seek is no longer a resume: drop the guard outright,
    /// whatever the element does next.
    pub fn clear_resume(&mut self) {
        self.awaiting_resume = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::ApiError;
    use crate::types::Progress;

    fn at(position_ms: u64, duration_ms: u64) -> Progress {
        Progress {
            position_ms,
            duration_ms,
        }
    }

    #[test]
    fn brief_session_sequence() {
        // The brief-verbatim block (Task 8 Step 1).
        let mut session = MediaProgress::new(Some(Progress {
            position_ms: 30_000,
            duration_ms: 100_000,
        }));
        assert_eq!(session.report(Some(0), 100_000, true, false), None);
        assert_eq!(session.report(Some(30_000), 100_000, false, true), None);
        assert_eq!(
            session.report(Some(40_000), 100_000, false, false),
            Some(Progress {
                position_ms: 40_000,
                duration_ms: 100_000
            })
        );
        assert_eq!(
            MediaProgress::new(None).report(Some(0), 0, true, false),
            None
        );
        assert_eq!(MediaProgress::new(None).finish(0), None);
        assert_eq!(
            MediaProgress::new(None).finish(20_000),
            Some(Progress {
                position_ms: 20_000,
                duration_ms: 20_000
            })
        );
        assert_eq!(resume_seek_target_seconds(30_000, 20.0), 20.0);
    }

    #[test]
    fn media_clock_conversions_refuse_nonsense() {
        assert_eq!(media_position_ms(0.0), Some(0));
        assert_eq!(media_position_ms(1.5), Some(1_500));
        assert_eq!(media_position_ms(12.3456), Some(12_346));
        assert_eq!(media_position_ms(f64::NAN), None);
        assert_eq!(media_position_ms(f64::INFINITY), None);
        assert_eq!(media_position_ms(f64::NEG_INFINITY), None);
        assert_eq!(media_position_ms(-1.0), None);

        assert_eq!(media_duration_ms(20.0), 20_000);
        assert_eq!(media_duration_ms(0.0), 0);
        assert_eq!(media_duration_ms(f64::NAN), 0);
        assert_eq!(media_duration_ms(f64::INFINITY), 0);
        assert_eq!(media_duration_ms(-5.0), 0);
    }

    #[test]
    fn report_gate_ten_second_interval_and_force_flush() {
        // Exactly ten seconds counts; a hair under does not.
        assert!(report_gate(Some(10_000), 20_000, false));
        assert!(!report_gate(Some(10_000), 19_999, false));
        assert!(report_gate(Some(10_000), 45_000, false));
        // Force (pause / seek / close) flushes whatever the interval.
        assert!(report_gate(Some(10_000), 10_500, true));
        assert!(report_gate(Some(10_000), 12_000, true));
        // Pausing where already saved is a no-op.
        assert!(!report_gate(Some(20_000), 20_000, true));
        assert!(!report_gate(Some(20_000), 20_000, false));
        // A first report of zero is skipped; a first non-zero goes through.
        assert!(!report_gate(None, 0, true));
        assert!(report_gate(None, 500, false));
        // 0 is a real previous position, not "nothing reported yet".
        assert!(!report_gate(Some(0), 3_000, false));
        assert!(report_gate(Some(0), 10_000, false));
    }

    #[test]
    fn report_gate_backward_seek_counts_as_change() {
        // Seeking back must overwrite the saved position, or a restarted
        // film resumes at 40 minutes next time.
        assert!(report_gate(Some(40_000), 5_000, false));
        assert!(report_gate(Some(40_000), 0, false));
        assert!(report_gate(Some(40_000), 35_000, true));
        assert!(!report_gate(Some(40_000), 35_000, false));
    }

    #[test]
    fn resume_protection_holds_until_the_seek_lands() {
        let mut session = MediaProgress::new(Some(at(30_000, 100_000)));
        // The opening zero must never be written over the saved row.
        assert_eq!(session.report(Some(0), 100_000, true, false), None);
        // 100ms short of the target is outside the one-frame tolerance.
        assert_eq!(session.report(Some(29_900), 100_000, true, false), None);
        assert!(session.awaiting_resume);
        // Within tolerance the guard comes off — this report itself is the
        // saved position, so the gate stays quiet, but the next stretch
        // reports normally.
        assert_eq!(session.report(Some(29_960), 100_000, false, false), None);
        assert!(!session.awaiting_resume);
        assert_eq!(
            session.report(Some(40_000), 100_000, false, false),
            Some(at(40_000, 100_000))
        );
    }

    #[test]
    fn seeked_event_releases_only_when_it_actually_moved() {
        let mut session = MediaProgress::new(Some(at(30_000, 100_000)));
        // A seeked that left the clock at 0 did not land: still protected.
        assert_eq!(session.report(Some(0), 100_000, true, true), None);
        assert!(session.awaiting_resume);
        // A seeked with the clock moved releases wherever it landed.
        let mut other = MediaProgress::new(Some(at(30_000, 100_000)));
        assert_eq!(
            other.report(Some(5_000), 100_000, false, true),
            Some(at(5_000, 100_000))
        );
        assert!(!other.awaiting_resume);
    }

    #[test]
    fn deliberate_seek_clears_resume_protection() {
        let mut session = MediaProgress::new(Some(at(30_000, 100_000)));
        session.clear_resume();
        // Rewinding to the very start is now a position worth saving.
        assert_eq!(
            session.report(Some(0), 100_000, true, false),
            Some(at(0, 100_000))
        );
    }

    #[test]
    fn pause_force_and_same_position_dedup() {
        let mut session = MediaProgress::new(None);
        assert_eq!(
            session.report(Some(12_000), 100_000, false, false),
            Some(at(12_000, 100_000))
        );
        // Three seconds later, still playing: below the interval, quiet.
        assert_eq!(session.report(Some(15_000), 100_000, false, false), None);
        // Pause flushes.
        assert_eq!(
            session.report(Some(15_000), 100_000, true, false),
            Some(at(15_000, 100_000))
        );
        // Pausing again at the same saved position sends nothing.
        assert_eq!(session.report(Some(15_000), 100_000, true, false), None);
    }

    #[test]
    fn unknown_position_never_reports() {
        let mut session = MediaProgress::new(None);
        assert_eq!(
            session.report(media_position_ms(f64::NAN), 100_000, true, false),
            None
        );
        assert_eq!(
            session.report(media_position_ms(f64::INFINITY), 100_000, true, false),
            None
        );
        assert_eq!(session.report(None, 100_000, true, false), None);
    }

    #[test]
    fn finish_sends_duration_as_position_once() {
        let mut session = MediaProgress::new(None);
        assert_eq!(session.finish(20_000), Some(at(20_000, 20_000)));
        // A pause firing just before ended must not send completion twice.
        assert_eq!(session.finish(20_000), None);

        let mut played = MediaProgress::new(None);
        assert_eq!(
            played.report(Some(20_000), 20_000, true, false),
            Some(at(20_000, 20_000))
        );
        assert_eq!(played.finish(20_000), None);
        // Unknown duration is no completion signal at all.
        assert_eq!(MediaProgress::new(Some(at(5_000, 100_000))).finish(0), None);
    }

    #[test]
    fn resume_seek_target_clamps_to_the_real_duration() {
        assert_eq!(resume_seek_target_seconds(20_000, 45.0), 20.0);
        assert_eq!(resume_seek_target_seconds(90_000, 20.0), 20.0);
        assert_eq!(resume_seek_target_seconds(0, 45.0), 0.0);
        // Unknown lengths leave the target alone.
        assert_eq!(resume_seek_target_seconds(30_000, f64::NAN), 30.0);
        assert_eq!(resume_seek_target_seconds(30_000, f64::INFINITY), 30.0);
        assert_eq!(resume_seek_target_seconds(30_000, 0.0), 30.0);
    }

    #[test]
    fn new_session_derives_start_last_and_guard() {
        let session = MediaProgress::new(Some(at(754_000, 1_800_000)));
        assert_eq!(session.start_ms, 754_000);
        assert_eq!(session.last_reported_ms, Some(754_000));
        assert!(
            session.awaiting_resume,
            "reopening must not write back at once"
        );

        let fresh = MediaProgress::new(None);
        assert_eq!(fresh.start_ms, 0);
        assert_eq!(fresh.last_reported_ms, None);
        assert!(!fresh.awaiting_resume);

        // A row saved at 0 is a real position, not a resume target.
        let rewound = MediaProgress::new(Some(at(0, 20_000)));
        assert_eq!(rewound.last_reported_ms, Some(0));
        assert!(!rewound.awaiting_resume);

        // A stale row past its own saved end clamps to that end.
        let stale = MediaProgress::new(Some(at(90_000, 50_000)));
        assert_eq!(stale.start_ms, 50_000);
    }

    #[test]
    fn percent_and_labels_are_honest_about_unknown_duration() {
        assert_eq!(progress_percent(None), 0);
        assert_eq!(progress_percent(Some(at(50_000, 100_000))), 50);
        assert_eq!(progress_percent(Some(at(1, 3))), 33);
        assert_eq!(progress_percent(Some(at(2, 3))), 67);
        assert_eq!(progress_percent(Some(at(99_999, 100_000))), 100);
        // Clamped both ways: a bar reading 103% or a negative is a bug.
        assert_eq!(progress_percent(Some(at(150_000, 100_000))), 100);
        assert_eq!(progress_percent(Some(at(5_000, 0))), 0);
        assert_eq!(progress_percent(Some(at(0, 0))), 0);

        assert_eq!(progress_label(None), "");
        assert_eq!(progress_label(Some(at(5_000, 0))), "");
        assert_eq!(progress_label(Some(at(50_000, 100_000))), "已看 50%");

        assert_eq!(watched_label(None), "");
        assert_eq!(watched_label(Some(at(30_000, 0))), "");
        assert_eq!(watched_label(Some(at(30_000, 60_000))), "已观看 50%");
    }

    #[test]
    fn failure_message_only_for_a_dead_session() {
        assert_eq!(
            progress_failure_message(&ApiError {
                code: "unauthorized".to_string(),
                message: "请先登录".to_string(),
                status: 401,
            }),
            Some("登录已过期，播放进度未保存。")
        );
        assert_eq!(
            progress_failure_message(&ApiError {
                code: "not_found".to_string(),
                message: "该文件不存在".to_string(),
                status: 404,
            }),
            None
        );
        assert_eq!(
            progress_failure_message(&ApiError {
                code: "internal".to_string(),
                message: String::new(),
                status: 500,
            }),
            None
        );
    }
}
