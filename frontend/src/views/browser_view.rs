//! 文件浏览器 — the catch-all `/*path`, where the URL path *is* the drive path.
//!
//! A port of the old Solid `BrowserView.tsx`. The whole view is driven by one
//! reactive read: the router's splat. An effect on it calls `store.load`, so
//! a folder click, a browser back, a refresh and a pasted deep link all take
//! the same route into the same store — which is also the only place that
//! decides what a `locked` answer means. (yew-router already percent-decodes
//! splat params on recognize and re-encodes on `to_path`, so the splat here
//! is a decoded drive path missing its leading slash: joining +
//! normalising it is the whole decode. Decoding again would corrupt a name
//! literally containing `%20`.)
//!
//! A folder is a URL; a file is a query on the URL that is already there.
//! Folder navigation **pushes** the child path; a file writes
//! `?preview=<path>` as a **push**, so the back button closes the preview.
//! Closing the preview and stepping between files (image navigation, owned
//! by the viewer task) **replace** the query, so neither buries the folder
//! under history entries. All of it goes through the router's navigator —
//! never `history.pushState` directly — so location subscribers see the
//! change in the same tick.
//!
//! The preview on screen is decided by [`preview_to_show`]: locked, login,
//! reauthorize and unconfigured listing states suppress it (the query is
//! left alone, so it comes back on its own once the state clears); a generic
//! failure still allows it; and while the state's directory is not the
//! route's it is suppressed too, so the overlay never resolves against a
//! previous directory's items. The overlay is
//! [`ViewerOverlay`](crate::components::viewer::viewer_overlay::ViewerOverlay),
//! mounted last so it sits over the listing — and over nothing else, because
//! the suppression above already refuses to name it while the lock modal or
//! a gate state owns the page. Its admin flag comes from the site store in
//! context (the old view's prop, read the Yew way). Stepping between images
//! replaces the query through the same callback the placeholder used.
//!

use std::rc::Rc;

use stylist::Style;
use stylist::css;
use wasm_bindgen::JsCast;
use yew::prelude::*;
use yew_router::prelude::*;

use crate::api::AUTH_START_PATH;
use crate::api::download_url;
use crate::components::flat_icon::{FlatIcon, icon_for_item};
use crate::components::viewer::preview::viewer_for;
use crate::lib::path::{child_path, normalize_drive_path, parent_path};
use crate::lib::search::filter_items;
use crate::lib::sort::{SortBy, SortDir, default_dir, sort_after_header_click};
use crate::lib::theme::{StorageError, StorageLike};
use crate::lib::view_mode::{ViewMode, read_view_mode, write_view_mode};
use crate::route::{
    Route, preview_path_from_query, preview_query_string, route_for_drive_path,
    search_query_from_query,
};
use crate::state::browser::{FailureKind, preview_to_show, use_browser_store};
use crate::state::site::SiteStore;
use crate::types::{Item, ItemKind};

/// The sort dropdown shown in grid mode (list mode sorts from its headers;
/// both write the same sort state). `modified` is labelled 修改时间 because
/// that is what a visitor reads from it.
const SORT_OPTIONS: [(SortBy, &str, &str); 3] = [
    (SortBy::Name, "name", "名称"),
    (SortBy::Size, "size", "大小"),
    (SortBy::Modified, "modified", "修改时间"),
];

#[derive(Properties, PartialEq)]
pub struct BrowserViewProps {
    /// The router splat for this page: the decoded drive path without its
    /// leading slash (`""` at the root; [`Route::Root`] passes the same).
    pub path: String,
}

/// Saves `path` through the download endpoint: a transient anchor
/// click, so the attachment disposition (the original file name) does
/// what it does for the preview's download link. Used for files with
/// no viewer — archives and unknown suffixes download instead of
/// previewing.
fn download_file(path: &str) {
    let Some(document) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    let Ok(element) = document.create_element("a") else {
        return;
    };
    let Ok(anchor) = element.dyn_into::<web_sys::HtmlAnchorElement>() else {
        return;
    };
    anchor.set_href(&download_url(path));
    if let Some(body) = document.body() {
        let _ = body.append_child(&anchor);
        anchor.click();
        anchor.remove();
    }
}

/// The route a decoded drive path names (shared with the shell's
/// search navigation; see `route::route_for_drive_path`).
fn route_for(drive_path: &str) -> Route {
    route_for_drive_path(drive_path)
}

fn sort_value(by: SortBy) -> &'static str {
    match by {
        SortBy::Name => "name",
        SortBy::Size => "size",
        SortBy::Modified => "modified",
    }
}

fn sort_by_value(value: &str) -> SortBy {
    match value {
        "size" => SortBy::Size,
        "modified" => SortBy::Modified,
        _ => SortBy::Name,
    }
}

/// `localStorage` behind the view-mode preference, swallowing every failure
/// the way the pure layer expects (a throwing storage reads as the default
/// and forgets writes).
struct LocalStorage;

impl StorageLike for LocalStorage {
    fn get_item(&self, key: &str) -> Result<Option<String>, StorageError> {
        let storage = web_sys::window()
            .and_then(|window| window.local_storage().ok().flatten())
            .ok_or(StorageError)?;
        storage.get_item(key).map_err(|_| StorageError)
    }

    fn set_item(&self, key: &str, value: &str) -> Result<(), StorageError> {
        let storage = web_sys::window()
            .and_then(|window| window.local_storage().ok().flatten())
            .ok_or(StorageError)?;
        storage.set_item(key, value).map_err(|_| StorageError)
    }

    fn remove_item(&self, key: &str) -> Result<(), StorageError> {
        let storage = web_sys::window()
            .and_then(|window| window.local_storage().ok().flatten())
            .ok_or(StorageError)?;
        storage.remove_item(key).map_err(|_| StorageError)
    }
}

fn initial_view_mode() -> ViewMode {
    // On the host this never runs (no component renders there); the adapter
    // maps a missing `localStorage` onto the default either way.
    read_view_mode(Some(&LocalStorage))
}

/// What the unlock error becomes when the lock state changes: leaving the
/// locked subtree by any exit (返回上级, a breadcrumb, back) clears it, so a
/// stale failure never resurrects on the next lock modal; staying locked
/// keeps it for the visitor to read.
/// The directory's README document, if the listing carries one under any
/// casing (`README.md`, `ReadMe.MD`, …) — first match in listing order.
/// A folder with that spelling is a directory, not a document, and never
/// qualifies; the file itself stays in the listing either way.
fn readme_entry(items: &[Item]) -> Option<&Item> {
    items
        .iter()
        .find(|item| item.kind != ItemKind::Folder && item.name.to_lowercase() == "readme.md")
}

fn unlock_error_after_lock_change(locked_at: Option<&str>, error: &str) -> String {
    if locked_at.is_none() {
        String::new()
    } else {
        error.to_string()
    }
}

#[derive(Properties, PartialEq)]
pub struct ViewModeToggleProps {
    pub mode: ViewMode,
    pub on_change: Callback<ViewMode>,
}

fn mode_toggle_style() -> Style {
    Style::new(css!(
        r##"
        display: inline-flex;
        gap: var(--space-1);
        padding: var(--space-1);
        border-radius: var(--radius);
        background: var(--bg);
        box-shadow: var(--neu-recessed-sm);

        & .mode,
        & .mode-active {
            padding: var(--space-1) var(--space-3);
            border: 0;
            border-radius: var(--radius-sm);
            background: transparent;
            color: var(--muted);
            font-family: inherit;
            font-size: 0.85rem;
            cursor: pointer;
            transition: box-shadow 200ms ease-out, color 200ms ease-out;
        }

        & .mode-active {
            background: var(--bg);
            box-shadow: var(--neu-raised-sm);
            color: var(--accent);
            font-weight: 500;
        }

        & .mode:hover {
            color: var(--text);
        }

        & .mode:active,
        & .mode-active:active {
            box-shadow: var(--neu-recessed-sm);
        }

        & .mode:focus-visible,
        & .mode-active:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 1px;
        }
        "##
    ))
    .expect("built-in component stylesheet must parse")
}

/// The 网格/列表 pair. Kept as its own component so the pressed-state wiring
/// is testable without a router or a listing behind it.
#[function_component(ViewModeToggle)]
pub fn view_mode_toggle(props: &ViewModeToggleProps) -> Html {
    let style = mode_toggle_style();
    let choose = |next: ViewMode| {
        let on_change = props.on_change.clone();
        Callback::from(move |_| on_change.emit(next))
    };
    html! {
        <div class={style.get_class_name().to_string()}>
            <button
                type="button"
                class={if props.mode == ViewMode::Grid { "mode-active" } else { "mode" }}
                aria-pressed={if props.mode == ViewMode::Grid { "true" } else { "false" }}
                onclick={choose(ViewMode::Grid)}
            >
                { "网格" }
            </button>
            <button
                type="button"
                class={if props.mode == ViewMode::List { "mode-active" } else { "mode" }}
                aria-pressed={if props.mode == ViewMode::List { "true" } else { "false" }}
                onclick={choose(ViewMode::List)}
            >
                { "列表" }
            </button>
        </div>
    }
}

fn browser_view_style() -> Style {
    Style::new(css!(
        r##"
        /* Named container for this view's own chrome: the toolbar and the
           README card reflow by the width this column actually gets
           (capped at 67.5rem, shrunk by split screens / zoom), not by the
           viewport. Nested components carry their own named containers
           (`listing`, `search-results`), so their queries never resolve
           against this one by accident. */
        container-type: inline-size;
        container-name: browser;
        display: flex;
        flex: 1;
        flex-direction: column;
        gap: var(--space-3);
        width: 100%;
        max-width: 67.5rem;
        margin: 0 auto;
        box-sizing: border-box;
        padding: var(--space-4);

        & .crumbs {
            min-width: 0;
        }

        /* --- toolbar --- */
        & .toolbar {
            display: flex;
            flex-wrap: wrap;
            gap: var(--space-3);
            align-items: center;
            justify-content: space-between;
            padding-bottom: var(--space-3);
        }

        & .search {
            display: inline-flex;
            flex: 1;
            align-items: center;
            gap: var(--space-2);
            min-width: 12rem;
            max-width: 24rem;
        }

        & .search-label {
            color: var(--muted);
            font-size: 0.85rem;
        }

        & .search-input {
            flex: 1;
            min-width: 0;
            padding: var(--space-2) var(--space-3);
            border: 0;
            border-radius: var(--radius-pill);
            background: var(--bg);
            box-shadow: var(--neu-recessed);
            color: var(--text);
            font-family: inherit;
            font-size: 0.85rem;
            transition: box-shadow 200ms ease-out;
        }

        & .search-input:focus,
        & .search-input:focus-visible {
            box-shadow: var(--neu-recessed-focus);
        }

        & .search-input::placeholder {
            color: var(--text-faint);
        }

        & .count {
            color: var(--muted);
            font-size: 0.75rem;
            font-variant-numeric: tabular-nums;
        }

        & .sort {
            display: inline-flex;
            align-items: center;
            gap: var(--space-2);
        }

        & .sort-label {
            color: var(--muted);
            font-size: 0.85rem;
        }

        & .sort-select,
        & .dir {
            padding: var(--space-1) var(--space-2);
            border: 0;
            border-radius: var(--radius-pill);
            background: var(--bg);
            box-shadow: var(--neu-raised-sm);
            color: var(--text);
            font-family: inherit;
            font-size: 0.85rem;
            cursor: pointer;
            transition: box-shadow 200ms ease-out, color 200ms ease-out;
        }

        & .sort-select:hover,
        & .dir:hover {
            box-shadow: var(--neu-raised-xs);
        }

        & .dir:active {
            box-shadow: var(--neu-recessed-sm);
        }

        & .sort-select:focus-visible,
        & .dir:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 2px;
        }

        /* The 2000-item cap notice. `FileList` renders the same line for
           the listing it owns; this copy exists for the states that
           replace the listing (search-empty), so the cap is never hidden
           exactly when a no-match would misread as "the file is absent". */
        & .banner {
            margin: 0 0 var(--space-3);
            padding: var(--space-2) var(--space-3);
            border-radius: var(--radius-sm);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            color: var(--warning);
            font-size: 0.85rem;
        }

        /* --- states that replace the listing --- */
        & .state {
            display: flex;
            flex-direction: column;
            gap: var(--space-2);
            align-items: flex-start;
            padding: var(--space-5);
            border-radius: var(--radius-lg);
            background: var(--bg);
            box-shadow: var(--neu-raised);
        }

        & .state-title {
            margin: 0;
            color: var(--text);
            font-size: 1rem;
            font-weight: 500;
            text-wrap: balance;
        }

        & .state-text {
            margin: 0;
            padding: var(--space-5);
            color: var(--muted);
            text-align: center;
        }

        /* The same muted line, but inside a left-aligned `.state` box rather than centred on the page. */
        & .state-body {
            margin: 0;
            color: var(--muted);
            font-size: 0.9rem;
        }

        & .actions {
            display: flex;
            gap: var(--space-2);
        }

        & .action {
            padding: var(--space-1) var(--space-3);
            border: 0;
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-raised-sm);
            color: var(--text);
            font-family: inherit;
            font-size: 0.85rem;
            text-decoration: none;
            cursor: pointer;
            transition: box-shadow 200ms ease-out, color 200ms ease-out;
        }

        & .action:hover {
            box-shadow: var(--neu-raised-xs);
            color: var(--accent);
        }

        & .action:active {
            box-shadow: var(--neu-recessed-sm);
        }

        & .action:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 2px;
        }

        /* --- directory README card, below the listing --- */
        & .readme {
            margin-top: var(--space-2);
            padding: var(--space-4);
            border-radius: var(--radius-lg);
            background: var(--bg);
            box-shadow: var(--neu-raised);
        }

        & .readme-head {
            display: flex;
            align-items: center;
            gap: var(--space-3);
            margin-bottom: var(--space-3);
        }

        & .readme-icon {
            display: inline-flex;
            flex: none;
            align-items: center;
            justify-content: center;
            width: 2.25rem;
            height: 2.25rem;
            border-radius: var(--radius-sm);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            font-size: 1.1rem;
            line-height: 1;
        }

        & .readme-title {
            margin: 0;
            min-width: 0;
            overflow: hidden;
            color: var(--text);
            font-size: 1rem;
            font-weight: 500;
            white-space: nowrap;
            text-overflow: ellipsis;
            text-wrap: balance;
        }

        & .readme-tag {
            flex: none;
            margin-left: auto;
            padding: 2px var(--space-2);
            border-radius: var(--radius-pill);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            color: var(--muted);
            font-size: 0.75rem;
        }

        /* The preview's own scroll box, capped so a long README stays a
           card instead of taking the page: short documents shrink to
           content, long ones scroll inside. */
        & .readme-preview .box {
            max-height: min(28rem, 60vh);
        }

        /* The previous listing, kept on screen (and dimmed) while the next one is in flight. */
        & .stale {
            opacity: 0.5;
        }

        /* Narrow column: the in-directory search takes the toolbar's
           first row outright (the pill pattern the top bar uses), and
           the README card drops its redundant tag chip — the card's
           title already says what it is. */
        @container browser (max-width: 640px) {
            & .search {
                flex: 1 1 100%;
                max-width: none;
            }
        }

        @container browser (max-width: 480px) {
            & .readme-tag {
                display: none;
            }
        }

        "##
    ))
    .expect("built-in component stylesheet must parse")
}

#[function_component(BrowserView)]
pub fn browser_view(props: &BrowserViewProps) -> Html {
    // The splat arrives decoded (see module docs); joining it with its
    // leading slash is the drive path the store must list.
    let drive_path = normalize_drive_path(&props.path);

    let store = use_browser_store();
    let site = use_context::<SiteStore>()
        .expect("站点状态未提供：BrowserView 必须渲染在 App 的 SiteStore Context 内。");
    let admin_authenticated = site.state().admin_authenticated;
    let navigator = use_navigator();
    let location = use_location();

    let mode = use_state_eq(initial_view_mode);
    let sort_sel = use_state_eq(|| (SortBy::Name, SortDir::Asc));
    let unlock_busy = use_state_eq(|| false);
    let unlock_error = use_state_eq(String::new);
    // The toolbar search box: local state over this directory's already
    // loaded items (see `lib::search`), cleared whenever the directory
    // itself changes — it filters here, it does not follow the visitor.
    let query = use_state_eq(String::new);

    {
        let query = query.clone();
        use_effect_with(drive_path.clone(), move |_| {
            query.set(String::new());
            || {}
        });
    }

    // The route splat is the one loading source: folder clicks, back/forward,
    // refresh and deep links all re-run this effect with the same value.
    {
        let store = store.clone();
        let target = drive_path.clone();
        use_effect_with(target, move |path| {
            let store = store.clone();
            let path = (*path).clone();
            yew::platform::spawn_local(async move {
                store.load(path).await;
            });
            || {}
        });
    }

    let state = store.state();
    let (sort_by, sort_dir) = *sort_sel;

    // The listing as filtered by the toolbar search (see `lib::search`):
    // a blank query is the listing itself, in the store's sort order.
    let visible_items = filter_items(&state.items, &query);
    let searching = !query.trim().is_empty();

    // The topbar's whole-drive search term (`?q=…`): when present, the
    // results replace the listing below (the local directory filter
    // stays available the moment the term is cleared).
    let global_q = location
        .as_ref()
        .and_then(|location| search_query_from_query(location.query_str()))
        .filter(|term| !term.trim().is_empty());

    // Clear a stale unlock failure the moment the lock itself leaves, by
    // whichever exit — the submit path clears at attempt time, but a
    // 返回上级 / breadcrumb / back exit never submits.
    {
        let unlock_error = unlock_error.clone();
        use_effect_with(state.locked_at.clone(), move |locked_at| {
            let current = (*unlock_error).clone();
            unlock_error.set(unlock_error_after_lock_change(
                locked_at.as_deref(),
                &current,
            ));
            || {}
        });
    }

    // The preview the address bar asks for, or `None`. Read through the
    // router's query, so a refresh, a bookmark, a pasted link and a
    // back/forward step all restore the same file with no code of their own.
    let preview = location
        .as_ref()
        .and_then(|location| preview_path_from_query(location.query_str()));
    let preview_shown = preview_to_show(&state, preview, &drive_path);

    // Folder: push the child path. File: push `?preview=` on this directory.
    let open = {
        let navigator = navigator.clone();
        let dir = state.path.clone();
        Callback::from(move |item: Item| {
            let Some(navigator) = &navigator else {
                return;
            };
            let child = child_path(&dir, &item.name);
            if item.kind == ItemKind::Folder {
                navigator.push(&route_for(&child));
            } else if viewer_for(&item).is_none() {
                // No viewer for this suffix (archives, unknown types):
                // clicking the entry downloads instead of previewing.
                download_file(&child);
            } else {
                let _ = navigator.push_with_query(
                    &route_for(&dir),
                    yew_router::query::Raw(preview_query_string(&child)),
                );
            }
        })
    };

    let close_preview = {
        let navigator = navigator.clone();
        let route = route_for(&drive_path);
        Callback::from(move |_| {
            if let Some(navigator) = &navigator {
                let _ = navigator.replace_with_query(&route, yew_router::query::Raw(String::new()));
            }
        })
    };

    // Stepping between previewed files replaces the query (see module docs):
    // the overlay's arrows and ← / → keys come back through this callback,
    // so forty steps bury no history entries.
    let show_preview = {
        let navigator = navigator.clone();
        let route = route_for(&drive_path);
        Callback::from(move |next: String| {
            if let Some(navigator) = &navigator {
                let _ = navigator.replace_with_query(
                    &route,
                    yew_router::query::Raw(preview_query_string(&next)),
                );
            }
        })
    };

    let choose_mode = {
        let mode = mode.clone();
        Callback::from(move |next: ViewMode| {
            mode.set(next);
            write_view_mode(next, Some(&LocalStorage));
        })
    };

    let apply_sort: Rc<dyn Fn(SortBy, SortDir)> = {
        let store = store.clone();
        let sort_sel = sort_sel.clone();
        Rc::new(move |by: SortBy, dir: SortDir| {
            sort_sel.set((by, dir));
            store.set_sort(by, dir);
        })
    };
    // A sortable list header was clicked: the pure click rule decides the
    // new key/direction (toggle the active column, else its default), and
    // `apply_sort` re-orders the loaded listing in place.
    let on_sort_header = {
        let apply_sort = apply_sort.clone();
        let sort_sel = sort_sel.clone();
        Callback::from(move |clicked: SortBy| {
            let (by, dir) = sort_after_header_click(*sort_sel, clicked);
            apply_sort(by, dir);
        })
    };
    // Grid mode's toolbar sort (list mode uses the headers through
    // `on_sort_header`): picking a key applies that key's default
    // direction, the arrow button reverses it. Same `apply_sort` sink, so
    // both entry points share one sort state.
    let on_sort_change = {
        let apply_sort = apply_sort.clone();
        Callback::from(move |event: yew::Event| {
            if let Some(select) = event
                .target()
                .and_then(|target| target.dyn_into::<web_sys::HtmlSelectElement>().ok())
            {
                let by = sort_by_value(&select.value());
                apply_sort(by, default_dir(by));
            }
        })
    };
    let on_toggle_dir = {
        let apply_sort = apply_sort.clone();
        Callback::from(move |_| {
            let next = match sort_dir {
                SortDir::Asc => SortDir::Desc,
                SortDir::Desc => SortDir::Asc,
            };
            apply_sort(sort_by, next);
        })
    };

    let on_search_input = {
        let query = query.clone();
        Callback::from(move |event: InputEvent| {
            if let Some(input) = event
                .target()
                .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok())
            {
                query.set(input.value());
            }
        })
    };
    let on_clear_search = {
        let query = query.clone();
        Callback::from(move |_| query.set(String::new()))
    };

    // Whole-drive result navigation: a folder hit goes to that folder; a
    // file hit goes to its parent directory with the preview query
    // attached in the same navigation (the `?q=` is dropped, and back
    // returns to the results). Clearing drops `?q=` in place.
    let on_open_search_folder = {
        let navigator = navigator.clone();
        Callback::from(move |path: String| {
            if let Some(navigator) = &navigator {
                navigator.push(&route_for(&path));
            }
        })
    };
    let on_open_search_file = {
        let navigator = navigator.clone();
        Callback::from(move |(dir, path): (String, String)| {
            if let Some(navigator) = &navigator {
                let _ = navigator.push_with_query(
                    &route_for(&dir),
                    yew_router::query::Raw(preview_query_string(&path)),
                );
            }
        })
    };
    let on_clear_global_search = {
        let navigator = navigator.clone();
        let here = drive_path.clone();
        Callback::from(move |_| {
            if let Some(navigator) = &navigator {
                navigator.push(&route_for(&here));
            }
        })
    };

    let on_reload = {
        let store = store.clone();
        Callback::from(move |_| {
            let store = store.clone();
            yew::platform::spawn_local(async move {
                store.reload().await;
            });
        })
    };

    // Leaving a locked subtree: up out of the directory that carries the
    // password. `None` when the lock sits on the drive root itself — there
    // is no ancestor to fall back to, so the modal gets no exit button
    // rather than one that goes nowhere.
    let lock_close: Option<Callback<()>> = state.locked_at.as_ref().and_then(|locked_at| {
        let up = parent_path(locked_at);
        if up == *locked_at {
            return None;
        }
        let navigator = navigator.clone();
        Some(Callback::from(move |_| {
            if let Some(navigator) = &navigator {
                navigator.push(&route_for(&up));
            }
        }))
    });

    let on_unlock = {
        let store = store.clone();
        let busy = unlock_busy.clone();
        let error = unlock_error.clone();
        Callback::from(move |(locked_at, password): (String, String)| {
            let store = store.clone();
            let busy = busy.clone();
            let error = error.clone();
            yew::platform::spawn_local(async move {
                busy.set(true);
                error.set(String::new());
                // Rejects with the backend's ApiError; the modal shows its
                // message and stays open. `locked_at` is the display
                // spelling; the server normalises it.
                match store.unlock(locked_at, password).await {
                    Ok(_) => {}
                    Err(api_error) => {
                        error.set(if api_error.message.is_empty() {
                            "解锁失败，请重试".to_string()
                        } else {
                            api_error.message
                        });
                    }
                }
                busy.set(false);
            });
        })
    };

    // What the main area shows, in priority order. A failure outranks a lock
    // (a 401 explains a locked-looking page better than a password box that
    // would also be refused), and a lock outranks the listing (there is none).
    let body = match state.failure {
        Some(FailureKind::Login) => {
            // A 401 here is `publicAccess: false` and no admin session, a
            // normal configuration the owner chose — hence /admin rather
            // than a password field to retype.
            let title = if state.error.is_empty() {
                "站点已关闭公开访问".to_string()
            } else {
                state.error.clone()
            };
            html! {
                <div class="state">
                    <p class="state-title">{ title }</p>
                    <p class="state-body">{ "站点已关闭公开访问，请让管理员登录。" }</p>
                    <Link<Route> to={Route::Admin} classes="action">{ "管理员登录" }</Link<Route>>
                </div>
            }
        }
        Some(FailureKind::Reauthorize) => {
            let title = if state.error.is_empty() {
                "OneDrive 授权已失效".to_string()
            } else {
                state.error.clone()
            };
            html! {
                <div class="state">
                    <p class="state-title">{ title }</p>
                    <p class="state-body">{ "微软那边的授权不再可用，只有你本人能重新授权；这不是站点故障。" }</p>
                    <a class="action" href={AUTH_START_PATH}>{ "重新授权" }</a>
                </div>
            }
        }
        Some(FailureKind::Unconfigured) => {
            // No 重试: nothing a visitor can do grants an OAuth token, and a
            // retry button that always fails is worse than naming the one
            // person who can fix it. A Graph failure reaches the generic arm
            // instead — it shares no code with this one.
            let title = if state.error.is_empty() {
                "OneDrive 尚未授权".to_string()
            } else {
                state.error.clone()
            };
            html! {
                <div class="state">
                    <p class="state-title">{ title }</p>
                    <p class="state-body">
                        { "管理员还没有连接 OneDrive，所以暂时没有文件可以浏览。连接需要管理员本人用微软账号授权。" }
                    </p>
                    <Link<Route> to={Route::Admin} classes="action">{ "管理员登录" }</Link<Route>>
                </div>
            }
        }
        Some(FailureKind::Generic) => {
            let title = if state.error.is_empty() {
                "读取失败".to_string()
            } else {
                state.error.clone()
            };
            html! {
                <div class="state">
                    <p class="state-title">{ title }</p>
                    <p class="state-body">{ "这个目录没有读出来。可以重试，或回到上一层。" }</p>
                    <div class="actions">
                        <button class="action" type="button" onclick={on_reload.clone()}>
                            { "重试" }
                        </button>
                        <Link<Route> to={route_for(&parent_path(&state.path))} classes="action">
                            { "上一层" }
                        </Link<Route>>
                    </div>
                </div>
            }
        }
        None => {
            if state.locked_at.is_some() {
                // The modal covers this; the line behind it says why the page is otherwise blank.
                html! { <p class="state-text">{ "此目录已加锁，请在浮层中输入口令。" }</p> }
            } else if state.loading && state.items.is_empty() {
                html! { <p class="state-text" role="status">{ "加载中…" }</p> }
            } else if let Some(term) = &global_q {
                html! {
                    <crate::components::search_results::SearchResults
                        query={term.clone()}
                        on_open_folder={on_open_search_folder.clone()}
                        on_open_file={on_open_search_file.clone()}
                        on_clear={on_clear_global_search.clone()}
                    />
                }
            } else if searching && visible_items.is_empty() {
                // The directory has entries; the filter does not. Say so,
                // and offer the way back (clearing) right there. The cap
                // banner rides along: on a truncated listing the search
                // only ever saw the loaded prefix, and hiding that would
                // misread a no-match as "the file is not there".
                let banner = if state.truncated {
                    html! { <p class="banner" role="status">{ "仅显示前 2000\u{00a0}项" }</p> }
                } else {
                    Html::default()
                };
                html! {
                    <>
                        { banner }
                        <div class="state">
                            <p class="state-title">{ "没有匹配的文件或目录" }</p>
                            <p class="state-body">
                                { "当前目录下未找到包含该关键词的资源，请尝试更换关键词。" }
                            </p>
                            <div class="actions">
                                <button class="action" type="button" onclick={on_clear_search.clone()}>
                                    { "清除搜索条件" }
                                </button>
                            </div>
                        </div>
                    </>
                }
            } else {
                html! {
                    <crate::components::file_list::FileList
                        items={visible_items.clone()}
                        dir={state.path.clone()}
                        mode={*mode}
                        truncated={state.truncated}
                        on_open={open.clone()}
                        sort_by={sort_by}
                        sort_dir={sort_dir}
                        on_sort={on_sort_header.clone()}
                    />
                }
            }
        }
    };

    let lock_modal = match &state.locked_at {
        Some(locked_at) => {
            html! {
                <crate::components::lock_modal::LockModal
                    locked_at={locked_at.clone()}
                    target={state.path.clone()}
                    on_submit={on_unlock.clone()}
                    on_close={lock_close.clone()}
                    busy={*unlock_busy}
                    error={(*unlock_error).clone()}
                />
            }
        }
        None => Html::default(),
    };

    // The preview overlay, last so it sits over the listing — and over
    // nothing else, because `preview_to_show` refuses to name a file while
    // the lock modal or a gate state owns the page.
    let preview_overlay = match &preview_shown {
        Some(path) => {
            html! {
                <crate::components::viewer::viewer_overlay::ViewerOverlay
                    path={path.clone()}
                    dir={state.path.clone()}
                    items={state.items.clone()}
                    {admin_authenticated}
                    on_navigate={show_preview.clone()}
                    on_close={close_preview.clone()}
                />
            }
        }
        None => Html::default(),
    };

    // The directory's README, rendered below the listing when the loaded
    // entries carry one (any casing). Only on a settled, readable listing:
    // while loading, `state.items` may still be the previous directory's,
    // and a locked or failed page has no listing to sit under. The file
    // stays in the listing itself; this card is the reading copy.
    let readme_card = if state.loading
        || state.failure.is_some()
        || state.locked_at.is_some()
        || global_q.is_some()
    {
        Html::default()
    } else {
        match readme_entry(&state.items) {
            Some(readme) => {
                let path = child_path(&state.path, &readme.name);
                html! {
                    <section class="readme" aria-label="目录说明">
                        <div class="readme-head">
                            <span class="readme-icon" aria-hidden="true">
                                <FlatIcon kind={icon_for_item(readme)} />
                            </span>
                            <h2 class="readme-title">{ readme.name.clone() }</h2>
                            <span class="readme-tag">{ "目录说明" }</span>
                        </div>
                        <crate::components::viewer::text_preview::TextPreview
                            class="readme-preview"
                            {path}
                        />
                    </section>
                }
            }
            None => Html::default(),
        }
    };

    let stale = state.loading && !state.items.is_empty();
    let style = browser_view_style();
    let root_class = style.get_class_name().to_string();
    // `selected=` per option, driven by the same `sort_by` the select's
    // `value=` reflects: without it the browser falls back to the last
    // option (Task 12 fix round 1, defect 2).
    let sort_options: Vec<Html> = SORT_OPTIONS
        .iter()
        .map(|(by, value, label)| {
            let selected = *by == sort_by;
            html! { <option value={*value} selected={selected}>{ *label }</option> }
        })
        .collect();

    html! {
        <main id="main-content" class={root_class}>
            <div class="crumbs">
                <crate::components::breadcrumb::Breadcrumb path={state.path.clone()} />
            </div>

            <div class="toolbar">
                if global_q.is_none() {
                <div class="search">
                    <label class="search-label" for="fileSearch">{ "搜索" }</label>
                    <input
                        id="fileSearch"
                        class="search-input"
                        type="search"
                        name="q"
                        autocomplete="off"
                        spellcheck="false"
                        placeholder="搜索当前目录文件名…"
                        value={(*query).clone()}
                        oninput={on_search_input}
                    />
                </div>
                }
                if searching && global_q.is_none() {
                    <span class="count" role="status">
                        { format!("筛选出 {}\u{00a0}项", visible_items.len()) }
                    </span>
                }
                <ViewModeToggle mode={*mode} on_change={choose_mode} />

                if *mode == ViewMode::Grid {
                <div class="sort">
                    <label class="sort-label" for="sortBy">{ "排序" }</label>
                    <select
                        id="sortBy"
                        class="sort-select"
                        value={sort_value(sort_by)}
                        onchange={on_sort_change}
                    >
                        { sort_options }
                    </select>
                    <button
                        type="button"
                        class="dir"
                        title={if sort_dir == SortDir::Asc {
                            "当前升序，点击改为降序"
                        } else {
                            "当前降序，点击改为升序"
                        }}
                        aria-label={if sort_dir == SortDir::Asc {
                            "当前升序，点击改为降序"
                        } else {
                            "当前降序，点击改为升序"
                        }}
                        onclick={on_toggle_dir}
                    >
                        { if sort_dir == SortDir::Asc { "↑" } else { "↓" } }
                    </button>
                </div>
                }
            </div>

            <div class={if stale { "stale" } else { "" }} aria-busy={if stale { "true" } else { "false" }}>
                { body }
            </div>

            { readme_card }
            { lock_modal }
            { preview_overlay }
        </main>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_view_reflows_by_its_own_container_not_the_viewport() {
        let css = browser_view_style().get_style_str().to_string();
        assert!(
            css.contains("container-name: browser") && css.contains("@container browser"),
            "browser container query missing:\n{css}"
        );
    }

    #[test]
    fn readme_entry_matches_case_insensitively_but_only_files() {
        let file = |name: &str| Item {
            id: name.to_string(),
            name: name.to_string(),
            kind: ItemKind::File,
            size: Some(1),
            modified: None,
            progress: None,
        };
        let folder = |name: &str| Item {
            kind: ItemKind::Folder,
            ..file(name)
        };
        assert_eq!(
            readme_entry(&[file("notes.txt"), file("ReadMe.MD")]).map(|i| i.name.as_str()),
            Some("ReadMe.MD")
        );
        assert_eq!(
            readme_entry(&[file("readme.md")]).map(|i| i.name.as_str()),
            Some("readme.md")
        );
        assert_eq!(
            readme_entry(&[file("README.MD")]).map(|i| i.name.as_str()),
            Some("README.MD")
        );
        // A folder spelled like the file is a directory, not a document.
        assert!(readme_entry(&[folder("readme.md")]).is_none());
        assert!(readme_entry(&[file("readme.md.bak"), file("readme.txt")]).is_none());
        assert!(readme_entry(&[]).is_none());
    }

    #[test]
    fn unlock_error_cleared_when_lock_leaves() {
        // Leaving a locked subtree by any exit (返回上级 / breadcrumb / back)
        // lands on an unlocked listing, and a stale "密码错误" from the last
        // attempt must not resurrect on the next lock modal.
        assert_eq!(unlock_error_after_lock_change(None, "密码错误"), "");
        assert_eq!(unlock_error_after_lock_change(None, ""), "");
        // Staying locked keeps the message for the next attempt to read.
        assert_eq!(
            unlock_error_after_lock_change(Some("/相册"), "密码错误"),
            "密码错误"
        );
    }
}
