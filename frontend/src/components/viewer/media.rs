//! The glue both native players share: one reporting session, one set of
//! event decisions, one teardown sequence.
//!
//! `VideoPlayer` (a library skin in the old Solid frontend) and `AudioBar`
//! (a hand-rolled `<audio>`) made *different* choices about a handful of
//! things: the audio bar sought on `loadedmetadata` and counted the
//! landing spot as already reported; the video player let its library
//! seek and released the resume guard on the `seeked` event. With native
//! elements there is no library to disagree with, so both players here run
//! the same state machine ([`MediaShared`]):
//!
//! - `loadedmetadata` issues the resume seek **once**, clamped to the
//!   duration the element actually reported, and the spot it lands on
//!   counts as already reported without a request (the audio bar's rule —
//!   so a row saved against a longer version of the same file cannot
//!   report `{position: duration}` — a fake completion — merely for
//!   opening at the shorter file's end; only `ended` says finished).
//! - The resume guard ([`MediaProgress`](crate::state::progress::MediaProgress))
//!   comes off on the `seeked` that lands our own seek, on the position
//!   reaching the target, or on a deliberate visitor seek — tracked by
//!   `resume_in_flight`, which is true only between issuing the resume
//!   seek and its `seeked` arriving. A `seeking` that starts while no
//!   resume seek is in flight is the visitor's: it drops the guard at
//!   once, whatever the element does next.
//! - `timeupdate` reports through the ten-second gate; `pause`, a
//!   deliberate `seeked`, a hidden tab and teardown flush.
//!
//! ### Teardown ordering is load-bearing
//!
//! Cleanup removes the `visibilitychange` listener, then reads the last
//! position and reports it, **then** pauses the element. Reading after
//! the pause (or after a `src` swap) would race the element resetting its
//! clock to 0 and save 0:00 over the position actually reached. The
//! report decision happens synchronously before `pause()`; the request
//! itself is a spawned background future, so pausing right behind it
//! cannot lose the numbers already captured.

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use yew::prelude::*;

use crate::state::progress::{
    media_duration_ms, media_position_ms, report_progress, resume_seek_target_seconds,
    MediaProgress,
};
use crate::types::Progress;

/// Milliseconds from a media element's clock, or `None` mid-load.
pub(crate) fn media_position(element: &web_sys::HtmlMediaElement) -> Option<u64> {
    media_position_ms(element.current_time())
}

/// The element's length in milliseconds; `0` while unknown (a live
/// stream's Infinity included).
pub(crate) fn media_duration(element: &web_sys::HtmlMediaElement) -> u64 {
    media_duration_ms(element.duration())
}

/// Both players' per-file session, plus the two flags the resume
/// choreography needs beyond the guard itself:
///
/// - `resume_issued`: the opening seek has been issued (or a deliberate
///   seek made a later one wrong), so a second `loadedmetadata` — a
///   reload, a codec fallback — cannot yank the listener back to the
///   start mid-track;
/// - `resume_in_flight`: our resume seek is issued but its `seeked` has
///   not arrived, which is how the next `seeked` is told apart from a
///   visitor's own seek.
pub(crate) struct MediaShared {
    pub(crate) path: String,
    pub(crate) session: MediaProgress,
    pub(crate) resume_issued: bool,
    pub(crate) resume_in_flight: bool,
}

impl MediaShared {
    pub(crate) fn new(path: &str, progress: Option<Progress>) -> Self {
        MediaShared {
            path: path.to_string(),
            session: MediaProgress::new(progress),
            resume_issued: false,
            resume_in_flight: false,
        }
    }
}

/// The live report inputs. A public visitor (no admin session) or a file
/// with no listing entry (empty id) reports nothing — the write would be
/// refused, and on a ten-second tick that is a console warning every ten
/// seconds and nothing saved. Refreshed every render like the overlay's
/// key handler, so one registration serves the component's whole life.
#[derive(Clone)]
pub(crate) struct ReportCtx {
    pub(crate) item_id: String,
    pub(crate) admin_authenticated: bool,
}

impl ReportCtx {
    fn may_write(&self) -> bool {
        self.admin_authenticated && !self.item_id.is_empty()
    }
}

/// One report, if the gates allow. The position and duration are read by
/// the caller at the moment of the event, never cached here.
pub(crate) fn flush_position(
    shared: &Rc<RefCell<MediaShared>>,
    ctx: &Rc<RefCell<ReportCtx>>,
    position_ms: Option<u64>,
    duration_ms: u64,
    force: bool,
    seeked: bool,
) {
    let (ctx_snapshot, report) = {
        let ctx = ctx.borrow();
        if !ctx.may_write() {
            return;
        }
        let report = shared
            .borrow_mut()
            .session
            .report(position_ms, duration_ms, force, seeked);
        (ctx.clone(), report)
    };
    if let Some(progress) = report {
        let item_id = ctx_snapshot.item_id;
        yew::platform::spawn_local(async move {
            report_progress(&item_id, progress).await;
        });
    }
}

/// The end of the file: `{positionMs: durationMs}` — the pair the backend
/// deletes the row for — or nothing when the length is unknown.
pub(crate) fn flush_finished(
    shared: &Rc<RefCell<MediaShared>>,
    ctx: &Rc<RefCell<ReportCtx>>,
    duration_ms: u64,
) {
    let (ctx_snapshot, report) = {
        let ctx = ctx.borrow();
        if !ctx.may_write() {
            return;
        }
        let report = shared.borrow_mut().session.finish(duration_ms);
        (ctx.clone(), report)
    };
    if let Some(progress) = report {
        let item_id = ctx_snapshot.item_id;
        yew::platform::spawn_local(async move {
            report_progress(&item_id, progress).await;
        });
    }
}

/// 续播: issue the opening seek on the first `loadedmetadata`, clamped to
/// the length the element just reported. Returns whether a seek was
/// issued this call. Does **not** clear the report guard: the guard comes
/// off when the clock (or the landing `seeked`) says the seek landed,
/// which is `MediaProgress::report`'s job — trusting the write would let
/// an element that ignored it save its own 0:00 over the saved row.
///
/// The landing spot counts as already reported (the old audio bar's
/// rule): the element's clock after the seek replaces the saved start as
/// the gate's "already saved" mark, so neither the landing `seeked` nor
/// the first tick writes the opening position back — and a seek clamped
/// to a shorter file's end is not mistaken for a completion.
pub(crate) fn issue_resume_seek(
    shared: &Rc<RefCell<MediaShared>>,
    element: &web_sys::HtmlMediaElement,
) -> bool {
    let mut shared = shared.borrow_mut();
    if shared.resume_issued || shared.session.start_ms == 0 {
        return false;
    }
    shared.resume_issued = true;
    shared.resume_in_flight = true;
    let target = resume_seek_target_seconds(shared.session.start_ms, element.duration());
    element.set_current_time(target);
    if let Some(position) = media_position(element) {
        shared.session.last_reported_ms = Some(position);
    }
    true
}

/// A seek starting. Our own resume seek is exempt (it is already accounted
/// for); anything else is the visitor's, and a deliberate seek is no
/// longer a resume — the guard comes off now, not when the seek lands.
pub(crate) fn handle_seeking(shared: &Rc<RefCell<MediaShared>>) {
    let mut shared = shared.borrow_mut();
    if !shared.resume_in_flight {
        shared.resume_issued = true;
        shared.session.clear_resume();
    }
}

/// A seek completing. The one our resume seek started is landing evidence
/// (routed through the guard's `seeked` arm, unforced); any other is a
/// deliberate seek — the guard is already off via `seeking`, and the new
/// position flushes at once, rewind-to-zero included.
pub(crate) fn handle_seeked(
    shared: &Rc<RefCell<MediaShared>>,
    ctx: &Rc<RefCell<ReportCtx>>,
    position_ms: Option<u64>,
    duration_ms: u64,
) {
    let resume_seek = {
        let mut shared = shared.borrow_mut();
        let was_resume = shared.resume_in_flight;
        shared.resume_in_flight = false;
        was_resume
    };
    if resume_seek {
        flush_position(shared, ctx, position_ms, duration_ms, false, true);
    } else {
        shared.borrow_mut().session.clear_resume();
        flush_position(shared, ctx, position_ms, duration_ms, true, false);
    }
}

/// The hidden-tab flush plus the unmount teardown, registered once.
///
/// `read` yields the element's `(position, duration)` right now (or
/// `None` when no element is mounted — a failed player); `pause` stops
/// the element. Teardown order: remove the listener, flush the last
/// position, then pause (see the module docs for why the order matters).
#[hook]
pub(crate) fn use_visibility_flush_and_teardown(
    read: Rc<dyn Fn() -> Option<(Option<u64>, u64)>>,
    pause: Rc<dyn Fn()>,
    shared: Rc<RefCell<MediaShared>>,
    ctx: Rc<RefCell<ReportCtx>>,
) {
    use_effect_with((), move |_| {
        let callback = {
            let read = read.clone();
            let shared = shared.clone();
            let ctx = ctx.clone();
            Closure::wrap(Box::new(move |_event: web_sys::Event| {
                let hidden = web_sys::window()
                    .and_then(|window| window.document())
                    .is_some_and(|document| document.hidden());
                if hidden {
                    let (position, duration) = read().unwrap_or((None, 0));
                    flush_position(&shared, &ctx, position, duration, true, false);
                }
            }) as Box<dyn FnMut(web_sys::Event)>)
        };
        let target: Option<web_sys::EventTarget> = web_sys::window()
            .and_then(|window| window.document())
            .map(|document| document.unchecked_into());
        if let Some(target) = &target {
            let _ = target.add_event_listener_with_callback(
                "visibilitychange",
                callback.as_ref().unchecked_ref(),
            );
        }
        move || {
            if let Some(target) = &target {
                let _ = target.remove_event_listener_with_callback(
                    "visibilitychange",
                    callback.as_ref().unchecked_ref(),
                );
            }
            let (position, duration) = read().unwrap_or((None, 0));
            flush_position(&shared, &ctx, position, duration, true, false);
            pause();
        }
    });
}
