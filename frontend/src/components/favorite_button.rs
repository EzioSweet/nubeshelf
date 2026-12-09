//! 收藏心形按钮 (spec §6.8) — the control that writes 收藏 from inside a
//! preview.
//!
//! A port of the old Solid `FavoriteButton.tsx`. It lives in the preview
//! overlay's header rather than on the cards: a card is itself clickable,
//! and a nested button is invalid HTML and unreachable by keyboard. (The
//! overlay integration is the viewer task; this button is usable standalone
//! with just a snapshot prop and the shared favorites context.)
//!
//! The button holds no list state of its own beyond a busy flag. Filled or
//! empty is read from the shared favorites store, so the heart and the 收藏
//! panel are the same fact twice rather than two copies that can disagree.
//!
//! ### The third state: not yet known
//!
//! The store starts empty, and a preview opened on a fresh page load has no
//! favourites list until something fetches it. Rendering ♡ there would
//! assert "not saved" on no evidence, and the first click would re-add a row
//! the server already holds, leaving the visitor unable to unfavourite. So
//! while `loaded` is false the button shows `…`, is disabled, and says
//! 收藏状态读取中, and `aria-pressed` is dropped rather than set false — a
//! `false` there would be the same false negative the glyph would be. The
//! button asks the store to load the list on mount (the old overlay did this
//! on the button's behalf; asking here keeps the button correct standalone,
//! and `ensure_loaded` fetches at most once either way).
//!
//! An empty `itemId` disables the button rather than hiding it: the file is
//! real, but it cannot be keyed on the server. It keeps the empty heart — it
//! can never be saved, so it is not "still loading".

use stylist::css;
use stylist::Style;
use yew::prelude::*;

use crate::state::favorites::{heart_state, FavoritesStore, HeartState};
use crate::types::ItemSnapshot;

#[derive(Properties, PartialEq)]
pub struct FavoriteButtonProps {
    /// The item to toggle: id, name, path and kind — exactly what the
    /// endpoint takes. A snapshot rather than an `Item` because the caller
    /// may be describing a file the listing cannot name (a deep link).
    pub snapshot: ItemSnapshot,
}

fn favorite_button_style() -> Style {
    Style::new(css!(
        r##"
        display: inline-flex;
        flex: none;
        align-items: center;
        justify-content: center;
        width: 2.25rem;
        height: 2.25rem;
        border: 0;
        border-radius: var(--radius-sm);
        background: var(--bg);
        box-shadow: var(--neu-raised-sm);
        color: var(--muted);
        font-family: inherit;
        font-size: 1rem;
        line-height: 1;
        cursor: pointer;
        transition: box-shadow 200ms ease-out, color 200ms ease-out;

        &:hover:not(:disabled) {
            box-shadow: var(--neu-raised-xs);
            color: var(--danger);
        }

        &:active:not(:disabled) {
            box-shadow: var(--neu-recessed-sm);
        }

        &:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 2px;
        }

        &[aria-pressed="true"] {
            box-shadow: var(--neu-recessed-sm);
            color: var(--danger);
        }

        &:disabled {
            box-shadow: var(--neu-recessed-sm);
            color: var(--text-faint);
            cursor: not-allowed;
        }
    "##
    ))
    .expect("built-in component stylesheet must parse")
}

/// The accessible label for the current state — also the tooltip.
fn button_label(item_id: &str, heart: HeartState) -> String {
    if item_id.is_empty() {
        return "这个文件还不能收藏".to_string();
    }
    match heart {
        HeartState::Unknown => "收藏状态读取中".to_string(),
        HeartState::Saved => "取消收藏".to_string(),
        HeartState::Unsaved => "收藏".to_string(),
    }
}

#[function_component(FavoriteButton)]
pub fn favorite_button(props: &FavoriteButtonProps) -> Html {
    let favorites = use_context::<FavoritesStore>()
        .expect("收藏状态未提供：FavoriteButton 必须渲染在 App 的 FavoritesStore Context 内。");
    let busy = use_state_eq(|| false);
    let style = favorite_button_style();

    // Make sure the list is known before the glyph claims anything. Runs
    // again when the snapshot's id changes; `ensure_loaded` itself is a
    // no-op once loaded or already in flight.
    {
        let favorites = favorites.clone();
        let item_id = props.snapshot.item_id.clone();
        use_effect_with(item_id, move |item_id| {
            if !item_id.is_empty() {
                let favorites = favorites.clone();
                yew::platform::spawn_local(async move {
                    favorites.ensure_loaded().await;
                });
            }
            || {}
        });
    }

    let state = favorites.state();
    let saved = crate::state::favorites::is_favorited(&state.items, &props.snapshot.item_id);
    let heart = heart_state(state.loaded, saved);
    let empty_id = props.snapshot.item_id.is_empty();
    let label = button_label(&props.snapshot.item_id, heart);

    let glyph = if empty_id {
        "♡"
    } else {
        match heart {
            HeartState::Saved => "♥",
            HeartState::Unsaved => "♡",
            HeartState::Unknown => "…",
        }
    };
    // Dropped while unknown, for the reason in the module docs.
    let aria_pressed = if heart == HeartState::Unknown {
        None
    } else {
        Some(if heart == HeartState::Saved {
            "true"
        } else {
            "false"
        })
    };

    let onclick = {
        let favorites = favorites.clone();
        let busy = busy.clone();
        let snapshot = props.snapshot.clone();
        Callback::from(move |_| {
            // A click while busy, id-less, or unknown writes nothing.
            if *busy || snapshot.item_id.is_empty() || heart == HeartState::Unknown {
                return;
            }
            let favorites = favorites.clone();
            let busy = busy.clone();
            let snapshot = snapshot.clone();
            busy.set(true);
            yew::platform::spawn_local(async move {
                favorites.toggle(snapshot).await;
                // The store has already rolled the list back on a failure;
                // the button only becomes clickable again.
                busy.set(false);
            });
        })
    };

    html! {
        <button
            type="button"
            class={style.get_class_name().to_string()}
            aria-pressed={aria_pressed}
            title={label.clone()}
            aria-label={label}
            disabled={empty_id || *busy || heart == HeartState::Unknown}
            {onclick}
        >
            <span aria-hidden="true">{ glyph }</span>
        </button>
    }
}
