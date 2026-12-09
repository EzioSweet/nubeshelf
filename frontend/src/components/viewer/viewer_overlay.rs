//! 预览浮层 — the shell that picks a viewer and owns the keys.
//!
//! A port of the old Solid `ViewerOverlay.tsx`. An overlay, not a page: the
//! listing stays mounted behind it, and the only record that a preview is
//! open is the `?preview=` query the view owns (this component receives it
//! as the `path` prop and reports moves back through callbacks — it never
//! touches the URL). The listing entry behind the path is *derived* every
//! render ([`find_item`]), so a re-sort or an arrow step cannot leave the
//! caption describing yesterday's file while the stage shows today's; when
//! the path names nothing in this listing, the suffix decides
//! ([`viewer_for_path`]).
//!
//! ### Keys, scroll lock, fullscreen — RAII cleanup
//!
//! Three effects, each with its teardown registered beside its setup:
//!
//! - a **capture-phase** `keydown` listener on `window` (nothing inside a
//!   freshly opened overlay has focus, so an element-scoped listener would
//!   miss every press; capture also runs ahead of any player's own
//!   document-level handler), removed with the same capture flag on
//!   unmount. The handler reads its inputs from an `Rc<RefCell>` refreshed
//!   every render, so one registration serves every path the overlay steps
//!   through without re-binding.
//! - a **scroll lock** on `document.body` with a process-wide counter (the
//!   old counted lock): whoever releases last unlocks, so an arrow step —
//!   which re-renders this component in place — cannot leave the page
//!   scrollable under a full-screen frame, nor locked after the last close.
//!   The audio bar is excluded: it leaves the page usable.
//! - a **fullscreen check** on Escape (after the panel deferral below):
//!   leaving element fullscreen comes first, closing second, the
//!   convention every media control follows.
//!
//! ### Escape layering against the navbar panels
//!
//! When a navbar panel is open, the panel owns Escape — by explicit
//! deferral, exactly as the old `ViewerOverlay.tsx` did, NOT by z-index
//! (the overlay's 20 sits *above* the panels' 15, pinned by the layer
//! test, yet the panel still gets the key). The handler reads a
//! `panel_open` flag refreshed from `PanelStore` every render; while a
//! panel is open it returns on Escape without closing the preview and
//! without stopping propagation, so the panel's own capture handler
//! closes it and the file behind stays up — one press closes the panel,
//! the next closes the preview. That coexistence is reachable today: the
//! audio bar has no scrim, so an admin can open a track and a panel at
//! once, and the track keeps playing while the panel closes.
//!
//! ### Side effects on open
//!
//! Opening is a visit: an admin preview with a listing entry records
//! 最近访问 once per path (the store's five-minute dedup absorbs arrow
//! steps). The heart renders only for the admin — its list fetch is
//! admin-only, and a public heart could only ever say 收藏状态读取中.
//! Progress reporting belongs to the media players (`video_player` /
//! `audio_bar`, over the shared `state::progress` controller); the id they
//! report against comes from [`player_item_id`] here, and the saved row
//! from the same listing entry. Video and audio are native elements — no
//! dynamic chunk, no player library. Both are keyed by path, so switching
//! files unmounts the old player (report → pause) before the new one
//! mounts, exactly like the old keyed `Show`.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use stylist::css;
use stylist::Style;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use yew::prelude::*;

use crate::api::download_url;
use crate::components::favorite_button::FavoriteButton;
use crate::lib::path::{child_path, display_name, same_name};
use crate::state::panel::PanelStore;
use crate::state::recent::touch_recent;
use crate::types::Item;

use crate::state::progress::watched_label;

use super::audio_bar::AudioBar;
use super::image_lightbox::ImageLightbox;
use super::image_nav::{image_sequence, next_image};
use super::pdf_preview::PdfPreview;
use super::preview::{
    favorite_target, find_item, may_write_preview_state, player_item_id, recent_target, viewer_for,
    viewer_for_path, viewer_label, ViewerKind,
};
use super::text_preview::TextPreview;
use super::video_player::VideoPlayer;

#[derive(Properties, PartialEq)]
pub struct ViewerOverlayProps {
    /// The path from `?preview=` — the sole open-state record. The view only
    /// mounts this component while a path is shown.
    pub path: String,
    /// The directory on screen, which the image sequence belongs to and
    /// from which neighbour paths are built.
    pub dir: String,
    /// The current listing, already sorted: it decides the image sequence,
    /// the caption's viewer and every snapshot.
    pub items: Vec<Item>,
    /// Whether this browser holds an admin session. Every private write a
    /// preview makes (recent, the heart's list) hangs off it.
    pub admin_authenticated: bool,
    /// Moves the preview to another path; the view replaces the query.
    pub on_navigate: Callback<String>,
    /// Closes the overlay; the view removes the query parameter.
    pub on_close: Callback<()>,
}

/// Inputs the one capture-phase keydown listener reads. Refreshed every
/// render so a single registration (and a single RAII removal) serves the
/// overlay's whole life without re-binding per path.
#[derive(Clone)]
struct KeyHandler {
    kind: ViewerKind,
    path: String,
    dir: String,
    items: Vec<Item>,
    /// A navbar panel is open: Escape belongs to it (explicit deferral —
    /// see the module docs). Refreshed from `PanelStore` every render.
    panel_open: bool,
    on_navigate: Callback<String>,
    on_close: Callback<()>,
}

impl KeyHandler {
    /// One arrow press, in either direction: the neighbour in the displayed
    /// sequence, its path built from the directory on screen — never from
    /// `Item.id`, which is a Graph identifier, not a path.
    fn step(&self, delta: isize) {
        if let Some(next) = next_image(&self.items, &self.path, delta) {
            self.on_navigate.emit(child_path(&self.dir, &next.name));
        }
    }
}

/// How many overlays currently demand a locked page scroll.
static SCROLL_LOCKS: AtomicUsize = AtomicUsize::new(0);

fn set_body_overflow(value: &str) {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(body) = web_sys::window()
            .and_then(|window| window.document())
            .and_then(|document| document.body())
        {
            let _ = body.style().set_property("overflow", value);
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = value;
    }
}

/// Acquires the counted scroll lock; the matching release is the effect
/// cleanup's job, so unmount (close, navigation away, test end) always
/// unlocks through the same code path.
fn acquire_scroll_lock() {
    SCROLL_LOCKS.fetch_add(1, Ordering::SeqCst);
    set_body_overflow("hidden");
}

fn release_scroll_lock() {
    let remaining = SCROLL_LOCKS
        .fetch_sub(1, Ordering::SeqCst)
        .saturating_sub(1);
    if remaining == 0 {
        set_body_overflow("");
    }
}

/// Leaves element fullscreen if something is in it, and says whether it
/// did. `document.fullscreenElement` is the whole test; the exit promise
/// is deliberately unawaited so key handling never stalls on it.
fn exit_fullscreen_if_active() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        let Some(document) = web_sys::window().and_then(|window| window.document()) else {
            return false;
        };
        if document.fullscreen_element().is_none() {
            return false;
        }
        // The standard exit; the webkit-prefixed fallback the old code
        // carried is dropped (web-sys exposes only the standard API, and
        // every browser this app targets ships it unprefixed). This binding
        // returns unit (no promise to await), so commanding the exit is
        // enough to count the press consumed.
        document.exit_fullscreen();
        return true;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        false
    }
}

fn viewer_overlay_style() -> Style {
    Style::new(css!(
        r##"
        /* --- framed overlay (z-index 20: above the topbar's 16 and the
               panels' 15, the same layer the lock modal lives on) --- */
        & .scrim {
            position: fixed;
            inset: 0;
            z-index: 20;
            background: var(--overlay);
        }

        & .frame {
            position: fixed;
            inset: var(--space-4);
            z-index: 20;
            display: flex;
            flex-direction: column;
            overflow: hidden;
            overscroll-behavior: contain;
            border-radius: var(--radius-lg);
            background: var(--bg);
            box-shadow: var(--shadow-lg);
        }

        & .bar {
            display: flex;
            flex: none;
            align-items: center;
            gap: var(--space-3);
            padding: var(--space-2) var(--space-3);
            background: var(--bg);
        }

        & .kind {
            flex: none;
            padding: 2px var(--space-2);
            border-radius: var(--radius-pill);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            color: var(--accent);
            font-size: 0.75rem;
            font-weight: 500;
        }

        & .name {
            min-width: 0;
            overflow: hidden;
            color: var(--text);
            font-size: 0.9rem;
            text-overflow: ellipsis;
            white-space: nowrap;
        }

        & .position {
            flex: none;
            color: var(--muted);
            font-family: var(--font-mono);
            font-size: 0.8rem;
            font-variant-numeric: tabular-nums;
        }

        & .actions {
            display: inline-flex;
            flex: none;
            align-items: center;
            gap: var(--space-2);
            margin-left: auto;
        }

        & .close,
        & .download {
            flex: none;
            padding: var(--space-1) var(--space-3);
            border: 0;
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-raised-sm);
            color: var(--muted);
            font-family: inherit;
            font-size: 0.85rem;
            cursor: pointer;
            transition: box-shadow 200ms ease-out, color 200ms ease-out;
        }

        & .download {
            text-decoration: none;
            white-space: nowrap;
        }

        & .close:hover,
        & .download:hover {
            box-shadow: var(--neu-raised-xs);
            color: var(--text);
        }

        & .close:active,
        & .download:active {
            box-shadow: var(--neu-recessed-sm);
        }

        & .close:focus-visible,
        & .download:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 2px;
        }

        & .stage {
            position: relative;
            display: flex;
            flex: 1;
            min-height: 0;
            align-items: center;
            justify-content: center;
            margin: var(--space-3);
            overflow: hidden;
            border-radius: var(--radius-lg);
            background: var(--bg);
            box-shadow: var(--neu-recessed);
        }

        "##
    ))
    .expect("built-in component stylesheet must parse")
}

#[function_component(ViewerOverlay)]
pub fn viewer_overlay(props: &ViewerOverlayProps) -> Html {
    let style = viewer_overlay_style();

    // Everything the stage and caption say is derived from the listing
    // entry this path names — or, failing that, from the suffix.
    let entry = find_item(&props.items, &props.path);
    let kind = match &entry {
        // A folder entry the query somehow names: the old shell fell back
        // to text rather than the suffix, and so does this one.
        Some(entry) => viewer_for(entry).unwrap_or(ViewerKind::Text),
        None => viewer_for_path(&props.path),
    };
    let name = display_name(&props.path).to_string();
    let is_bar = kind == ViewerKind::Audio;

    // Whether a navbar panel is open, read through the context directly
    // rather than requiring it: without a provider there are no panels,
    // so "a panel is open" is simply no.
    let panel_open = use_context::<PanelStore>().is_some_and(|panels| panels.current().is_some());

    // The keydown handler's inputs, refreshed below on every render.
    let handler = {
        let initial = KeyHandler {
            kind,
            path: props.path.clone(),
            dir: props.dir.clone(),
            items: props.items.clone(),
            panel_open,
            on_navigate: props.on_navigate.clone(),
            on_close: props.on_close.clone(),
        };
        let cell = use_state(|| Rc::new(RefCell::new(initial)));
        (*cell).clone()
    };
    {
        let mut slot = handler.borrow_mut();
        slot.kind = kind;
        slot.path = props.path.clone();
        slot.dir = props.dir.clone();
        slot.items = props.items.clone();
        slot.panel_open = panel_open;
        slot.on_navigate = props.on_navigate.clone();
        slot.on_close = props.on_close.clone();
    }

    // Capture-phase keys on `window`, removed the same way on unmount.
    {
        let handler = handler.clone();
        use_effect_with((), move |_| {
            let callback = Closure::wrap(Box::new(move |event: web_sys::KeyboardEvent| {
                let handler = handler.borrow().clone();
                match event.key().as_str() {
                    "Escape" => {
                        // Panel first: while a navbar panel is open it owns
                        // Escape (the old shell's explicit deferral). Return
                        // without closing and without stopping propagation,
                        // so the panel's own capture handler closes it and
                        // the preview behind stays up. This check precedes
                        // the fullscreen check, as it did in the old order.
                        if handler.panel_open {
                            return;
                        }
                        // Fullscreen first, close second. Either way the
                        // press is consumed here: `stopImmediatePropagation`
                        // keeps any later listener on the same target from
                        // hearing it, and `stopPropagation` keeps it from
                        // reaching anything inside the stage.
                        let consumed = exit_fullscreen_if_active();
                        event.stop_immediate_propagation();
                        event.stop_propagation();
                        if !consumed {
                            handler.on_close.emit(());
                        }
                    }
                    "ArrowRight" if handler.kind == ViewerKind::Image => {
                        event.prevent_default();
                        handler.step(1);
                    }
                    "ArrowLeft" if handler.kind == ViewerKind::Image => {
                        event.prevent_default();
                        handler.step(-1);
                    }
                    _ => {}
                }
            }) as Box<dyn FnMut(web_sys::KeyboardEvent)>);
            let target: web_sys::EventTarget = web_sys::window()
                .expect("window must exist where the overlay is mounted")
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

    // The page behind must not scroll under a framed preview; the audio
    // bar leaves it usable. Counted, released from the effect cleanup.
    {
        let locked = !is_bar;
        use_effect_with(locked, move |locked| {
            let locked = *locked;
            if locked {
                acquire_scroll_lock();
            }
            move || {
                if locked {
                    release_scroll_lock();
                }
            }
        });
    }

    // 打开预览即记入最近访问 — once per path, admin-only, entry-only. The
    // store's dedup decides whether this opening is a new visit at all.
    let recent = recent_target(entry.as_ref(), &props.dir);
    {
        let admin = props.admin_authenticated;
        use_effect_with((recent.clone(), admin), move |(target, admin)| {
            if let Some(target) = target.clone() {
                if may_write_preview_state(*admin, &target.item_id) {
                    yew::platform::spawn_local(touch_recent(target));
                }
            }
            || {}
        });
    }

    // `3 / 12`, this image's place in the directory's image run.
    let position = {
        let images = image_sequence(&props.items);
        match images.iter().position(|each| same_name(&each.name, &name)) {
            Some(index) if !images.is_empty() => format!("{} / {}", index + 1, images.len()),
            _ => String::new(),
        }
    };
    let has_neighbours = image_sequence(&props.items).len() > 1;
    // The saved position and the id the players resume/report against,
    // both straight off the listing entry (`""`/None for a deep link —
    // the flag the players read to skip reporting entirely).
    let saved_progress = entry.as_ref().and_then(|entry| entry.progress);
    let player_id = player_item_id(entry.as_ref());
    let watched = watched_label(saved_progress);
    let favorite = favorite_target(entry.as_ref(), &props.dir, &props.path);
    let download_href = if props.path.is_empty() {
        String::new()
    } else {
        download_url(&props.path)
    };

    let step_callback = |delta: isize| {
        let items = props.items.clone();
        let path = props.path.clone();
        let dir = props.dir.clone();
        let on_navigate = props.on_navigate.clone();
        Callback::from(move |_| {
            if let Some(next) = next_image(&items, &path, delta) {
                on_navigate.emit(child_path(&dir, &next.name));
            }
        })
    };
    let on_close_click = {
        let on_close = props.on_close.clone();
        Callback::from(move |_| on_close.emit(()))
    };
    // The audio bar's `on_close` is a unit callback, not a click handler.
    let on_close_unit = {
        let on_close = props.on_close.clone();
        Callback::from(move |_: ()| on_close.emit(()))
    };
    let on_scrim = {
        let on_close = props.on_close.clone();
        Callback::from(move |_| on_close.emit(()))
    };

    // The header's right-hand group: watched label, heart (admin only), the
    // download anchor and 关闭 — one auto-margined group so they travel
    // together. The heart sits here rather than on the card, which is a
    // `<button>`: a nested one would be invalid HTML.
    let actions = html! {
        <span class="actions">
            if !watched.is_empty() {
                <span class="position">{ watched.clone() }</span>
            }
            if props.admin_authenticated {
                <FavoriteButton snapshot={favorite.clone()} />
            }
            if !download_href.is_empty() {
                <a
                    class="download"
                    href={download_href.clone()}
                    download=""
                    title="下载（保留原始文件名）"
                    aria-label={format!("下载 {name}")}
                >
                    { "下载" }
                </a>
            }
            <button class="close" type="button" onclick={on_close_click} title="关闭（Esc）">
                { "关闭" }
            </button>
        </span>
    };

    if is_bar {
        // 音频播放条: a bottom strip, not a centred panel — the listing
        // behind stays usable, which is the point of a bar rather than a
        // modal. The bar carries its own heart/download/close, so the
        // framed header's actions are not drawn here. Keyed by path (the
        // old keyed `Show`): switching tracks unmounts the old bar —
        // report, then pause — before the new one mounts.
        let snapshot = if props.admin_authenticated {
            Some(favorite.clone())
        } else {
            None
        };
        return html! {
            <div class={style.get_class_name().to_string()}>
                <AudioBar
                    key={props.path.clone()}
                    path={props.path.clone()}
                    name={name.clone()}
                    item_id={player_id.clone()}
                    progress={saved_progress}
                    admin_authenticated={props.admin_authenticated}
                    {snapshot}
                    on_close={on_close_unit.clone()}
                />
            </div>
        };
    }

    let stage = match kind {
        ViewerKind::Image => {
            let on_prev = if has_neighbours {
                Some(step_callback(-1))
            } else {
                None
            };
            let on_next = if has_neighbours {
                Some(step_callback(1))
            } else {
                None
            };
            html! {
                <ImageLightbox
                    path={props.path.clone()}
                    {on_prev}
                    {on_next}
                />
            }
        }
        // The native player, keyed by path so a switch unmounts the old
        // one (report → pause) before the new one mounts. No dynamic
        // chunk is loaded here.
        ViewerKind::Video => {
            html! {
                <VideoPlayer
                    key={props.path.clone()}
                    path={props.path.clone()}
                    item_id={player_id.clone()}
                    progress={saved_progress}
                    admin_authenticated={props.admin_authenticated}
                />
            }
        }
        ViewerKind::Pdf => {
            html! { <PdfPreview path={props.path.clone()} /> }
        }
        ViewerKind::Text => {
            html! { <TextPreview path={props.path.clone()} /> }
        }
        ViewerKind::Audio => Html::default(),
    };

    html! {
        <div class={style.get_class_name().to_string()}>
            // The scrim is its own element, not the frame's background: a
            // click on the picture must not bubble into a close.
            <div class="scrim" onclick={on_scrim} />
            <section class="frame" role="dialog" aria-modal="true" aria-label={name.clone()}>
                <header class="bar">
                    <span class="kind">{ viewer_label(kind) }</span>
                    <span class="name" title={props.path.clone()}>{ name.clone() }</span>
                    if !position.is_empty() {
                        <span class="position">{ position.clone() }</span>
                    }
                    { actions }
                </header>
                <div class="stage">
                    { stage }
                </div>
            </section>
        </div>
    }
}
