//! The dark/light switch — the control the Yew port initially dropped.
//!
//! A port of the old Solid `ThemeToggle.tsx`. The first paint is not this
//! component's job: `frontend/index.html` carries an inline script that sets
//! `data-theme` from localStorage before the bundle runs, which is what stops
//! a remembered light theme from flashing dark on every navigation. By the
//! time this renders the attribute is already right — so the state is seeded
//! from the same storage the script read ([`read_theme`]), and the only time
//! this component writes the attribute is when the visitor clicks.
//!
//! Dark means *no attribute*: the stylesheet's `:root` block is the dark
//! theme (see [`theme_attribute`]). Writing the attribute (and the storage
//! key, via [`write_theme`]) happens only on click, exactly as the old
//! component did — mounting never rewrites what the pre-paint script set.

use stylist::css;
use stylist::Style;
use yew::prelude::*;

use crate::lib::theme::{
    next_theme, read_theme, theme_attribute, write_theme, StorageError, StorageLike, Theme,
};

/// The browser's `localStorage` behind the pure theme layer, swallowing
/// every failure the way [`read_theme`] / [`write_theme`] expect (a throwing
/// storage reads as the default and forgets writes).
struct BrowserStorage;

impl StorageLike for BrowserStorage {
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

fn theme_toggle_style() -> Style {
    // A port of the old ThemeToggle.module.scss, scoped by stylist instead
    // of a CSS module. The old `.icon` rule becomes a nested `& svg`.
    Style::new(css!(
        r##"
        display: inline-flex;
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

        & svg {
            width: 18px;
            height: 18px;
        }
        "##
    ))
    .expect("built-in component stylesheet must parse")
}

/// Writes the theme onto `<html>`: light sets `data-theme="light"`, dark
/// removes the attribute (the stylesheet's `:root` is already dark). A
/// document that cannot be reached simply keeps its current paint.
fn apply_theme_attribute(theme: Theme) {
    let Some(element) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.document_element())
    else {
        return;
    };
    match theme_attribute(theme) {
        None => {
            let _ = element.remove_attribute("data-theme");
        }
        Some(value) => {
            let _ = element.set_attribute("data-theme", value);
        }
    }
}

/// Keeps `<meta name="theme-color">` equal to the painted base colour: the
/// dark default's value is in the HTML head, the pre-paint script flips it
/// for a remembered light theme, and this flips it on every click after.
fn sync_theme_color(theme: Theme) {
    let Some(meta) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| {
            document
                .query_selector("meta[name=\"theme-color\"]")
                .ok()
                .flatten()
        })
    else {
        return;
    };
    let value = match theme {
        Theme::Dark => "#2b2e35",
        Theme::Light => "#ededed",
    };
    let _ = meta.set_attribute("content", value);
}

/// The moon shown in the dark state (the old component's `Moon`, verbatim)
/// and the sun shown in the light state (its `Sun`). Inline SVG: no icon
/// dependency is added for one glyph.
fn moon_icon() -> Html {
    html! {
        <svg viewBox="0 0 24 24" aria-hidden="true">
            <path fill="currentColor" d="M21 12.8A8.5 8.5 0 1 1 11.2 3a6.6 6.6 0 0 0 9.8 9.8Z" />
        </svg>
    }
}

fn sun_icon() -> Html {
    html! {
        <svg viewBox="0 0 24 24" aria-hidden="true">
            <path
                fill="currentColor"
                d="M12 17a5 5 0 1 1 0-10 5 5 0 0 1 0 10Zm0 4a1 1 0 0 1-1-1v-1.5a1 1 0 1 1 2 0v1.5a1 1 0 1 1 2 0v1.5ZM4 13a1 1 0 1 1 0-2H2.5a1 1 0 1 0 0 2H4Zm17.5 0a1 1 0 1 0 0-2H20a1 1 0 1 0 0 2h1.5Z"
            />
        </svg>
    }
}

#[function_component(ThemeToggle)]
pub fn theme_toggle() -> Html {
    // Seeded once from storage — the same read the pre-paint script made —
    // so the glyph and label agree with the painted theme from the first
    // frame. `use_state_eq`'s initializer runs only on mount.
    let theme = use_state_eq(|| read_theme(Some(&BrowserStorage)));
    let style = theme_toggle_style();

    let label = match *theme {
        Theme::Dark => "切换到亮色主题",
        Theme::Light => "切换到深色主题",
    };

    let onclick = {
        let theme = theme.clone();
        Callback::from(move |_event: MouseEvent| {
            let next = next_theme(*theme);
            theme.set(next);
            apply_theme_attribute(next);
            sync_theme_color(next);
            write_theme(next, Some(&BrowserStorage));
        })
    };

    let icon = match *theme {
        Theme::Dark => moon_icon(),
        Theme::Light => sun_icon(),
    };

    html! {
        <button
            class={style.get_class_name().to_string()}
            type="button"
            title={label}
            aria-label={label}
            {onclick}
        >
            { icon }
        </button>
    }
}
