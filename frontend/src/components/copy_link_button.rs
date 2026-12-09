//! 复制直链 — the per-entry "copy this file's download address" button.
//!
//! It sits **beside** the card's open button, never inside it: a card is
//! itself a `<button>`, and a nested button is invalid HTML and
//! unreachable by keyboard.
//!
//! The copied value is the absolute download URL
//! ([`absolute_download_url`]): a relative `/api/stream?…` address pasted
//! into another tool would resolve against the wrong host. The clipboard
//! write is awaited, so the button can honestly say 已复制 or 复制失败 —
//! `navigator.clipboard` is absent outside secure contexts, and a
//! rejected write is reported with a next step instead of pretending.

use stylist::css;
use stylist::Style;
use wasm_bindgen_futures::JsFuture;
use yew::prelude::*;

use crate::api::absolute_download_url;
use crate::components::flat_icon::{FlatIcon, FlatIconKind};

#[derive(Properties, PartialEq)]
pub struct CopyLinkButtonProps {
    /// The entry's drive path — what the download URL is built from.
    pub path: String,
    /// The entry's display name, for the accessible label.
    pub name: String,
    /// Extra class from the host card, which positions this button (grid
    /// tile corner vs. list row's last column).
    #[prop_or_default]
    pub class: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CopyState {
    Idle,
    Copied,
    Failed,
}

fn copy_link_button_style() -> Style {
    Style::new(css!(
        r##"
        display: inline-flex;
        flex: none;
        align-items: center;
        justify-content: center;
        width: 2.25rem;
        height: 2.25rem;
        padding: 0;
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

        &:hover {
            box-shadow: var(--neu-raised-xs);
            color: var(--accent);
        }

        &:active {
            box-shadow: var(--neu-recessed-sm);
        }

        &:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 2px;
        }

        &[data-state="copied"] {
            box-shadow: var(--neu-recessed-sm);
            color: var(--accent);
        }

        &[data-state="failed"] {
            color: var(--danger);
        }

        /* The announcement exists for assistive tech only; the glyph and
           colour carry the same fact visually. */
        & .sr {
            position: absolute;
            width: 1px;
            height: 1px;
            overflow: hidden;
            clip: rect(0, 0, 0, 0);
            white-space: nowrap;
        }
        "##
    ))
    .expect("built-in component stylesheet must parse")
}

/// The absolute download address for `path` on this origin, or the
/// relative URL when no window/location is reachable (host tests).
fn absolute_url_for(path: &str) -> String {
    let origin = web_sys::window()
        .map(|window| window.location().origin().unwrap_or_default())
        .unwrap_or_default();
    absolute_download_url(&origin, path)
}

/// Writes `value` to the clipboard; `false` when the API is missing or
/// the write is rejected, so the caller can say so instead of lying.
/// `navigator.clipboard` is `undefined` outside secure contexts, so the
/// property is read through `Reflect` and checked before the cast the
/// generated binding would otherwise perform unchecked.
async fn write_clipboard(value: &str) -> bool {
    use wasm_bindgen::JsCast;
    let Some(window) = web_sys::window() else {
        return false;
    };
    let navigator = window.navigator();
    let property = js_sys::Reflect::get(&navigator, &wasm_bindgen::JsValue::from_str("clipboard"));
    let Ok(property) = property else {
        return false;
    };
    if property.is_undefined() || property.is_null() {
        return false;
    }
    let Ok(clipboard) = property.dyn_into::<web_sys::Clipboard>() else {
        return false;
    };
    JsFuture::from(clipboard.write_text(value)).await.is_ok()
}

#[function_component(CopyLinkButton)]
pub fn copy_link_button(props: &CopyLinkButtonProps) -> Html {
    let state = use_state_eq(|| CopyState::Idle);
    let style = copy_link_button_style();

    // A new entry at this position is a new attempt: yesterday's 已复制
    // must not stick to the file that took its place.
    {
        let state = state.clone();
        use_effect_with(props.path.clone(), move |_| {
            state.set(CopyState::Idle);
            || {}
        });
    }

    let (label, live, glyph, data_state) = match *state {
        CopyState::Idle => (
            format!("复制 {} 直链", props.name),
            String::new(),
            html! { <FlatIcon kind={FlatIconKind::Copy} /> },
            "idle",
        ),
        CopyState::Copied => (
            "已复制直链".to_string(),
            "已复制直链".to_string(),
            html! { <FlatIcon kind={FlatIconKind::Check} /> },
            "copied",
        ),
        CopyState::Failed => (
            format!("复制 {} 直链失败，请在预览中点下载", props.name),
            "复制失败，请改用预览页的下载".to_string(),
            html! { <FlatIcon kind={FlatIconKind::Copy} /> },
            "failed",
        ),
    };

    let onclick = {
        let state = state.clone();
        let path = props.path.clone();
        Callback::from(move |_| {
            let state = state.clone();
            let url = absolute_url_for(&path);
            yew::platform::spawn_local(async move {
                let ok = write_clipboard(&url).await;
                state.set(if ok {
                    CopyState::Copied
                } else {
                    CopyState::Failed
                });
            });
        })
    };

    html! {
        <button
            type="button"
            class={format!("{} {}", style.get_class_name(), props.class)}
            title={label.clone()}
            aria-label={label}
            data-state={data_state}
            {onclick}
        >
            <span aria-hidden="true">{ glyph }</span>
            <span class="sr" role="status" aria-live="polite">{ live }</span>
        </button>
    }
}
