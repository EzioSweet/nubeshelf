//! The shared shell for the navbar panels — 收藏 and 最近访问 (spec §6.8).
//!
//! A port of the old Solid `StatePanel.tsx` / `PanelShell`. `PanelShell` is
//! the chrome: the click-away layer, the anchored card, the header with its
//! title and close button, and Escape. `StatePanel` puts a saved-snapshot
//! list inside that shell. The two panels are the same thing — a floating
//! list of saved snapshots, each row an icon, a name, a path and a relative
//! date — so they share one component rather than two files that would
//! drift. What differs (the data, the empty copy, the favourite's remove
//! button) is props.
//!
//! A panel is an overlay anchored under the navbar, not a modal: it has no
//! dark scrim, and clicking anywhere else closes it — the listing stays
//! visible while the list is open.
//!
//! Layers (see `StatePanel.module.scss` in the old tree): backdrop and
//! panel both sit at z-index 15 — below the top bar (16, so its toggles
//! stay clickable) and below the preview overlay / lock modal (20, so a
//! panel that opened a preview ends up behind it).

use stylist::css;
use stylist::Style;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use yew::prelude::*;

use crate::lib::format::{
    east_offset_minutes, format_ago, is_hidden_row, kind_icon_for, HIDDEN_ROW_HINT,
    HIDDEN_ROW_LABEL,
};
use crate::state::panel::{panel_label, PanelKind};
use crate::state::recent::now_ms;

/// One row, in the shape both endpoints already agree on (the backend
/// stores these fields verbatim).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateRow {
    pub item_id: String,
    pub name: String,
    pub path: String,
    pub kind: String,
    /// Epoch milliseconds; `addedAt` for a favourite, `openedAt` for a recent.
    pub at: i64,
}

#[derive(Properties, PartialEq)]
pub struct StatePanelProps {
    /// Which panel this is; decides the title.
    pub kind: PanelKind,
    /// Newest first, exactly as the server sent it.
    pub rows: Vec<StateRow>,
    pub loading: bool,
    /// Whether the list has been fetched at least once, so an empty list is
    /// a fact, not a first frame.
    pub loaded: bool,
    /// Why the last load failed, in Chinese; `""` when it did not.
    pub error: String,
    /// What to say when the list is genuinely empty.
    pub empty_text: String,
    /// Closes the panel.
    pub on_close: Callback<()>,
    /// Opens a row's item in the browser.
    pub on_open: Callback<StateRow>,
    /// Removes a favourite; omitted for 最近访问, which has no per-row action.
    #[prop_or_default]
    pub on_remove: Option<Callback<StateRow>>,
}

#[derive(Properties, PartialEq)]
pub struct PanelShellProps {
    /// The header text, and the dialog's accessible name.
    pub title: String,
    /// Closes the panel; also bound to Escape.
    pub on_close: Callback<()>,
    pub children: Html,
}

fn state_panel_style() -> Style {
    Style::new(css!(
        r##"
        & .backdrop {
            position: fixed;
            inset: 0;
            z-index: 15;
            background: transparent;
        }

        & .panel {
            position: fixed;
            top: var(--topbar-h);
            right: var(--space-4);
            z-index: 15;
            display: flex;
            flex-direction: column;
            width: min(24rem, calc(100vw - 2 * var(--space-4)));
            max-height: min(70vh, 32rem);
            overflow: hidden;
            overscroll-behavior: contain;
            border-radius: var(--radius-lg);
            background: var(--bg);
            box-shadow: var(--shadow-lg);
        }

        & .head {
            display: flex;
            flex: none;
            align-items: center;
            gap: var(--space-2);
            padding: var(--space-3);
            background: var(--bg);
        }

        & .title {
            color: var(--text);
            font-size: 0.9rem;
            font-weight: 500;
        }

        & .close {
            flex: none;
            margin-left: auto;
            padding: var(--space-1) var(--space-3);
            border: 0;
            border-radius: var(--radius-sm);
            background: var(--bg);
            box-shadow: var(--neu-raised-sm);
            color: var(--muted);
            font-family: inherit;
            font-size: 0.85rem;
            cursor: pointer;
            transition: box-shadow 200ms ease-out, color 200ms ease-out;
        }

        & .close:hover {
            box-shadow: var(--neu-raised-xs);
            color: var(--text);
        }

        & .close:active {
            box-shadow: var(--neu-recessed-sm);
        }

        & .close:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 2px;
        }

        & .list {
            margin: 0;
            padding: var(--space-2);
            overflow-y: auto;
            overscroll-behavior: contain;
            list-style: none;
        }

        & .row {
            display: flex;
            align-items: stretch;
            border-radius: var(--radius);
            transition: box-shadow 200ms ease-out;
        }

        & .row:hover {
            box-shadow: var(--neu-recessed-sm);
        }

        & .open {
            display: flex;
            flex: 1;
            min-width: 0;
            align-items: center;
            gap: var(--space-3);
            padding: var(--space-2);
            border: 0;
            background: transparent;
            color: var(--text);
            font-family: inherit;
            text-align: left;
            cursor: pointer;
        }

        & .open:focus-visible,
        & .remove:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: -2px;
        }

        & .hidden {
            display: flex;
            flex: 1;
            min-width: 0;
            align-items: center;
            gap: var(--space-3);
            padding: var(--space-2);
            color: var(--muted);
        }

        & .icon {
            flex: none;
            font-size: 1.2rem;
            line-height: 1;
        }

        & .body {
            display: flex;
            min-width: 0;
            flex: 1;
            flex-direction: column;
            gap: 1px;
        }

        & .name {
            overflow: hidden;
            color: var(--text);
            font-size: 0.9rem;
            white-space: nowrap;
            text-overflow: ellipsis;
        }

        & .path {
            overflow: hidden;
            color: var(--text-faint);
            font-family: var(--font-mono);
            font-size: 0.7rem;
            white-space: nowrap;
            text-overflow: ellipsis;
        }

        & .when {
            flex: none;
            color: var(--muted);
            font-size: 0.75rem;
            white-space: nowrap;
            font-variant-numeric: tabular-nums;
        }

        & .remove {
            flex: none;
            padding: 0 var(--space-2);
            border: 0;
            background: transparent;
            color: var(--danger);
            font-size: 1rem;
            cursor: pointer;
            transition: color 200ms ease-out;
        }

        & .remove:hover {
            color: var(--accent-hover);
        }

        & .note,
        & .empty {
            margin: 0;
            padding: var(--space-4);
            color: var(--muted);
            font-size: 0.85rem;
            text-align: center;
        }

        & .error {
            margin: var(--space-3);
            padding: var(--space-3);
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            color: var(--danger);
            font-size: 0.85rem;
        }
    "##
    ))
    .expect("built-in component stylesheet must parse")
}

/// Escape closes the panel.
///
/// Bound on `window` in the **capture** phase, removed the same way, for
/// the reason the preview overlay learned the same lesson: nothing inside a
/// freshly opened panel has focus, so an element-scoped listener would miss
/// every press. `stopPropagation` keeps the key from reaching anything
/// under the panel. When a preview is also mounted, the preview's own
/// capture handler defers by design: it reads the shared panel state and,
/// while a panel is open, returns on Escape without closing the preview
/// or stopping propagation — so this handler, running after it, closes
/// the panel and the file behind stays up. The deferral is explicit, not
/// a z-index consequence (the overlay's 20 sits above this panel's 15);
/// it is what lets an audio bar keep playing under an open panel. The
/// panel is only
/// ever mounted while open (every wrapper gates on `open`), so this
/// component's existence is the condition.
#[function_component(PanelShell)]
pub fn panel_shell(props: &PanelShellProps) -> Html {
    let style = state_panel_style();
    {
        let close = props.on_close.clone();
        use_effect_with((), move |_| {
            let callback = Closure::wrap(Box::new(move |event: web_sys::KeyboardEvent| {
                if event.key() == "Escape" {
                    event.stop_propagation();
                    close.emit(());
                }
            }) as Box<dyn FnMut(web_sys::KeyboardEvent)>);
            let target: web_sys::EventTarget = web_sys::window()
                .expect("window must exist where a panel is mounted")
                .unchecked_into();
            let _ = target.add_event_listener_with_callback_and_bool(
                "keydown",
                callback.as_ref().unchecked_ref(),
                true,
            );
            move || {
                let _ = target.remove_event_listener_with_callback_and_bool(
                    "keydown",
                    callback.as_ref().unchecked_ref(),
                    true,
                );
            }
        });
    }

    let on_backdrop = {
        let close = props.on_close.clone();
        Callback::from(move |_| close.emit(()))
    };
    let on_close_click = {
        let close = props.on_close.clone();
        Callback::from(move |_| close.emit(()))
    };

    html! {
        <div class={style.get_class_name().to_string()}>
            // A transparent full-screen layer behind the panel, so a click
            // anywhere else closes it. No background: a popover, not a modal.
            <div class="backdrop" onclick={on_backdrop} aria-hidden="true" />
            <section class="panel" role="dialog" aria-label={props.title.clone()}>
                <header class="head">
                    <span class="title">{ props.title.clone() }</span>
                    <button class="close" type="button" onclick={on_close_click} title="关闭（Esc）">
                        { "关闭" }
                    </button>
                </header>
                { props.children.clone() }
            </section>
        </div>
    }
}

#[function_component(StatePanel)]
pub fn state_panel(props: &StatePanelProps) -> Html {
    let on_close = {
        let on_close = props.on_close.clone();
        Callback::from(move |_| on_close.emit(()))
    };

    // A three-way switch, because the states are exclusive: a note while
    // loading and a refusal on failure must never both be on screen.
    let body = if !props.error.is_empty() {
        html! { <p class="error">{ props.error.clone() }</p> }
    } else if props.loading && !props.loaded {
        html! { <p class="note">{ "加载中…" }</p> }
    } else {
        rows(props)
    };

    html! {
        <PanelShell title={panel_label(props.kind).to_string()} {on_close}>
            { body }
        </PanelShell>
    }
}

/// The list, or the empty state. A refetch while rows are on screen keeps
/// the rows rather than flashing.
fn rows(props: &StatePanelProps) -> Html {
    // One "now" for the whole list, computed once per render of these rows:
    // a row that read the clock for itself would give every line a slightly
    // different "just now".
    let now = now_ms();
    let offset = east_offset_minutes();
    if props.rows.is_empty() {
        return html! { <p class="empty">{ props.empty_text.clone() }</p> };
    }
    let items: Vec<Html> = props
        .rows
        .iter()
        .map(|row| {
            let when = format_ago(row.at, now, offset);
            let main = if is_hidden_row(&row.name, &row.path) {
                // Nothing to open and nowhere to navigate: a line of text
                // rather than a button.
                html! {
                    <span class="hidden">
                        <span class="icon" aria-hidden="true">{ "🔒" }</span>
                        <span class="body">
                            <span class="name">{ HIDDEN_ROW_LABEL }</span>
                            <span class="path">{ HIDDEN_ROW_HINT }</span>
                        </span>
                        <span class="when">{ when }</span>
                    </span>
                }
            } else {
                let on_open = props.on_open.clone();
                let row_clone = row.clone();
                let onclick = Callback::from(move |_| on_open.emit(row_clone.clone()));
                html! {
                    <button class="open" type="button" title={row.path.clone()} {onclick}>
                        <span class="icon" aria-hidden="true">{ kind_icon_for(&row.kind) }</span>
                        <span class="body">
                            <span class="name">{ row.name.clone() }</span>
                            <span class="path">{ row.path.clone() }</span>
                        </span>
                        <span class="when">{ when }</span>
                    </button>
                }
            };

            // Only 收藏 has a per-row action. A redacted row can still be
            // unfavourited — the id is known, only the name is not — so the
            // accessible name falls back to the generic label.
            let remove = match &props.on_remove {
                Some(on_remove) => {
                    let on_remove = on_remove.clone();
                    let row_clone = row.clone();
                    let onclick = Callback::from(move |_| on_remove.emit(row_clone.clone()));
                    let label = if row.name.is_empty() {
                        "取消收藏（文件名已加锁隐藏）".to_string()
                    } else {
                        format!("取消收藏 {}", row.name)
                    };
                    html! {
                        <button
                            class="remove"
                            type="button"
                            title="取消收藏"
                            aria-label={label}
                            {onclick}
                        >
                            { "♥" }
                        </button>
                    }
                }
                None => Html::default(),
            };

            html! {
                <li class="row" key={row.item_id.clone()}>
                    { main }
                    { remove }
                </li>
            }
        })
        .collect();

    html! { <ul class="list">{ items }</ul> }
}
