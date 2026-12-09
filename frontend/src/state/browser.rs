//! The browser store: what directory is on screen, and how it got there.
//!
//! A port of the old Solid `frontend/src/stores/browser.ts`. Every decision
//! that fills the state is a plain function below — [`list_state`],
//! [`failure_state`], [`describe_failure`] — so the interesting parts (what a
//! locked response means, which failure deserves which Chinese copy) are
//! testable without a DOM or a router; the Yew [`BrowserStore`] only wires
//! those decisions to `/api/list` + `/api/unlock` behind a [`RequestSeq`].
//!
//! One invariant three components depend on: `path` is always the directory
//! the visitor asked for, even when the answer was "locked" or an error. The
//! breadcrumb, the modal's title and the retry button all read it, and none
//! of them has to know which of the three happened.
//!
//! Stale protection: `spawn_local` futures are not cancelled when the view
//! unmounts, so **every** continuation checks its [`RequestSeq`] ticket with
//! `is_current` before writing state (see [`gated`]). The initial
//! `begin_load` write happens synchronously with a just-issued ticket, so it
//! is current by construction and the previous listing stays on screen while
//! the new one is in flight.

use futures_util::future::LocalBoxFuture;
use yew::prelude::*;

use crate::api::{list_path, post_unlock, ApiError};
use crate::lib::path::{normalize_drive_path, spell_like};
use crate::lib::sort::{sort_items, SortBy, SortDir};
use crate::types::{Item, ListResponse};

use super::request_seq::RequestSeq;

/// The whole state the browser view renders.
#[derive(Debug, Clone, PartialEq)]
pub struct BrowserState {
    /// The directory on screen — the one that was asked for, whatever the answer was.
    pub path: String,
    /// The listing, already sorted. Empty while locked, loading, or failed.
    pub items: Vec<Item>,
    /// The server hit its 2000-item cap, so the listing is a prefix of the directory.
    pub truncated: bool,
    /// A listing request is in flight.
    pub loading: bool,
    /// Why the last load failed, in Chinese; `""` when it did not.
    pub error: String,
    /// Which kind of failure `error` describes, so the view can offer the right way out.
    /// `None` when there is no failure.
    pub failure: Option<FailureKind>,
    /// The ancestor directory that wants a password (spelled the way the
    /// visitor's path spells it), or `None` when nothing is waiting to be unlocked.
    pub locked_at: Option<String>,
}

/// How a load failed, in the four ways the UI can do anything about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// The site session is gone (401 `unauthorized`).
    Login,
    /// The OneDrive refresh token died (500 `reauthorize`).
    Reauthorize,
    /// No OneDrive authorization has been stored yet (503 `unconfigured`).
    Unconfigured,
    /// Anything else: network failure, Graph 5xx, a deleted folder — retryable.
    Generic,
}

/// The initial state: nothing loaded, nothing asked for yet.
pub fn initial_browser_state() -> BrowserState {
    BrowserState {
        path: "/".to_string(),
        items: Vec::new(),
        truncated: false,
        loading: false,
        error: String::new(),
        failure: None,
        locked_at: None,
    }
}

impl Default for BrowserState {
    fn default() -> Self {
        initial_browser_state()
    }
}

/// The store shape after a successful listing.
///
/// `locked` is the branch that matters: the backend answers **200** with
/// `locked: true`, an empty `items` and a `lockedAt` naming the ancestor that
/// carries the `.password` — so the lock flow reads it from the body, never
/// from an error. Setting `locked_at` is what opens the modal; a normal
/// listing clears it, which is also what closes it after a successful unlock.
///
/// The path shown is the one the visitor navigated, **not** the one the
/// server echoes: the backend lowercases and NFC-normalises its echo, so
/// `/相册/Photos` comes back as `/相册/photos` and the breadcrumb would
/// contradict the card the visitor just clicked. The requested path is what a
/// folder click built out of the listing's own `name`, so it is the only
/// spelling here that carries the real case. `locked_at` is spelled the same
/// way, via [`spell_like`]: it is the *display* spelling (and what the view
/// posts back to `/api/unlock`, which the backend re-normalises).
pub fn list_state(
    response: ListResponse,
    requested: &str,
    by: SortBy,
    dir: SortDir,
) -> BrowserState {
    let locked_at = match (&response.locked, &response.locked_at) {
        (true, Some(at)) => Some(spell_like(requested, at)),
        _ => None,
    };
    BrowserState {
        path: normalize_drive_path(requested),
        items: sort_items(&response.items, by, dir),
        truncated: response.truncated,
        loading: false,
        error: String::new(),
        failure: None,
        locked_at,
    }
}

/// Why a load failed, and what to say about it.
///
/// Branching is on `ApiError.code`, never on the message: the codes are the
/// backend's contract, and its messages are already Chinese prose that may be
/// reworded. The four cases the UI can act on:
///
/// - `unauthorized` (401): the site session is gone — the visitor must log in again.
/// - `reauthorize` (500): the OneDrive refresh token died. This is *not* a
///   server bug and not a login problem; only the visitor can renew it.
/// - `unconfigured` (503): no OneDrive authorization has been stored yet. Only
///   the admin can fix it, so this is its own kind rather than "retry". Note
///   it keys on the backend's own code, never on a status: `upstream` is the
///   code for *every* 5xx (Graph throttling, a proxy's non-JSON 502/503, and
///   status-0 transport failures), and all three are worth a retry.
/// - anything else: say what happened and offer a retry, and never pretend
///   the directory is empty.
pub fn describe_failure(error: &ApiError) -> (FailureKind, String) {
    match error.code.as_str() {
        "unauthorized" => (FailureKind::Login, nonempty(&error.message, "请先登录")),
        "reauthorize" => (
            FailureKind::Reauthorize,
            nonempty(&error.message, "OneDrive 授权已失效，请重新授权"),
        ),
        "unconfigured" => (
            FailureKind::Unconfigured,
            nonempty(&error.message, "OneDrive 尚未授权"),
        ),
        _ => (
            FailureKind::Generic,
            nonempty(&error.message, "网络请求失败，请稍后重试"),
        ),
    }
}

fn nonempty(message: &str, fallback: &str) -> String {
    if message.is_empty() {
        fallback.to_string()
    } else {
        message.to_string()
    }
}

/// The store shape after a failed listing: the path survives, the listing does not.
pub fn failure_state(requested: &str, kind: FailureKind, message: String) -> BrowserState {
    BrowserState {
        path: normalize_drive_path(requested),
        error: message,
        failure: Some(kind),
        ..initial_browser_state()
    }
}

/// The preview the address bar asks for, or `None` when nothing should be on screen.
///
/// Four listing states guarantee the file cannot be read, and in each the
/// query is left alone so the preview comes back on its own once the state
/// clears: a locked directory, and the login / reauthorize / unconfigured
/// failures where every endpoint refuses. A *generic* listing failure is not
/// on the list: a folder whose listing timed out can still hold a perfectly
/// readable file, and each viewer reports its own failure honestly.
///
/// `drive_path` is the route's directory. The preview is only resolved
/// while the state's directory *is* the route's: during a navigation the
/// state still holds the previous directory's listing (`begin_load` keeps
/// it on screen, and the route changes before the load effect runs), so
/// resolving against it could bind a same-named file in the old directory —
/// wrong resume seek, heart snapshot and progress reports. The overlay is
/// therefore suppressed until the listing lands; a failure lands on the
/// requested path (`failure_state`), so a generic-failure deep-link preview
/// still appears.
pub fn preview_to_show(
    state: &BrowserState,
    preview: Option<String>,
    drive_path: &str,
) -> Option<String> {
    let path = preview?;
    if normalize_drive_path(&state.path) != normalize_drive_path(drive_path) {
        return None;
    }
    if state.locked_at.is_some() {
        return None;
    }
    match state.failure {
        Some(FailureKind::Login | FailureKind::Reauthorize | FailureKind::Unconfigured) => None,
        _ => Some(path),
    }
}

/// Marks a load in flight on the *current* state: the old listing stays
/// visible while the new one is in flight, which is what makes navigating
/// back to a visited folder feel instant.
fn begin_load(current: &BrowserState) -> BrowserState {
    BrowserState {
        loading: true,
        ..current.clone()
    }
}

/// The next state if `ticket` is still the latest issued, else the current
/// state untouched. The single stale-response gate every load continuation
/// writes through.
fn gated(
    current: &BrowserState,
    seq: &RequestSeq,
    ticket: u64,
    next: BrowserState,
) -> BrowserState {
    if seq.is_current(ticket) {
        next
    } else {
        current.clone()
    }
}

/// Re-sorts the already-loaded items; touches nothing else.
fn sorted_state(current: &BrowserState, by: SortBy, dir: SortDir) -> BrowserState {
    BrowserState {
        items: sort_items(&current.items, by, dir),
        ..current.clone()
    }
}

/// What a view may do to the store. Hook-local today (one per `BrowserView`);
/// if it is ever shared through Yew context, the equality below is the rule
/// that keeps propagation working: **snapshot and identity**, never identity
/// alone — Yew's `ContextProvider` only notifies consumers when the new
/// context compares unequal, so an identity-only `PartialEq` would freeze
/// every consumer on its first render (the Task 4 `SiteStore` bug).
#[derive(Clone)]
pub struct BrowserStore {
    handle: UseStateHandle<BrowserState>,
    seq: RequestSeq,
    sort: UseStateHandle<(SortBy, SortDir)>,
}

impl PartialEq for BrowserStore {
    fn eq(&self, other: &Self) -> bool {
        self.handle == other.handle && self.seq.same(&other.seq) && self.sort == other.sort
    }
}

impl BrowserStore {
    /// The current snapshot.
    pub fn state(&self) -> BrowserState {
        (*self.handle).clone()
    }

    /// Lists `path`, replacing the state with whatever the server said.
    ///
    /// Requests are numbered so the newest wins: a visitor who clicks three
    /// folders in a row must end up looking at the last one, not at whichever
    /// reply arrived first. The continuation writes only through [`gated`],
    /// so a superseded reply — success or failure — changes nothing.
    pub fn load(&self, path: String) -> LocalBoxFuture<'static, ()> {
        let target = normalize_drive_path(&path);
        let ticket = self.seq.next();
        // Issued (and current) just now: the old listing stays visible.
        self.handle.set(begin_load(&self.state()));
        let handle = self.handle.clone();
        let seq = self.seq.clone();
        let sort = self.sort.clone();
        Box::pin(async move {
            match list_path(&target).await {
                Ok(response) => {
                    let (by, dir) = *sort;
                    let next = list_state(response, &target, by, dir);
                    let current = (*handle).clone();
                    handle.set(gated(&current, &seq, ticket, next));
                }
                Err(error) => {
                    let (kind, message) = describe_failure(&error);
                    let next = failure_state(&target, kind, message);
                    let current = (*handle).clone();
                    handle.set(gated(&current, &seq, ticket, next));
                }
            }
        })
    }

    /// Re-lists the directory currently on screen.
    pub fn reload(&self) -> LocalBoxFuture<'static, ()> {
        self.load(self.state().path)
    }

    /// Submits a password for `locked_at`.
    ///
    /// On success the lock is cleared and the *original* path is listed
    /// again — the visitor asked for `/a/b`, and `/a` unlocking is only the
    /// means. Resolves with the directory the server unlocked, spelled the
    /// way the visitor's own path spells it. On failure the state is left
    /// untouched (the lock stays in place for the next attempt) and the
    /// backend's `ApiError` is handed back.
    ///
    /// The unlock takes its own sequence ticket before asking, and re-checks
    /// it after the server answers: if a newer load started meanwhile, that
    /// load owns the state and the unlock writes nothing — it neither clears
    /// the newer listing's lock nor reloads the path it has left behind.
    pub fn unlock(
        &self,
        locked_at: String,
        password: String,
    ) -> LocalBoxFuture<'static, Result<String, ApiError>> {
        let store = self.clone();
        let seq = self.seq.clone();
        let ticket = self.seq.next();
        Box::pin(async move {
            let response = post_unlock(&locked_at, &password).await?;
            // The visitor's own spelling of the directory that was asked for,
            // read before the reload rewrites the state.
            let target = store.state().path;
            let spelled = spell_like(
                &target,
                if response.path.is_empty() {
                    &locked_at
                } else {
                    &response.path
                },
            );
            if !seq.is_current(ticket) {
                return Ok(spelled);
            }
            // The lock is gone the moment the server says so, so the prompt
            // closes before the reload — and if the reload then fails for
            // another reason, that failure is what the visitor should see.
            let mut cleared = store.state();
            cleared.locked_at = None;
            store.handle.set(cleared);
            store.load(target).await;
            Ok(spelled)
        })
    }

    /// Changes the sort; re-sorts what is already loaded rather than refetching.
    pub fn set_sort(&self, by: SortBy, dir: SortDir) {
        self.sort.set((by, dir));
        let current = self.state();
        self.handle.set(sorted_state(&current, by, dir));
    }
}

/// Creates a store bound to one browser view.
///
/// The handle is stable across re-renders, so every clone talks to the same
/// state. The sort lives beside the listing state rather than inside it: it
/// is the view's control, and keeping it out of the snapshot means a re-sort
/// cannot be mistaken for new data.
#[hook]
pub fn use_browser_store() -> BrowserStore {
    let handle = use_state_eq(initial_browser_state);
    let seq_handle = use_state(RequestSeq::default);
    let seq = (*seq_handle).clone();
    let sort = use_state_eq(|| (SortBy::Name, SortDir::Asc));
    BrowserStore { handle, seq, sort }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::ApiError;
    use crate::lib::sort::{SortBy, SortDir};
    use crate::types::{Item, ItemKind, ListResponse};

    fn item(name: &str) -> Item {
        Item {
            id: name.to_string(),
            name: name.to_string(),
            kind: ItemKind::File,
            size: None,
            modified: None,
            progress: None,
        }
    }

    fn folder(name: &str) -> Item {
        Item {
            kind: ItemKind::Folder,
            ..item(name)
        }
    }

    fn response() -> ListResponse {
        ListResponse {
            path: "/".to_string(),
            locked: false,
            locked_at: None,
            truncated: false,
            items: Vec::new(),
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
    fn list_state_ordinary_listing_sorts_and_keeps_requested_case() {
        let mut resp = response();
        resp.path = "/相册/photos".to_string();
        resp.truncated = true;
        resp.items = vec![item("a.png"), folder("相册")];
        let state = list_state(resp, "/相册/Photos", SortBy::Name, SortDir::Asc);
        assert_eq!(state.path, "/相册/Photos");
        assert!(state.truncated);
        assert_eq!(state.locked_at, None);
        assert_eq!(state.error, "");
        assert_eq!(state.failure, None);
        assert!(!state.loading);
        let names: Vec<&str> = state.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["相册", "a.png"]);
    }

    #[test]
    fn list_state_locked_200_uses_locked_at_with_requested_case() {
        let mut resp = response();
        resp.path = "/myphotos/2024".to_string();
        resp.locked = true;
        resp.locked_at = Some("/myphotos".to_string());
        let state = list_state(resp, "/MyPhotos/2024", SortBy::Name, SortDir::Asc);
        assert_eq!(state.path, "/MyPhotos/2024");
        assert_eq!(state.locked_at.as_deref(), Some("/MyPhotos"));
        assert!(state.items.is_empty());
        assert_eq!(state.error, "");
        assert_eq!(state.failure, None);
    }

    #[test]
    fn list_state_clears_lock_when_not_locked_even_if_echoed() {
        let mut resp = response();
        resp.locked_at = Some("/a".to_string());
        let state = list_state(resp, "/a/b", SortBy::Name, SortDir::Asc);
        assert_eq!(state.locked_at, None);
    }

    #[test]
    fn describe_failure_maps_login_reauthorize_unconfigured_generic() {
        assert_eq!(
            describe_failure(&api_error("unauthorized", "请先登录", 401)),
            (FailureKind::Login, "请先登录".to_string())
        );
        assert_eq!(
            describe_failure(&api_error(
                "reauthorize",
                "OneDrive 授权已失效，请重新授权",
                500
            ))
            .0,
            FailureKind::Reauthorize
        );
        assert_eq!(
            describe_failure(&api_error("unconfigured", "OneDrive 尚未授权", 503)),
            (FailureKind::Unconfigured, "OneDrive 尚未授权".to_string())
        );
        assert_eq!(
            describe_failure(&api_error(
                "upstream",
                "上游请求失败：graph returned 429",
                503
            ))
            .0,
            FailureKind::Generic
        );
        assert_eq!(
            describe_failure(&api_error("upstream", "网络请求失败：Failed to fetch", 0)).0,
            FailureKind::Generic
        );
        assert_eq!(
            describe_failure(&api_error("not_found", "资源不存在", 404)),
            (FailureKind::Generic, "资源不存在".to_string())
        );
    }

    #[test]
    fn describe_failure_falls_back_to_copy_without_message() {
        assert_eq!(
            describe_failure(&api_error("unauthorized", "", 401)),
            (FailureKind::Login, "请先登录".to_string())
        );
        assert_eq!(
            describe_failure(&api_error("reauthorize", "", 500)).1,
            "OneDrive 授权已失效，请重新授权"
        );
        assert_eq!(
            describe_failure(&api_error("unconfigured", "", 503)).1,
            "OneDrive 尚未授权"
        );
        let generic = describe_failure(&api_error("internal", "", 500));
        assert_eq!(generic.0, FailureKind::Generic);
        assert!(!generic.1.is_empty());
    }

    #[test]
    fn failure_state_keeps_path_drops_items() {
        let state = failure_state("/相册/2024", FailureKind::Generic, "资源不存在".to_string());
        assert_eq!(state.path, "/相册/2024");
        assert_eq!(
            state.items.len(),
            0,
            "stale listing must not survive a failure"
        );
        assert_eq!(state.error, "资源不存在");
        assert_eq!(state.failure, Some(FailureKind::Generic));
        assert!(!state.truncated);
        assert_eq!(state.locked_at, None);
    }

    #[test]
    fn begin_load_keeps_old_items_visible() {
        let current = BrowserState {
            path: "/相册".to_string(),
            items: vec![item("a.png")],
            truncated: true,
            loading: false,
            error: String::new(),
            failure: None,
            locked_at: None,
        };
        let next = begin_load(&current);
        assert!(next.loading);
        assert_eq!(next.items, current.items);
        assert_eq!(next.path, current.path);
        assert!(next.truncated);
    }

    #[test]
    fn stale_ticket_cannot_replace_newer_listing() {
        let seq = RequestSeq::default();
        let first = seq.next();
        let second = seq.next();
        let current = BrowserState {
            path: "/快".to_string(),
            items: vec![item("b.png")],
            truncated: false,
            loading: false,
            error: String::new(),
            failure: None,
            locked_at: None,
        };
        let mut stale_resp = response();
        stale_resp.path = "/慢".to_string();
        stale_resp.items = vec![item("a.png")];
        let stale_next = list_state(stale_resp, "/慢", SortBy::Name, SortDir::Asc);
        assert_eq!(gated(&current, &seq, first, stale_next), current);
        let mut fresh_resp = response();
        fresh_resp.path = "/快".to_string();
        fresh_resp.items = vec![item("b.png")];
        let fresh_next = list_state(fresh_resp, "/快", SortBy::Name, SortDir::Asc);
        assert_eq!(gated(&current, &seq, second, fresh_next).path, "/快");
    }

    #[test]
    fn set_sort_reorders_only_local_items() {
        let current = BrowserState {
            path: "/".to_string(),
            items: vec![item("a.png"), item("b.png")],
            truncated: false,
            loading: false,
            error: String::new(),
            failure: None,
            locked_at: None,
        };
        let next = sorted_state(&current, SortBy::Name, SortDir::Desc);
        let names: Vec<&str> = next.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["b.png", "a.png"]);
        assert_eq!(next.path, "/");
        assert_eq!(next.items.len(), 2);
    }

    #[test]
    fn preview_suppression_rules() {
        let mut state = initial_browser_state();
        assert_eq!(
            preview_to_show(&state, Some("/相册/a.jpg".to_string()), "/"),
            Some("/相册/a.jpg".to_string())
        );
        state.failure = Some(FailureKind::Generic);
        assert_eq!(
            preview_to_show(&state, Some("/相册/a.jpg".to_string()), "/"),
            Some("/相册/a.jpg".to_string()),
            "generic failure still allows preview"
        );
        for kind in [
            FailureKind::Login,
            FailureKind::Reauthorize,
            FailureKind::Unconfigured,
        ] {
            state.failure = Some(kind);
            assert_eq!(
                preview_to_show(&state, Some("/相册/a.jpg".to_string()), "/"),
                None,
                "{kind:?}"
            );
        }
        state.failure = None;
        state.locked_at = Some("/相册".to_string());
        assert_eq!(
            preview_to_show(&state, Some("/相册/a.jpg".to_string()), "/"),
            None
        );
        state.locked_at = None;
        assert_eq!(preview_to_show(&state, None, "/"), None);
    }

    #[test]
    fn preview_gated_while_loading_a_different_directory() {
        // A panel handoff / deep link writes dir+preview in one navigation,
        // but the listing for the new directory is still in flight and the
        // state still holds the previous directory's items. Resolving the
        // preview against those items would bind a same-named file in the
        // old directory.
        let loading_old = BrowserState {
            path: "/旧".to_string(),
            items: vec![item("a.jpg")],
            loading: true,
            ..initial_browser_state()
        };
        assert_eq!(
            preview_to_show(&loading_old, Some("/新/a.jpg".to_string()), "/新"),
            None,
            "loading a different directory must suppress the overlay"
        );
        // Same directory still loading (a reload): the preview stays.
        assert_eq!(
            preview_to_show(&loading_old, Some("/旧/a.jpg".to_string()), "/旧"),
            Some("/旧/a.jpg".to_string())
        );
        // The route's trailing slash spelling is the same directory.
        assert_eq!(
            preview_to_show(&loading_old, Some("/旧/a.jpg".to_string()), "/旧/"),
            Some("/旧/a.jpg".to_string())
        );
        // A generic failure lands on the requested path, so a deep-link
        // preview into the failed directory still appears.
        let failed = failure_state("/新", FailureKind::Generic, "读取失败".to_string());
        assert_eq!(
            preview_to_show(&failed, Some("/新/a.jpg".to_string()), "/新"),
            Some("/新/a.jpg".to_string())
        );
        // Not loading yet (the route changed but the load effect has not
        // run): still another directory's listing, still suppressed.
        let idle_old = BrowserState {
            loading: false,
            ..loading_old.clone()
        };
        assert_eq!(
            preview_to_show(&idle_old, Some("/新/a.jpg".to_string()), "/新"),
            None
        );
    }

    #[test]
    fn initial_state_is_root_empty_and_idle() {
        let state = initial_browser_state();
        assert_eq!(state.path, "/");
        assert!(state.items.is_empty());
        assert!(!state.truncated);
        assert!(!state.loading);
        assert_eq!(state.error, "");
        assert_eq!(state.failure, None);
        assert_eq!(state.locked_at, None);
    }
}
