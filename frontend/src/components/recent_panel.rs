//! 最近访问面板 (spec §6.8) — the navbar's 最近访问 entry opened as a
//! floating list.
//!
//! A port of the old Solid `RecentPanel.tsx`: the same shell as
//! `FavoritesPanel`, with two differences that are not cosmetic — there is
//! no per-row remove (the server trims to the 200 newest and offers no
//! delete), and the list is *written* by the preview overlay rather than by
//! this component, so opening a preview is what changes it.
//!
//! The app shell decides whether the panel is on screen; the panel never
//! writes the panel state. The list is refetched on every open, unlike a
//! cached read: the point of the panel is "what did I just look at", and an
//! answer from five minutes ago is not that question.

use yew::prelude::*;

use crate::state::panel::PanelKind;
use crate::state::recent::use_recent_store;
use crate::types::Recent;

use super::state_panel::{StatePanel, StateRow};

#[derive(Properties, PartialEq)]
pub struct RecentPanelProps {
    /// Whether this panel is the open one; the list is fetched only while it is.
    pub open: bool,
    pub on_close: Callback<()>,
    /// Opens a saved item in the browser — the shell turns the row into a
    /// `PanelStore` request and `BrowserView` navigates.
    pub on_open: Callback<StateRow>,
}

/// The rows the panel draws: a recent visit plus the timestamp the list shows.
fn to_row(recent: &Recent) -> StateRow {
    StateRow {
        item_id: recent.item_id.clone(),
        name: recent.name.clone(),
        path: recent.path.clone(),
        kind: recent.kind.clone(),
        at: recent.opened_at,
    }
}

#[function_component(RecentPanel)]
pub fn recent_panel(props: &RecentPanelProps) -> Html {
    // Local to this panel: the store lives and dies with the component.
    let store = use_recent_store();

    {
        let store = store.clone();
        let open = props.open;
        use_effect_with(open, move |open| {
            if *open {
                let store = store.clone();
                yew::platform::spawn_local(async move {
                    store.refresh().await;
                });
            }
            || {}
        });
    }

    if !props.open {
        return Html::default();
    }

    let state = store.state();
    let rows: Vec<StateRow> = state.items.iter().map(to_row).collect();
    html! {
        <StatePanel
            kind={PanelKind::Recent}
            {rows}
            loading={state.loading}
            loaded={state.loaded}
            error={state.error}
            empty_text={"还没有打开过任何文件。".to_string()}
            on_close={props.on_close.clone()}
            on_open={props.on_open.clone()}
        />
    }
}
