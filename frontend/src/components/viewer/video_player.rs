//! 视频播放 — a native `<video>` inside the overlay.
//!
//! A port of the old Solid `VideoPlayer.tsx` with the player library
//! replaced by the element itself: native `controls` (play, seek, volume,
//! fullscreen), `playsinline`, and `controlslist="nodownload"` so the
//! element's own menu offers no save — the overlay header's 下载 (pointed
//! at `/api/stream?path=…&download=1`, where the backend sets
//! `Content-Disposition`) is the one download. No autoplay: the visitor
//! clicked a card, not "play next"; resume still applies, because the
//! seek happens on `loadedmetadata` whether or not playback ever starts.
//!
//! The URL is `/api/stream` (`stream_url`), the endpoint that supports
//! `Range` in proxy mode (seeking) and 302s to the CDN in redirect mode.
//! `/api/preview` is PDF-only and deliberately not used here.
//!
//! ### Lifecycle
//!
//! The overlay keys this component by path (the old keyed-`Show` rule),
//! so switching files unmounts the old player first: its teardown reads
//! the last position, reports it, and only then pauses — a position read
//! after the pause/element swap could be the next file's 0. Exactly one
//! `<video>` is ever in the document per preview, and a removed element
//! cannot keep sounding unrecoverably. As a fallback for un-keyed use,
//! the shared session also resets when the path prop changes.
//!
//! ### 续播与上报 (spec §7.3)
//!
//! All of it is the shared machine in `media.rs` over
//! [`MediaProgress`](crate::state::progress::MediaProgress): a one-shot
//! clamped seek on `loadedmetadata`, the ten-second gate on `timeupdate`,
//! flushes on `pause`, on a deliberate seek landing, when the tab hides,
//! and on teardown; `{positionMs: durationMs}` and only that at `ended`.
//! Reports go only for an admin session with a real item id, and a failed
//! report never interrupts playback.
//!
//! Escape is the overlay's business: its capture-phase handler leaves
//! fullscreen first (after the panel deferral) and closes second, and the
//! native fullscreen the controls enter is the standard one that check
//! reads. Arrow keys over a focused video reach the element's own seek
//! handling; the overlay only pages images.

use std::cell::RefCell;
use std::rc::Rc;

use stylist::Style;
use stylist::css;
use yew::prelude::*;

use crate::api::stream_url;
use crate::types::Progress;

use super::media::{
    MediaShared, ReportCtx, flush_finished, flush_position, handle_seeked, handle_seeking,
    issue_resume_seek, media_duration, media_position, use_visibility_flush_and_teardown,
};

#[derive(Properties, PartialEq)]
pub struct VideoPlayerProps {
    /// The video to play, as a drive path.
    pub path: String,
    /// The OneDrive item id `PUT /api/progress` is keyed by. `""` when the
    /// overlay has no listing entry — every report is then skipped rather
    /// than sent against a made-up key.
    #[prop_or_default]
    pub item_id: String,
    /// The position saved for this item, from the listing; `None` starts
    /// from the beginning.
    #[prop_or_default]
    pub progress: Option<Progress>,
    /// Whether this browser holds an admin session. The progress write is
    /// admin-only, so a public visitor's reports are skipped before the
    /// clocks are even read.
    pub admin_authenticated: bool,
}

fn video_player_style() -> Style {
    Style::new(css!(
        r##"
        /* Definite root size, same reason as PdfPreview: without it the
           `.box`/`.player` percentage chain collapses to intrinsic
           sizing against the stage's auto-sized flex item. */
        width: 100%;
        height: 100%;
        min-height: 0;

        & .box {
            position: relative;
            display: flex;
            flex-direction: column;
            width: 100%;
            height: 100%;
            min-height: 0;
            align-items: center;
            justify-content: center;
            background: var(--bg);
        }

        /* Media letterbox stays black in both themes: the one deliberate
           non-token surface, like the QR code's white. */
        & .player {
            width: 100%;
            height: 100%;
            min-height: 0;
            background: #000000;
        }

        & .error {
            margin: 0;
            padding: var(--space-4);
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            color: var(--danger);
            font-size: 0.9rem;
        }
    "##
    ))
    .expect("built-in component stylesheet must parse")
}

/// The element's `(position, duration)` right now, through its node ref.
fn read_clocks(media_ref: &NodeRef) -> Option<(Option<u64>, u64)> {
    media_ref
        .cast::<web_sys::HtmlVideoElement>()
        .map(|element| (media_position(&element), media_duration(&element)))
}

#[function_component(VideoPlayer)]
pub fn video_player(props: &VideoPlayerProps) -> Html {
    let style = video_player_style();
    let media_ref = use_node_ref();
    let failed = use_state_eq(|| false);

    // One session per file. The overlay keys this component by path, so a
    // switch unmounts (report → pause) before the new session exists; the
    // path check here is the fallback for un-keyed use.
    let shared = {
        let initial = Rc::new(RefCell::new(MediaShared::new(&props.path, props.progress)));
        let cell = use_state(|| initial);
        (*cell).clone()
    };
    {
        let mut slot = shared.borrow_mut();
        if slot.path != props.path {
            *slot = MediaShared::new(&props.path, props.progress);
        }
    }

    // The report inputs, refreshed every render (see `media::ReportCtx`).
    let ctx = {
        let initial = Rc::new(RefCell::new(ReportCtx {
            item_id: props.item_id.clone(),
            admin_authenticated: props.admin_authenticated,
        }));
        let cell = use_state(|| initial);
        (*cell).clone()
    };
    {
        let mut slot = ctx.borrow_mut();
        slot.item_id.clone_from(&props.item_id);
        slot.admin_authenticated = props.admin_authenticated;
    }

    // A new path is a new attempt: the old failure must not stick.
    {
        let failed = failed.clone();
        use_effect_with(props.path.clone(), move |_path| {
            failed.set(false);
            || {}
        });
    }

    // Hidden-tab flush + teardown (report before pause), registered once.
    {
        let read = {
            let media_ref = media_ref.clone();
            Rc::new(move || read_clocks(&media_ref)) as Rc<dyn Fn() -> Option<(Option<u64>, u64)>>
        };
        let pause = {
            let media_ref = media_ref.clone();
            Rc::new(move || {
                if let Some(element) = media_ref.cast::<web_sys::HtmlVideoElement>() {
                    let _ = element.pause();
                }
            }) as Rc<dyn Fn()>
        };
        use_visibility_flush_and_teardown(read, pause, shared.clone(), ctx.clone());
    }

    let clocks = {
        let media_ref = media_ref.clone();
        move || read_clocks(&media_ref).unwrap_or((None, 0))
    };

    let on_loadedmetadata = {
        let media_ref = media_ref.clone();
        let shared = shared.clone();
        Callback::from(move |_: yew::Event| {
            if let Some(element) = media_ref.cast::<web_sys::HtmlVideoElement>() {
                issue_resume_seek(&shared, &element);
            }
        })
    };
    let on_timeupdate = {
        let shared = shared.clone();
        let ctx = ctx.clone();
        let clocks = clocks.clone();
        Callback::from(move |_: yew::Event| {
            let (position, duration) = clocks();
            flush_position(&shared, &ctx, position, duration, false, false);
        })
    };
    let on_pause = {
        let shared = shared.clone();
        let ctx = ctx.clone();
        let clocks = clocks.clone();
        Callback::from(move |_: yew::Event| {
            let (position, duration) = clocks();
            // A pause is when a position is most likely to be lost.
            flush_position(&shared, &ctx, position, duration, true, false);
        })
    };
    let on_seeking = {
        let shared = shared.clone();
        Callback::from(move |_: yew::Event| handle_seeking(&shared))
    };
    let on_seeked = {
        let shared = shared.clone();
        let ctx = ctx.clone();
        let clocks = clocks.clone();
        Callback::from(move |_: yew::Event| {
            let (position, duration) = clocks();
            handle_seeked(&shared, &ctx, position, duration);
        })
    };
    let on_ended = {
        let shared = shared.clone();
        let ctx = ctx.clone();
        let clocks = clocks.clone();
        Callback::from(move |_: yew::Event| {
            let (_position, duration) = clocks();
            flush_finished(&shared, &ctx, duration);
        })
    };
    let on_error = {
        let failed = failed.clone();
        Callback::from(move |_: yew::Event| failed.set(true))
    };
    // Recovery: a successful play clears an earlier error instead of
    // leaving its explanation beside a playing video forever.
    let on_play = {
        let failed = failed.clone();
        Callback::from(move |_: yew::Event| failed.set(false))
    };

    // The element stays mounted on error (its controls remain, and a
    // transient failure should not tear the player down): the Chinese
    // explanation renders beside it, like the audio bar's error span.
    let picture = html! {
        <>
            <video
                class="player"
                ref={media_ref}
                src={stream_url(&props.path)}
                preload="metadata"
                controls={true}
                playsinline={true}
                controlslist="nodownload"
                onloadedmetadata={on_loadedmetadata}
                ontimeupdate={on_timeupdate}
                onpause={on_pause}
                onseeking={on_seeking}
                onseeked={on_seeked}
                onended={on_ended}
                onplay={on_play}
                onerror={on_error}
            />
            if *failed {
                <p class="error" role="status">{ "视频无法播放。这个浏览器可能不支持该视频的编码格式。" }</p>
            }
        </>
    };

    html! {
        <div class={style.get_class_name().to_string()}>
            <div class="box">
                { picture }
            </div>
        </div>
    }
}
