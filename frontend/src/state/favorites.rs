//! 收藏 (spec §6.8): the list the heart button and the 收藏 panel share.
//!
//! A port of the old Solid `frontend/src/stores/favorites.ts`. The state is
//! a Yew `UseStateHandle`, but every decision that fills it is a plain
//! function below — [`is_favorited`], [`with_favorite`], [`without_favorite`],
//! [`heart_state`], [`describe_favorites_failure`], the refresh transitions
//! and [`toggle_plan`]/[`undo_toggle`] — so the interesting parts are
//! testable without a DOM; the Yew [`FavoritesStore`] only wires those
//! decisions to the API behind a [`RequestSeq`].
//!
//! ### Why one store rather than a fetch per heart button
//!
//! The heart in the preview overlay and the rows of the 收藏 panel describe
//! the same list, and they must agree: unfavouriting from the panel has to
//! empty the heart, and favouriting from the overlay has to grow the panel.
//! The list is created once at the app root and handed down through context.
//!
//! ### The order, and the rollback that covers one write only
//!
//! The server returns newest first and, for an item already favourited,
//! keeps the **original** `addedAt` (idempotent add — `add_favorite` in
//! `src/web/api.rs`). The optimistic insert respects the same rule. And when
//! a *write* fails, [`undo_toggle`] undoes only that write's effect on the
//! current list — a wholesale restore of the pre-click list would clobber
//! any other toggle that landed meanwhile. Once the write has landed,
//! nothing that happens afterwards may put the list back: the follow-up
//! refresh's failure leaves the optimistic rows (and only sets `error`), so
//! a bad GET never empties a heart the database says is filled.

use futures_util::future::LocalBoxFuture;
use yew::prelude::*;

use crate::api::{add_favorite, list_favorites, remove_favorite, ApiError};
use crate::types::{Favorite, ItemSnapshot};

use super::recent::now_ms;
use super::request_seq::RequestSeq;

/// What the panel renders, and what the heart button reads.
#[derive(Debug, Clone, PartialEq)]
pub struct FavoritesState {
    /// Newest first, exactly as the server sent it.
    pub items: Vec<Favorite>,
    /// A list request is in flight.
    pub loading: bool,
    /// Why the last load failed, in Chinese; `""` when it did not.
    pub error: String,
    /// The list has been fetched at least once, so an empty list is a fact
    /// rather than a first frame.
    pub loaded: bool,
}

impl Default for FavoritesState {
    fn default() -> Self {
        initial_favorites_state()
    }
}

/// The store's whole state, spelled out once.
pub fn initial_favorites_state() -> FavoritesState {
    FavoritesState {
        items: Vec::new(),
        loading: false,
        error: String::new(),
        loaded: false,
    }
}

/// Whether `itemId` is in the list. Matched on the id, which is the only key
/// the server knows — and never on `""`: the backend answers 400 for an
/// empty itemId, and a `""` in both places would read as "saved".
pub fn is_favorited(items: &[Favorite], item_id: &str) -> bool {
    !item_id.is_empty() && items.iter().any(|each| each.item_id == item_id)
}

/// What a heart button may claim: `unknown` until the list has been read,
/// then filled or empty. A fresh page load has an empty list because nothing
/// has fetched it yet, and a heart that rendered ♡ there would assert a
/// negative it does not know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeartState {
    Unknown,
    Saved,
    Unsaved,
}

/// The three states above, from the two facts a button has.
pub fn heart_state(loaded: bool, saved: bool) -> HeartState {
    if !loaded {
        HeartState::Unknown
    } else if saved {
        HeartState::Saved
    } else {
        HeartState::Unsaved
    }
}

/// The list after adding `snapshot`, newest first.
///
/// Idempotent in the server's own shape: an item already present keeps its
/// `addedAt` — so a re-add cannot shuffle the panel — while its name and
/// path are refreshed to what the listing says now. An empty id adds no row:
/// a blank line at the top of the panel that no click could ever remove.
pub fn with_favorite(items: &[Favorite], snapshot: &ItemSnapshot, added_at: u64) -> Vec<Favorite> {
    if snapshot.item_id.is_empty() {
        return items.to_vec();
    }
    if is_favorited(items, &snapshot.item_id) {
        return items
            .iter()
            .map(|each| {
                if each.item_id == snapshot.item_id {
                    Favorite {
                        item_id: snapshot.item_id.clone(),
                        name: snapshot.name.clone(),
                        path: snapshot.path.clone(),
                        kind: snapshot.kind.clone(),
                        added_at: each.added_at,
                    }
                } else {
                    each.clone()
                }
            })
            .collect();
    }
    let mut next = vec![Favorite {
        item_id: snapshot.item_id.clone(),
        name: snapshot.name.clone(),
        path: snapshot.path.clone(),
        kind: snapshot.kind.clone(),
        added_at: added_at as i64,
    }];
    next.extend(items.iter().cloned());
    next
}

/// The list after removing `itemId`; unchanged when it was not there, or
/// when there was no id to match.
pub fn without_favorite(items: &[Favorite], item_id: &str) -> Vec<Favorite> {
    if item_id.is_empty() {
        return items.to_vec();
    }
    items
        .iter()
        .filter(|each| each.item_id != item_id)
        .cloned()
        .collect()
}

/// Why a favourites call failed, in the visitor's words. Branching is on
/// `ApiError.code`, never on the message.
pub fn describe_favorites_failure(error: &ApiError) -> String {
    match error.code.as_str() {
        "unauthorized" => "登录已过期，重新登录后可查看收藏。".to_string(),
        "not_found" => "这个文件已经不在网盘里了。".to_string(),
        _ => {
            if error.message.is_empty() {
                "收藏读取失败，请稍后重试".to_string()
            } else {
                error.message.clone()
            }
        }
    }
}

/// The store shape after a successful read: the server's list, known.
pub fn refresh_success_state(_prev: &FavoritesState, items: Vec<Favorite>) -> FavoritesState {
    FavoritesState {
        items,
        loading: false,
        error: String::new(),
        loaded: true,
    }
}

/// The store shape after a failed read. `loaded` is deliberately left
/// alone: it means "at least one read succeeded", and a later failure does
/// not take that back — the rows already on screen are still the best
/// answer, and a heart that flipped to unknown after a request had finished
/// would sit disabled forever. A first failure therefore leaves it false,
/// so the next preview asks again rather than inheriting permanent silence.
pub fn refresh_failure_state(prev: &FavoritesState, error: String) -> FavoritesState {
    FavoritesState {
        loading: false,
        error,
        items: prev.items.clone(),
        loaded: prev.loaded,
    }
}

/// Whether a read should be started: not when the list is already known,
/// and not while one is in flight (callers share the in-flight request
/// instead of duplicating it).
pub fn should_load(state: &FavoritesState) -> bool {
    !state.loaded && !state.loading
}

/// One optimistic toggle, spelled out so the write's failure can undo
/// exactly it: the list it produced, which direction it went, and — for a
/// removal — the row and index it took out.
#[derive(Debug, Clone, PartialEq)]
pub struct TogglePlan {
    pub next: Vec<Favorite>,
    pub adding: bool,
    pub removed: Option<(usize, Favorite)>,
}

/// What a toggle of `snapshot` does to `items`, optimistically. An empty id
/// changes nothing.
pub fn toggle_plan(items: &[Favorite], snapshot: &ItemSnapshot, added_at_ms: i64) -> TogglePlan {
    if snapshot.item_id.is_empty() {
        return TogglePlan {
            next: items.to_vec(),
            adding: false,
            removed: None,
        };
    }
    if is_favorited(items, &snapshot.item_id) {
        let removed = items
            .iter()
            .position(|each| each.item_id == snapshot.item_id)
            .map(|index| (index, items[index].clone()));
        TogglePlan {
            next: without_favorite(items, &snapshot.item_id),
            adding: false,
            removed,
        }
    } else {
        TogglePlan {
            next: with_favorite(items, snapshot, added_at_ms as u64),
            adding: true,
            removed: None,
        }
    }
}

/// Undoes `plan` on the list as it stands *now* — which may already hold
/// other toggles that landed after this one started. An add is undone by
/// removing the id again; a removal is undone by putting the original row
/// back at its original index (unless something re-added it meanwhile).
pub fn undo_toggle(
    items: &[Favorite],
    snapshot: &ItemSnapshot,
    plan: &TogglePlan,
) -> Vec<Favorite> {
    if plan.adding {
        return without_favorite(items, &snapshot.item_id);
    }
    match &plan.removed {
        None => items.to_vec(),
        Some((index, row)) => {
            if is_favorited(items, &row.item_id) {
                items.to_vec()
            } else {
                let at = (*index).min(items.len());
                let mut next = items.to_vec();
                next.insert(at, row.clone());
                next
            }
        }
    }
}

/// The store handed to the shell, the panels and every heart through Yew
/// context — one per app, created at the root and shared through context.
///
/// `PartialEq` is snapshot **and** identity (the controller ruling that
/// overrides the brief's identity-only note): Yew's `ContextProvider` only
/// notifies `use_context` consumers when the new context compares unequal,
/// so equality must turn false the moment a load settles or a toggle lands
/// (the snapshot changes) or every consumer would freeze on its first
/// render — while a freshly created store, whose empty snapshot equals the
/// old one's, must still be a different context (the shared
/// [`RequestSeq`] cell differs). This is the `SiteStore` rule.
#[derive(Clone)]
pub struct FavoritesStore {
    handle: UseStateHandle<FavoritesState>,
    seq: RequestSeq,
}

impl PartialEq for FavoritesStore {
    fn eq(&self, other: &Self) -> bool {
        self.handle == other.handle && self.seq.same(&other.seq)
    }
}

impl FavoritesStore {
    /// The current snapshot.
    pub fn state(&self) -> FavoritesState {
        (*self.handle).clone()
    }

    /// Fetches the list. Called when the panel opens, not on every page
    /// load. The request is numbered and `loading` is set synchronously, so
    /// a second caller in the same tick already sees the read in flight —
    /// which is what lets [`Self::ensure_loaded`] share one request.
    /// A superseded read writes nothing; a failed read keeps the rows and
    /// the `loaded` fact (see [`refresh_failure_state`]).
    pub fn refresh(&self) -> LocalBoxFuture<'static, ()> {
        let handle = self.handle.clone();
        let seq = self.seq.clone();
        let ticket = seq.next();
        let previous = self.state();
        handle.set(FavoritesState {
            loading: true,
            ..previous.clone()
        });
        Box::pin(async move {
            match list_favorites().await {
                Ok(items) => {
                    if seq.is_current(ticket) {
                        handle.set(refresh_success_state(&previous, items));
                    }
                }
                Err(error) => {
                    if seq.is_current(ticket) {
                        // Built from the state as it stands now, so a toggle
                        // that landed during the read is not clobbered.
                        let current = (*handle).clone();
                        handle.set(refresh_failure_state(
                            &current,
                            describe_favorites_failure(&error),
                        ));
                    }
                }
            }
        })
    }

    /// Fetches the list if nothing has fetched it yet, and shares one
    /// in-flight request between callers: a no-op once loaded or while
    /// loading (see [`should_load`]). The heart in a preview needs the list
    /// before it can render an answer, and on a fresh page load there is no
    /// panel to have fetched it.
    pub fn ensure_loaded(&self) -> LocalBoxFuture<'static, ()> {
        if should_load(&self.state()) {
            self.refresh()
        } else {
            Box::pin(std::future::ready(()))
        }
    }

    /// Whether the heart should be filled for `item_id`.
    pub fn has(&self, item_id: &str) -> bool {
        is_favorited(&self.state().items, item_id)
    }

    /// Applies the optimistic half of a toggle to the local list only — no
    /// network. The test seam the WASM panel tests drive ("一处添加/删除后
    /// 另一处同步" without a server), built from the same [`toggle_plan`]
    /// the real [`Self::toggle`] writes through.
    pub fn apply_toggle(&self, snapshot: &ItemSnapshot, added_at_ms: i64) -> bool {
        let plan = toggle_plan(&self.state().items, snapshot, added_at_ms);
        let adding = plan.adding;
        self.handle.set(FavoritesState {
            items: plan.next,
            error: String::new(),
            ..self.state()
        });
        adding
    }

    /// Replaces the local list with a known one (`loaded`, no error).
    /// Test seam for preloading a panel without a server behind it.
    pub fn seed(&self, items: Vec<Favorite>) {
        self.handle.set(FavoritesState {
            items,
            loading: false,
            error: String::new(),
            loaded: true,
        });
    }

    /// Adds or removes `snapshot`, whichever the list does not already say.
    ///
    /// Optimistic: the list changes in the same tick as the click, then the
    /// write goes out. A failed *write* rolls back only this toggle (see
    /// [`undo_toggle`]) and leaves the reason in `error`. A successful
    /// write is followed by a refresh so the server's own order and
    /// `addedAt` values win — and a refresh failure there must not undo the
    /// write that landed, so it costs at most a stale row, never the click.
    pub fn toggle(&self, snapshot: ItemSnapshot) -> LocalBoxFuture<'static, ()> {
        if snapshot.item_id.is_empty() {
            // Nothing to key a write on; the backend would answer 400.
            self.handle.set(FavoritesState {
                error: "这个文件还不能收藏。".to_string(),
                ..self.state()
            });
            return Box::pin(std::future::ready(()));
        }
        let plan = toggle_plan(&self.state().items, &snapshot, now_ms());
        self.handle.set(FavoritesState {
            items: plan.next.clone(),
            error: String::new(),
            ..self.state()
        });
        let store = self.clone();
        let handle = self.handle.clone();
        Box::pin(async move {
            let write = if plan.adding {
                add_favorite(&snapshot).await
            } else {
                remove_favorite(&snapshot.item_id).await
            };
            if let Err(error) = write {
                let current = (*handle).clone();
                handle.set(FavoritesState {
                    items: undo_toggle(&current.items, &snapshot, &plan),
                    error: describe_favorites_failure(&error),
                    ..current
                });
                return;
            }
            store.refresh().await;
        })
    }
}

/// Creates the one favorites store for this component tree. Call it in the
/// app root; the returned handle is stable across re-renders, so every
/// clone handed to context (and every heart) talks to the same list.
#[hook]
pub fn use_favorites_store() -> FavoritesStore {
    let handle = use_state_eq(FavoritesState::default);
    let seq_handle = use_state(RequestSeq::default);
    let seq = (*seq_handle).clone();
    FavoritesStore { handle, seq }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::ApiError;

    fn favorite(item_id: &str, added_at: i64) -> Favorite {
        Favorite {
            item_id: item_id.to_string(),
            name: format!("{item_id}.mp4"),
            path: format!("/{item_id}.mp4"),
            kind: "video".to_string(),
            added_at,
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
    fn initial_state_is_empty_unloaded_and_idle() {
        let state = initial_favorites_state();
        assert!(state.items.is_empty());
        assert!(!state.loading);
        assert_eq!(state.error, "");
        assert!(!state.loaded);
    }

    #[test]
    fn is_favorited_matches_on_id_and_never_on_empty() {
        let items = vec![favorite("a", 1), favorite("b", 2)];
        assert!(is_favorited(&items, "a"));
        assert!(!is_favorited(&items, "c"));
        assert!(!is_favorited(&[favorite("", 1)], ""));
        let renamed = Favorite {
            path: "/old.mp4".to_string(),
            ..favorite("a", 1)
        };
        assert!(
            is_favorited(&[renamed], "a"),
            "a rename keeps the favourite"
        );
    }

    #[test]
    fn with_favorite_puts_new_item_on_top_with_given_added_at() {
        let next = with_favorite(&[favorite("a", 1)], &snapshot("b"), 5);
        let ids: Vec<&str> = next.iter().map(|f| f.item_id.as_str()).collect();
        assert_eq!(ids, vec!["b", "a"]);
        assert_eq!(next[0].added_at, 5);
    }

    #[test]
    fn with_favorite_readd_keeps_original_added_at_and_refreshes_row() {
        let items = vec![favorite("a", 1), favorite("b", 2)];
        let mut renamed = snapshot("a");
        renamed.name = "new.mp4".to_string();
        let next = with_favorite(&items, &renamed, 99);
        let added: Vec<i64> = next.iter().map(|f| f.added_at).collect();
        assert_eq!(added, vec![1, 2], "a re-add must not reorder the panel");
        assert_eq!(next[0].name, "new.mp4");
    }

    #[test]
    fn with_favorite_refuses_an_empty_id_and_does_not_mutate() {
        let items = vec![favorite("a", 1)];
        assert_eq!(with_favorite(&items, &snapshot(""), 9), items);
        let _ = with_favorite(&items, &snapshot("b"), 2);
        assert_eq!(items.len(), 1);
    }

    #[test]
    fn without_favorite_removes_only_the_matching_id() {
        let items = vec![favorite("a", 1), favorite("b", 2)];
        let removed = without_favorite(&items, "a");
        let ids: Vec<&str> = removed.iter().map(|f| f.item_id.as_str()).collect();
        assert_eq!(ids, vec!["b"]);
        assert_eq!(without_favorite(&items, "zz"), items);
        assert_eq!(
            without_favorite(&items, ""),
            items,
            "an empty id removes nothing"
        );
    }

    #[test]
    fn heart_state_is_unknown_until_loaded() {
        assert_eq!(heart_state(false, false), HeartState::Unknown);
        assert_eq!(heart_state(false, true), HeartState::Unknown);
        assert_eq!(heart_state(true, true), HeartState::Saved);
        assert_eq!(heart_state(true, false), HeartState::Unsaved);
    }

    #[test]
    fn describe_failure_branches_on_code_not_message() {
        assert_eq!(
            describe_favorites_failure(&api_error("unauthorized", "请先登录", 401)),
            "登录已过期，重新登录后可查看收藏。"
        );
        assert_eq!(
            describe_favorites_failure(&api_error("not_found", "该文件不存在", 404)),
            "这个文件已经不在网盘里了。"
        );
        assert_eq!(
            describe_favorites_failure(&api_error("upstream", "Graph 返回失败", 502)),
            "Graph 返回失败"
        );
        assert_eq!(
            describe_favorites_failure(&api_error("internal", "", 500)),
            "收藏读取失败，请稍后重试"
        );
    }

    #[test]
    fn refresh_success_marks_loaded_and_replaces_items() {
        let prev = initial_favorites_state();
        let next = refresh_success_state(&prev, vec![favorite("a", 1)]);
        assert!(next.loaded && !next.loading && next.error.is_empty());
        assert_eq!(next.items.len(), 1);
    }

    #[test]
    fn refresh_failure_keeps_items_and_loaded_fact() {
        // A later failure must not un-know a fact already read: the heart
        // flipping back to unknown would sit disabled forever.
        let prev = FavoritesState {
            items: vec![favorite("a", 1)],
            loading: true,
            error: String::new(),
            loaded: true,
        };
        let next = refresh_failure_state(&prev, "上游失败".to_string());
        assert_eq!(next.items, prev.items);
        assert!(next.loaded, "loaded means at-least-one-read-succeeded");
        assert!(!next.loading);
        assert_eq!(next.error, "上游失败");
    }

    #[test]
    fn refresh_failure_before_first_read_stays_unloaded() {
        let prev = initial_favorites_state();
        let next = refresh_failure_state(&prev, "boom".to_string());
        assert!(!next.loaded, "the next preview must try again");
    }

    #[test]
    fn should_load_gates_on_loaded_and_loading() {
        let mut state = initial_favorites_state();
        assert!(should_load(&state), "never read: load");
        state.loading = true;
        assert!(!should_load(&state), "in flight: share, do not duplicate");
        state.loading = false;
        state.loaded = true;
        assert!(!should_load(&state), "already read: do not ask again");
    }

    #[test]
    fn toggle_plan_adds_optimistically_and_undo_removes_only_that_write() {
        let items = vec![favorite("a", 1)];
        let plan = toggle_plan(&items, &snapshot("b"), 7);
        assert!(plan.adding);
        assert_eq!(plan.next[0].item_id, "b");
        assert_eq!(plan.next[0].added_at, 7);
        // Another write lands meanwhile; undoing ours must not clobber it.
        let mut current = plan.next.clone();
        current.insert(0, favorite("c", 9));
        let undone = undo_toggle(&current, &snapshot("b"), &plan);
        let ids: Vec<&str> = undone.iter().map(|f| f.item_id.as_str()).collect();
        assert_eq!(ids, vec!["c", "a"]);
    }

    #[test]
    fn toggle_plan_removes_and_undo_restores_row_at_its_place() {
        let items = vec![favorite("a", 1), favorite("b", 2), favorite("c", 3)];
        let plan = toggle_plan(&items, &snapshot("b"), 9);
        assert!(!plan.adding);
        let ids: Vec<&str> = plan.next.iter().map(|f| f.item_id.as_str()).collect();
        assert_eq!(ids, vec!["a", "c"]);
        let undone = undo_toggle(&plan.next, &snapshot("b"), &plan);
        assert_eq!(undone, items, "the removed row returns with its addedAt");
    }

    #[test]
    fn toggle_plan_refuses_empty_id() {
        let items = vec![favorite("a", 1)];
        let plan = toggle_plan(&items, &snapshot(""), 9);
        assert_eq!(plan.next, items);
    }
}
