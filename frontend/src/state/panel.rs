//! Which of the two navbar panels is open, and where a panel click sends
//! the visitor (spec §6.8).
//!
//! A port of the old Solid `frontend/src/stores/panel.ts`. One slot for the
//! panels, not two booleans, because 收藏 and 最近访问 are the same shape in
//! the same corner of the screen: opening one while the other is open is a
//! *switch*, never a stack. `Option<PanelKind>` makes the impossible state
//! unrepresentable, which is also what makes the navbar buttons behave —
//! each one is a toggle, so clicking 收藏 while 收藏 is open closes it.
//!
//! ### The handoff to the browser
//!
//! A panel row is a promise about two things the panel does not own: which
//! directory to show, and which file to preview in it. Both belong to
//! `BrowserView` — it owns the router, the listing store, and the
//! `?preview=` query. So a click writes a [`PanelTarget`] into the store via
//! [`PanelStore::request`], and the view consumes it (consume *first*, then
//! one atomic navigation). That indirection is also what keeps the panels
//! renderable from the app shell (they hang off the top bar, above the
//! route) while the navigation itself happens where the router is.
//!
//! 设置 is not a panel any more — it became a page at `/admin` (spec §6.2) —
//! so there is deliberately no third kind here.
//!
//! The decisions are plain functions ([`open_panel`], [`panel_target`], the
//! `*_state` transitions) so they are testable without a DOM; the Yew
//! [`PanelStore`] only wires them to a [`UseStateHandle`].

use std::rc::Rc;

use yew::prelude::*;

use crate::lib::path::parent_path;

/// The two panels the navbar offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelKind {
    Favorites,
    Recent,
}

/// The panels the navbar offers, in the order a reader meets them.
///
/// Load-bearing, not documentation: the shell renders the navbar by mapping
/// over this list, so the order here *is* the order on screen.
pub const PANELS: [PanelKind; 2] = [PanelKind::Favorites, PanelKind::Recent];

/// The Chinese label per panel, so the button and the panel header cannot drift.
pub fn panel_label(kind: PanelKind) -> &'static str {
    match kind {
        PanelKind::Favorites => "收藏",
        PanelKind::Recent => "最近访问",
    }
}

/// What a panel row asks the browser to do: show `dir`, and preview `preview`
/// inside it. `preview` is `None` for a folder — a folder is a plain
/// navigation, not a file to play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelTarget {
    pub dir: String,
    pub preview: Option<String>,
}

/// The whole panel state: the one open panel (if any) and the navigation a
/// panel asked for that the browser view has not picked up yet.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PanelState {
    pub open: Option<PanelKind>,
    pub pending: Option<PanelTarget>,
}

/// The panel to show after the visitor asked for `next` while `current` was
/// open. `None` means "nothing open", which is also the answer when the same
/// panel is asked for twice: the navbar entry is a toggle, and a button that
/// only ever opens things is a button the visitor has to hunt for the close
/// of.
pub fn open_panel(current: Option<PanelKind>, next: Option<PanelKind>) -> Option<PanelKind> {
    next.filter(|next| current != Some(*next))
}

/// Where a click on a saved row takes the visitor.
///
/// A folder is a directory, so it is opened as one. Anything else is a file
/// inside a directory: the view must land on the *parent* listing and open
/// the preview there, because the preview overlay reads the listing it is
/// sitting on for its caption, its image sequence and its heart state.
/// Display spelling is kept verbatim — the view encodes it into the URL.
pub fn panel_target(path: &str, kind: &str) -> PanelTarget {
    if path.is_empty() {
        // A row with no path — nothing to navigate to, so stay at the root
        // rather than inventing one.
        return PanelTarget {
            dir: "/".to_string(),
            preview: None,
        };
    }
    if kind == "folder" {
        return PanelTarget {
            dir: path.to_string(),
            preview: None,
        };
    }
    PanelTarget {
        dir: parent_path(path),
        preview: Some(path.to_string()),
    }
}

/// The state after the navbar toggles `kind`.
pub fn toggled_state(prev: &PanelState, kind: PanelKind) -> PanelState {
    PanelState {
        open: open_panel(prev.open, Some(kind)),
        pending: prev.pending.clone(),
    }
}

/// The state after closing whatever is open. Pending survives: closing a
/// panel (Esc, backdrop, toggle) must not eat a navigation already asked
/// for.
pub fn closed_state(prev: &PanelState) -> PanelState {
    PanelState {
        open: None,
        pending: prev.pending.clone(),
    }
}

/// The state after asking the browser to show `target`: pending is written
/// and the panel closes in the same action — a panel left open over the file
/// it just opened would cover the thing the click was for.
pub fn requested_state(_prev: &PanelState, target: PanelTarget) -> PanelState {
    PanelState {
        open: None,
        pending: Some(target),
    }
}

/// The state after the view took `pending`: the same navigation must not be
/// applied twice on a re-render.
pub fn consumed_state(prev: &PanelState) -> PanelState {
    PanelState {
        open: prev.open,
        pending: None,
    }
}

/// The store handed to the shell, the panels and `BrowserView` through Yew
/// context — one per app, created at the root.
///
/// `PartialEq` is snapshot **and** identity (the controller ruling that
/// overrides the brief's identity-only note): Yew's `ContextProvider` only
/// notifies `use_context` consumers when the new context compares unequal,
/// so equality must turn false the moment the state changes — while a
/// freshly created store, whose default snapshot equals the old one's, must
/// still be a different context (the shared identity cell differs). The
/// identity half is an `Rc::ptr_eq` on the cell created beside the handle.
#[derive(Clone)]
pub struct PanelStore {
    handle: UseStateHandle<PanelState>,
    id: Rc<()>,
}

impl PartialEq for PanelStore {
    fn eq(&self, other: &Self) -> bool {
        self.handle == other.handle && Rc::ptr_eq(&self.id, &other.id)
    }
}

impl PanelStore {
    /// Which panel is open; `None` for none.
    pub fn current(&self) -> Option<PanelKind> {
        self.handle.open
    }

    /// Whether `kind` is the open panel.
    pub fn is_open(&self, kind: PanelKind) -> bool {
        self.handle.open == Some(kind)
    }

    /// The navbar click: open `kind`, or close it if it was already open.
    pub fn toggle(&self, kind: PanelKind) {
        self.handle.set(toggled_state(&self.handle, kind));
    }

    /// Close whatever is open.
    pub fn close(&self) {
        self.handle.set(closed_state(&self.handle));
    }

    /// Asks the browser to show `target`, and closes the panel.
    pub fn request(&self, target: PanelTarget) {
        self.handle.set(requested_state(&self.handle, target));
    }

    /// The navigation a panel asked for, not yet picked up by the browser view.
    pub fn pending(&self) -> Option<PanelTarget> {
        self.handle.pending.clone()
    }

    /// Tells the store the view has taken `pending`. The view calls this
    /// *before* navigating, so one click means one navigation however
    /// renders batch.
    pub fn consume(&self) {
        self.handle.set(consumed_state(&self.handle));
    }
}

/// Creates the one panel store for this component tree. Call it in the app
/// root; the returned handle is stable across re-renders, so every clone
/// handed to context talks to the same state.
#[hook]
pub fn use_panel_store() -> PanelStore {
    let handle = use_state_eq(PanelState::default);
    let id_handle = use_state(|| Rc::new(()));
    let id = (*id_handle).clone();
    PanelStore { handle, id }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_panel_opens_switches_and_toggles_closed() {
        assert_eq!(
            open_panel(None, Some(PanelKind::Favorites)),
            Some(PanelKind::Favorites)
        );
        assert_eq!(
            open_panel(None, Some(PanelKind::Recent)),
            Some(PanelKind::Recent)
        );
        assert_eq!(
            open_panel(Some(PanelKind::Favorites), Some(PanelKind::Recent)),
            Some(PanelKind::Recent),
            "opening the other switches, never stacks"
        );
        assert_eq!(
            open_panel(Some(PanelKind::Favorites), Some(PanelKind::Favorites)),
            None
        );
        assert_eq!(
            open_panel(Some(PanelKind::Recent), Some(PanelKind::Recent)),
            None
        );
        assert_eq!(open_panel(None, None), None);
        assert_eq!(open_panel(Some(PanelKind::Recent), None), None);
    }

    #[test]
    fn panels_list_and_labels_cover_every_kind_in_order() {
        assert_eq!(PANELS, [PanelKind::Favorites, PanelKind::Recent]);
        assert_eq!(panel_label(PanelKind::Favorites), "收藏");
        assert_eq!(panel_label(PanelKind::Recent), "最近访问");
        for kind in PANELS {
            assert_eq!(open_panel(None, Some(kind)), Some(kind));
            assert_eq!(open_panel(Some(kind), Some(kind)), None);
        }
    }

    #[test]
    fn state_toggle_switch_close_follow_the_single_slot_rule() {
        let mut state = PanelState::default();
        assert_eq!(state.open, None);
        state = toggled_state(&state, PanelKind::Favorites);
        assert_eq!(state.open, Some(PanelKind::Favorites));
        state = toggled_state(&state, PanelKind::Recent);
        assert_eq!(state.open, Some(PanelKind::Recent));
        state = toggled_state(&state, PanelKind::Recent);
        assert_eq!(state.open, None);
        state = toggled_state(&state, PanelKind::Recent);
        state = closed_state(&state);
        assert_eq!(state.open, None);
        assert_eq!(
            closed_state(&state).open,
            None,
            "closing a closed panel is a no-op"
        );
    }

    #[test]
    fn request_closes_and_pending_is_consumed_exactly_once() {
        let mut state = toggled_state(&PanelState::default(), PanelKind::Favorites);
        state = requested_state(
            &state,
            PanelTarget {
                dir: "/相册".to_string(),
                preview: Some("/相册/clip.mp4".to_string()),
            },
        );
        assert_eq!(
            state.open, None,
            "request closes the panel in the same action"
        );
        assert_eq!(
            state.pending.as_ref().map(|t| t.dir.as_str()),
            Some("/相册")
        );
        state = consumed_state(&state);
        assert_eq!(state.pending, None);
        state = consumed_state(&state);
        assert_eq!(
            state.pending, None,
            "a second consume finds nothing to do twice"
        );
    }

    #[test]
    fn panel_target_sends_file_to_its_directory_with_preview() {
        assert_eq!(
            panel_target("/相册/clip.mp4", "video"),
            PanelTarget {
                dir: "/相册".to_string(),
                preview: Some("/相册/clip.mp4".to_string()),
            }
        );
        assert_eq!(
            panel_target("/song.mp3", "audio"),
            PanelTarget {
                dir: "/".to_string(),
                preview: Some("/song.mp3".to_string()),
            }
        );
    }

    #[test]
    fn panel_target_opens_folder_as_directory_without_preview() {
        assert_eq!(
            panel_target("/相册", "folder"),
            PanelTarget {
                dir: "/相册".to_string(),
                preview: None,
            }
        );
        assert_eq!(
            panel_target("/v1.2", "folder").preview,
            None,
            "kind decides, never the name suffix"
        );
        assert_eq!(panel_target("/相册/My Clip.mp4", "video").dir, "/相册");
    }

    #[test]
    fn panel_target_without_path_stays_at_root() {
        assert_eq!(
            panel_target("", "file"),
            PanelTarget {
                dir: "/".to_string(),
                preview: None,
            }
        );
    }
}
