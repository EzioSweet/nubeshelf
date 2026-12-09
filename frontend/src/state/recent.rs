//! 最近访问 (spec §6.8): the client-side window that keeps the list honest,
//! and the list itself.
//!
//! A port of the old Solid `frontend/src/stores/recent.ts`. The server
//! upserts on the item id and trims to the 200 newest, so a revisit moves
//! one entry rather than growing a list — but it cannot see a session.
//! Someone who opens the same video four times in two minutes has not
//! visited it four times, and four `POST /api/recent` calls for one click
//! would be four round trips saying the same thing. So the dedup lives in a
//! process-wide tracker ([`RecentDedup`], one static instance): it has to
//! outlive a component — the overlay is destroyed and rebuilt on every
//! preview, and a per-instance map would forget the window the moment the
//! preview closed.
//!
//! The window is five minutes. Long enough that arrow-stepping through a
//! folder of images and coming back does not spam the list; short enough
//! that a genuine second viewing an hour later is a visit.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use futures_util::future::LocalBoxFuture;
use yew::prelude::*;

use crate::api::{add_recent, list_recent, ApiError};
use crate::types::{ItemSnapshot, Recent};

use super::request_seq::RequestSeq;

/// How long one opening suppresses another for the same item.
pub const RECENT_DEDUP_MS: i64 = 5 * 60 * 1000;

/// Whether this opening should be recorded, given the last one.
///
/// Pure, with the clock passed in, because "was that five minutes ago?" is
/// the whole feature and a test that read the real clock could pass on
/// Monday and fail on Tuesday. The comparison is `>=`, so an opening at
/// exactly five minutes counts. A timestamp *ahead* of `now_ms` counts too
/// — a clock that jumped backwards (an NTP correction, a laptop resumed
/// from sleep) must not silence the panel forever.
pub fn should_touch_recent(seen: &HashMap<String, i64>, item_id: &str, now_ms: i64) -> bool {
    match seen.get(item_id) {
        None => true,
        Some(previous) => {
            // `now - previous` is negative for a timestamp ahead of now,
            // which would otherwise sit "inside the window" forever — so
            // the future counts as expired rather than as just happened.
            i128::from(now_ms) - i128::from(*previous) >= i128::from(RECENT_DEDUP_MS)
                || *previous > now_ms
        }
    }
}

/// The dedup tracker: `itemId` → the last time an opening of it was
/// recorded, in epoch milliseconds. Clones share one map.
#[derive(Clone, Default)]
pub struct RecentDedup {
    seen: Rc<RefCell<HashMap<String, i64>>>,
}

impl RecentDedup {
    /// A fresh tracker that forgets nothing it is told until told to.
    pub fn new() -> Self {
        RecentDedup {
            seen: Rc::new(RefCell::new(HashMap::new())),
        }
    }

    /// Claims `item_id` at `now_ms` if the window allows; the claim is what
    /// makes the next opening inside the window a no-op.
    pub fn claim(&self, item_id: &str, now_ms: i64) -> bool {
        if !should_touch_recent(&self.seen.borrow(), item_id, now_ms) {
            return false;
        }
        self.seen.borrow_mut().insert(item_id.to_string(), now_ms);
        true
    }

    /// Gives a claim back — for a write that never landed, so the next
    /// opening can try again instead of being suppressed for five minutes
    /// on the strength of having been attempted.
    pub fn release(&self, item_id: &str) {
        self.seen.borrow_mut().remove(item_id);
    }

    /// Forgets every claim. Tests only — production code never needs to forget.
    pub fn reset(&self) {
        self.seen.borrow_mut().clear();
    }
}

/// The one tracker for this WASM instance. `touch_recent` claims through
/// it, so the window survives overlays being destroyed and rebuilt.
/// Thread-local because the tracker is `Rc`-based (single-threaded WASM):
/// one instance per thread is exactly one instance per app here.
fn global_dedup() -> RecentDedup {
    thread_local! {
        static GLOBAL: RecentDedup = RecentDedup::new();
    }
    GLOBAL.with(|global| global.clone())
}

/// The current time in epoch milliseconds: JS `Date.now` where a DOM
/// exists, the system clock everywhere else (the host tests).
pub(crate) fn now_ms() -> i64 {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now() as i64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            Ok(elapsed) => elapsed.as_millis() as i64,
            Err(_) => 0,
        }
    }
}

/// The generic core of [`touch_recent`], over an injected write so the
/// claim/release rule is testable on the host: claim first, write, and on
/// failure release the claim (a dead session is worth a console line; the
/// visitor is watching a file, so nothing more).
pub(crate) async fn touch_with_inner<Fut>(
    snapshot: ItemSnapshot,
    dedup: RecentDedup,
    now_ms: i64,
    write: Fut,
) where
    Fut: std::future::Future<Output = Result<Recent, ApiError>>,
{
    if snapshot.item_id.is_empty() || !dedup.claim(&snapshot.item_id, now_ms) {
        return;
    }
    if let Err(error) = write.await {
        dedup.release(&snapshot.item_id);
        if let Some(message) = recent_failure_message(&error) {
            #[cfg(target_arch = "wasm32")]
            web_sys::console::warn_1(&message.into());
            #[cfg(not(target_arch = "wasm32"))]
            let _ = message;
        }
    }
}

/// `POST /api/recent` — records that this item was opened, unless it was
/// opened just now (see the module docs for the window).
pub fn touch_recent(snapshot: ItemSnapshot) -> LocalBoxFuture<'static, ()> {
    let dedup = global_dedup();
    let now = now_ms();
    let for_write = snapshot.clone();
    Box::pin(touch_with_inner(snapshot, dedup, now, async move {
        add_recent(&for_write).await
    }))
}

/// What a failed recent *write* means, or `None` for "say nothing". Only a
/// dead site session is worth surfacing — a 404 for a file deleted since it
/// was opened is a fact about the file, not a problem with the visit.
pub fn recent_failure_message(error: &ApiError) -> Option<String> {
    if error.code == "unauthorized" {
        Some("登录已过期，最近访问未记录。".to_string())
    } else {
        None
    }
}

/// What the 最近访问 panel renders.
#[derive(Debug, Clone, PartialEq)]
pub struct RecentState {
    /// Newest first, as the server sent it (trimmed to the 200 newest).
    pub items: Vec<Recent>,
    /// A list request is in flight.
    pub loading: bool,
    /// Why the last load failed, in Chinese; `""` when it did not.
    pub error: String,
    /// The list has been fetched at least once, so an empty list is a fact
    /// rather than a first frame.
    pub loaded: bool,
}

impl Default for RecentState {
    fn default() -> Self {
        initial_recent_state()
    }
}

/// The state before anyone asked.
pub fn initial_recent_state() -> RecentState {
    RecentState {
        items: Vec::new(),
        loading: false,
        error: String::new(),
        loaded: false,
    }
}

/// Why a recent read failed, in the visitor's words. Branching is on the
/// code, never the message.
pub fn describe_recent_failure(error: &ApiError) -> String {
    match error.code.as_str() {
        "unauthorized" => "登录已过期，重新登录后可查看最近访问。".to_string(),
        _ => {
            if error.message.is_empty() {
                "最近访问读取失败，请稍后重试".to_string()
            } else {
                error.message.clone()
            }
        }
    }
}

/// The store shape after a successful read.
pub fn refresh_success_state(_prev: &RecentState, items: Vec<Recent>) -> RecentState {
    RecentState {
        items,
        loading: false,
        error: String::new(),
        loaded: true,
    }
}

/// The store shape after a failed read. Unlike the favorites store, the old
/// recent store marked the list `loaded` here too — ported as-is: the panel
/// shows the error branch either way, and every open refetches regardless.
pub fn refresh_failure_state(prev: &RecentState, error: String) -> RecentState {
    RecentState {
        items: prev.items.clone(),
        loading: false,
        error,
        loaded: true,
    }
}

/// The recent-visits store. Local to the panel rather than shared through
/// context, and that is the honest shape: the favourites list is shared
/// because a heart button elsewhere has to agree with the panel, and there
/// is no heart for "recent" — nothing outside this list reads it. Requests
/// are numbered so a fast double-open cannot let an older answer overwrite
/// a newer one.
///
/// `PartialEq` is snapshot **and** identity, same as the context-shared
/// stores: harmless here (nothing propagates it) and consistent.
#[derive(Clone)]
pub struct RecentStore {
    handle: UseStateHandle<RecentState>,
    seq: RequestSeq,
}

impl PartialEq for RecentStore {
    fn eq(&self, other: &Self) -> bool {
        self.handle == other.handle && self.seq.same(&other.seq)
    }
}

impl RecentStore {
    /// The current snapshot.
    pub fn state(&self) -> RecentState {
        (*self.handle).clone()
    }

    /// Fetches the list. Called every time the panel opens — "what did I
    /// just look at" is never cacheable.
    pub fn refresh(&self) -> LocalBoxFuture<'static, ()> {
        let handle = self.handle.clone();
        let seq = self.seq.clone();
        let ticket = seq.next();
        let previous = self.state();
        handle.set(RecentState {
            loading: true,
            ..previous.clone()
        });
        Box::pin(async move {
            match list_recent().await {
                Ok(items) => {
                    if seq.is_current(ticket) {
                        handle.set(refresh_success_state(&previous, items));
                    }
                }
                Err(error) => {
                    if seq.is_current(ticket) {
                        let current = (*handle).clone();
                        handle.set(refresh_failure_state(
                            &current,
                            describe_recent_failure(&error),
                        ));
                    }
                }
            }
        })
    }
}

/// Creates a recent store bound to one panel instance.
#[hook]
pub fn use_recent_store() -> RecentStore {
    let handle = use_state_eq(RecentState::default);
    let seq_handle = use_state(RequestSeq::default);
    let seq = (*seq_handle).clone();
    RecentStore { handle, seq }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::rc::Rc;

    const NOW: i64 = 1_700_000_000_000;

    /// Polls a future that must complete without ever pending (every writer
    /// in these tests is ready on first poll).
    fn block_on<F: std::future::Future>(fut: F) -> F::Output {
        use std::sync::Arc;
        use std::task::{Context, Wake, Waker};
        struct Noop;
        impl Wake for Noop {
            fn wake(self: Arc<Self>) {}
        }
        let waker = Waker::from(Arc::new(Noop));
        let mut fut = Box::pin(fut);
        // One poll is the whole protocol: ready is the value, pending is a
        // broken test, never a reason to wait.
        match fut.as_mut().poll(&mut Context::from_waker(&waker)) {
            std::task::Poll::Ready(value) => value,
            std::task::Poll::Pending => panic!("test future must not pend"),
        }
    }

    fn snapshot(item_id: &str) -> ItemSnapshot {
        ItemSnapshot {
            item_id: item_id.to_string(),
            name: format!("{item_id}.mp4"),
            path: format!("/{item_id}.mp4"),
            kind: "video".to_string(),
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
    fn dedup_window_is_five_minutes_inclusive() {
        assert_eq!(RECENT_DEDUP_MS, 300_000);
        assert!(
            should_touch_recent(&HashMap::new(), "a", NOW),
            "first opening"
        );
        assert!(should_touch_recent(
            &HashMap::from([("a".to_string(), NOW - 1_000)]),
            "b",
            NOW
        ));
        assert!(
            !should_touch_recent(&HashMap::from([("a".to_string(), NOW - 299_000)]), "a", NOW),
            "4:59 is a re-watch"
        );
        assert!(
            should_touch_recent(
                &HashMap::from([("a".to_string(), NOW - RECENT_DEDUP_MS)]),
                "a",
                NOW
            ),
            "exactly five minutes counts"
        );
        assert!(should_touch_recent(
            &HashMap::from([("a".to_string(), NOW - 301_000)]),
            "a",
            NOW
        ));
    }

    #[test]
    fn dedup_future_timestamp_counts_as_expired() {
        // A clock that jumped backwards must not silence the panel forever.
        assert!(should_touch_recent(
            &HashMap::from([("a".to_string(), NOW + 60_000)]),
            "a",
            NOW
        ));
    }

    #[test]
    fn claim_records_and_dedups_and_release_forgets() {
        let dedup = RecentDedup::new();
        assert!(dedup.claim("a", NOW));
        assert!(!dedup.claim("a", NOW + 1_000), "inside the window");
        assert!(dedup.claim("a", NOW + RECENT_DEDUP_MS), "at the boundary");
        dedup.release("a");
        assert!(
            dedup.claim("a", NOW + RECENT_DEDUP_MS + 1),
            "released claim can re-claim"
        );
        dedup.reset();
        assert!(dedup.claim("a", NOW), "reset forgets everything");
    }

    #[test]
    fn touch_with_failure_releases_the_claim() {
        // The generic core touch_recent drives: a failed write forgets its
        // claim, so the next opening retries instead of being suppressed.
        let dedup = RecentDedup::new();
        let writes = Rc::new(Cell::new(0usize));
        let snap = snapshot("c");
        for _ in 0..2 {
            let writes = writes.clone();
            let fut = async move {
                writes.set(writes.get() + 1);
                Err::<Recent, ApiError>(api_error("internal", "炸了", 500))
            };
            block_on(super::touch_with_inner(
                snap.clone(),
                dedup.clone(),
                NOW,
                fut,
            ));
        }
        assert_eq!(writes.get(), 2, "both attempts must reach the writer");
    }

    #[test]
    fn touch_with_dedups_inside_window_and_skips_empty_id() {
        let dedup = RecentDedup::new();
        let writes = Rc::new(Cell::new(0usize));
        let write = |writes: Rc<Cell<usize>>| async move {
            writes.set(writes.get() + 1);
            Ok::<Recent, ApiError>(Recent {
                item_id: "a".to_string(),
                name: "a.mp4".to_string(),
                path: "/a.mp4".to_string(),
                kind: "video".to_string(),
                opened_at: NOW,
            })
        };
        block_on(super::touch_with_inner(
            snapshot("a"),
            dedup.clone(),
            NOW,
            write(writes.clone()),
        ));
        block_on(super::touch_with_inner(
            snapshot("a"),
            dedup.clone(),
            NOW,
            write(writes.clone()),
        ));
        assert_eq!(
            writes.get(),
            1,
            "second opening inside the window is skipped"
        );
        block_on(super::touch_with_inner(
            snapshot(""),
            dedup.clone(),
            NOW,
            write(writes.clone()),
        ));
        assert_eq!(writes.get(), 1, "an empty id sends nothing");
    }

    #[test]
    fn failure_message_only_for_a_dead_session() {
        assert_eq!(
            recent_failure_message(&api_error("unauthorized", "请先登录", 401)).as_deref(),
            Some("登录已过期，最近访问未记录。")
        );
        assert_eq!(
            recent_failure_message(&api_error("not_found", "该文件不存在", 404)),
            None
        );
        assert_eq!(
            recent_failure_message(&api_error("internal", "", 500)),
            None
        );
    }

    #[test]
    fn describe_recent_failure_branches_on_code() {
        assert_eq!(
            describe_recent_failure(&api_error("unauthorized", "请先登录", 401)),
            "登录已过期，重新登录后可查看最近访问。"
        );
        assert_eq!(
            describe_recent_failure(&api_error("upstream", "Graph 返回失败", 502)),
            "Graph 返回失败"
        );
        assert_eq!(
            describe_recent_failure(&api_error("internal", "", 500)),
            "最近访问读取失败，请稍后重试"
        );
    }

    #[test]
    fn refresh_failure_keeps_items_and_marks_loaded_like_the_old_store() {
        let recent = Recent {
            item_id: "a".to_string(),
            name: "a.mp4".to_string(),
            path: "/a.mp4".to_string(),
            kind: "video".to_string(),
            opened_at: NOW,
        };
        let prev = RecentState {
            items: vec![recent],
            loading: true,
            error: String::new(),
            loaded: false,
        };
        let next = refresh_failure_state(&prev, "boom".to_string());
        assert_eq!(next.items.len(), 1);
        assert!(!next.loading);
        assert_eq!(next.error, "boom");
        assert!(next.loaded, "the old recent store marks loaded on failure");

        let ok = refresh_success_state(&prev, Vec::new());
        assert!(ok.loaded && !ok.loading && ok.error.is_empty() && ok.items.is_empty());
    }
}
