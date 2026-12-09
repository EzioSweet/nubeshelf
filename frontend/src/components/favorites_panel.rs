//! 收藏面板 (spec §6.8) — the navbar's 收藏 entry opened as a floating list.
//!
//! A port of the old Solid `FavoritesPanel.tsx`. Three points of difference
//! over `StatePanel`: which store to read, what to say when nothing is
//! saved, and the per-row remove button. Everything about how it looks and
//! behaves is the shared shell's, and the app shell decides *whether* it is
//! on screen (from the shared `PanelStore`): the panel itself never writes
//! the panel state, so the two panels cannot disagree about who is open.
//!
//! The list is fetched when the panel opens rather than on every page load.
//! The one other reader — the heart in a preview — asks through
//! `ensure_loaded`, which fetches at most once and shares a single request
//! with this one. A heart ticked while the panel is open updates it through
//! the store, so the two never need to be refreshed in the same order.

use yew::prelude::*;

use crate::state::favorites::FavoritesStore;
use crate::state::panel::PanelKind;
use crate::types::{Favorite, ItemSnapshot};

use super::state_panel::{StatePanel, StateRow};

#[derive(Properties, PartialEq)]
pub struct FavoritesPanelProps {
    /// Whether this panel is the open one; the list is fetched only while it is.
    pub open: bool,
    pub on_close: Callback<()>,
    /// Opens a saved item in the browser — the shell turns the row into a
    /// `PanelStore` request and `BrowserView` navigates.
    pub on_open: Callback<StateRow>,
}

/// The rows the panel draws: a favourite plus the timestamp the list shows.
fn to_row(favorite: &Favorite) -> StateRow {
    StateRow {
        item_id: favorite.item_id.clone(),
        name: favorite.name.clone(),
        path: favorite.path.clone(),
        kind: favorite.kind.clone(),
        at: favorite.added_at,
    }
}

#[function_component(FavoritesPanel)]
pub fn favorites_panel(props: &FavoritesPanelProps) -> Html {
    let favorites = use_context::<FavoritesStore>()
        .expect("收藏状态未提供：FavoritesPanel 必须渲染在 App 的 FavoritesStore Context 内。");

    {
        let favorites = favorites.clone();
        let open = props.open;
        use_effect_with(open, move |open| {
            if *open {
                let favorites = favorites.clone();
                yew::platform::spawn_local(async move {
                    favorites.refresh().await;
                });
            }
            || {}
        });
    }

    if !props.open {
        return Html::default();
    }

    let state = favorites.state();
    let on_remove = {
        let favorites = favorites.clone();
        Callback::from(move |row: StateRow| {
            // The snapshot is rebuilt from the row itself, so removing a
            // favourite does not need the file to still exist or the listing
            // to be loaded — the server only ever needs the id.
            let favorites = favorites.clone();
            yew::platform::spawn_local(async move {
                favorites
                    .toggle(ItemSnapshot {
                        item_id: row.item_id,
                        name: row.name,
                        path: row.path,
                        kind: row.kind,
                    })
                    .await;
            });
        })
    };

    let rows: Vec<StateRow> = state.items.iter().map(to_row).collect();
    html! {
        <StatePanel
            kind={PanelKind::Favorites}
            {rows}
            loading={state.loading}
            loaded={state.loaded}
            error={state.error}
            empty_text={"还没有收藏任何文件。打开一个文件，点心形即可收藏。".to_string()}
            on_close={props.on_close.clone()}
            on_open={props.on_open.clone()}
            on_remove={Some(on_remove)}
        />
    }
}
