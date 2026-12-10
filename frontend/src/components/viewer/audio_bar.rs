//! 音频播放条 (spec §7.3) — a strip pinned to the bottom of the window.
//!
//! A port of the old Solid `AudioBar.tsx`: a plain `<audio>` with the four
//! controls a listener reaches for — play/pause, a seek bar, the time,
//! and close — plus the same heart and 下载 the framed overlay offers,
//! because for audio this bar *is* the preview. It is deliberately not a
//! modal: the page behind stays usable (no scroll lock), which is the
//! point of a bar rather than a frame.
//!
//! ### 续播与上报 (spec §7.3)
//!
//! The same shared machine as the video player ([`MediaProgress`] over
//! the state in `media.rs`): a one-shot clamped seek on `loadedmetadata`,
//! the ten-second gate on `timeupdate`, flushes on `pause`, on a
//! deliberate seek, when the tab hides, and on teardown — report first,
//! then pause, in the same cleanup — and `{positionMs: durationMs}` and
//! only that at `ended`. The seek bar's own input is the deliberate-seek
//! signal here: like the old bar, it drops the resume guard before the
//! element moves, so a later `loadedmetadata` cannot yank the listener
//! back to the opening position mid-track.
//!
//! The source is `/api/stream` (`stream_url`), never the PDF-only
//! `/api/preview`.
//!
//! [`MediaProgress`]: crate::state::progress::MediaProgress

use std::cell::RefCell;
use std::rc::Rc;

use stylist::Style;
use stylist::css;
use wasm_bindgen::JsCast;
use yew::prelude::*;

use crate::api::{download_url, stream_url};
use crate::lib::format::format_clock;
use crate::types::Progress;

use super::media::{
    MediaShared, ReportCtx, flush_finished, flush_position, handle_seeked, handle_seeking,
    issue_resume_seek, media_duration, media_position, use_visibility_flush_and_teardown,
};

#[derive(Properties, PartialEq)]
pub struct AudioBarProps {
    /// The track to play, as a drive path.
    pub path: String,
    /// What to call it in the bar.
    pub name: String,
    /// The OneDrive item id `PUT /api/progress` is keyed by. `""` when the
    /// overlay has no listing entry — every report is then skipped.
    #[prop_or_default]
    pub item_id: String,
    /// The position saved for this track, from the listing; `None` starts
    /// from the beginning.
    #[prop_or_default]
    pub progress: Option<Progress>,
    /// Whether this browser holds an admin session. The progress write is
    /// admin-only, so a public visitor's reports are skipped entirely.
    pub admin_authenticated: bool,
    /// Closes the preview — the view removes the query parameter, which
    /// unmounts this bar and runs its report-then-pause teardown.
    pub on_close: Callback<()>,
}

fn audio_bar_style() -> Style {
    Style::new(css!(
        r##"
        & .bar {
            /* Named container for the bar's own controls: the bar spans
               the viewport, so its media-query width and its container
               width coincide today — but the controls answer to the bar
               they sit in, and the name survives the bar being docked
               anywhere narrower tomorrow. */
            container-type: inline-size;
            container-name: audio-bar;
            position: fixed;
            right: 0;
            bottom: 0;
            left: 0;
            z-index: 20;
            display: flex;
            align-items: center;
            gap: var(--space-3);
            padding: var(--space-2) var(--space-4);
            padding-right: max(var(--space-4), env(safe-area-inset-right));
            padding-bottom: max(var(--space-2), env(safe-area-inset-bottom));
            padding-left: max(var(--space-4), env(safe-area-inset-left));
            background: var(--bg);
            box-shadow: var(--shadow);
        }

        & .name {
            min-width: 0;
            overflow: hidden;
            color: var(--text);
            font-size: 0.9rem;
            text-overflow: ellipsis;
            white-space: nowrap;
        }

        & .play,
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

        & .play {
            min-width: 2.5rem;
            box-shadow: var(--neu-recessed-sm);
            color: var(--accent);
            font-size: 1rem;
        }

        & .play:hover,
        & .close:hover,
        & .download:hover {
            box-shadow: var(--neu-raised-xs);
            color: var(--text);
        }

        & .play:hover {
            color: var(--accent-hover);
        }

        & .play:active,
        & .close:active,
        & .download:active {
            box-shadow: var(--neu-recessed-sm);
        }

        & .play:focus-visible,
        & .close:focus-visible,
        & .download:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 2px;
        }

        & .time {
            flex: none;
            min-width: 3rem;
            color: var(--muted);
            font-family: var(--font-mono);
            font-size: 0.8rem;
            text-align: center;
            font-variant-numeric: tabular-nums;
        }

        & .seek {
            flex: 1;
            min-width: 4rem;
            height: 4px;
            margin: 0 var(--space-2);
            appearance: none;
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            border-radius: var(--radius-pill);
            cursor: pointer;
        }

        & .seek:disabled {
            cursor: default;
            opacity: 0.5;
        }

        & .seek:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 4px;
        }

        & .seek::-webkit-slider-thumb {
            width: 12px;
            height: 12px;
            appearance: none;
            border: 0;
            background: var(--accent);
            border-radius: var(--radius-pill);
            box-shadow: var(--neu-raised-sm);
        }

        & .seek::-moz-range-thumb {
            width: 12px;
            height: 12px;
            border: 0;
            background: var(--accent);
            border-radius: var(--radius-pill);
            box-shadow: var(--neu-raised-sm);
        }

        & .error {
            flex: none;
            color: var(--danger);
            font-size: 0.8rem;
        }

        /* Narrow bar: the track name (already ellipsised to nothing)
           goes first, then the total-length readout — the seek bar is
           the control that must keep its width. */
        @container audio-bar (max-width: 576px) {
            & .name {
                display: none;
            }
        }

        @container audio-bar (max-width: 384px) {
            & .length {
                display: none;
            }
        }
    "##
    ))
    .expect("built-in component stylesheet must parse")
}

/// The element's `(position, duration)` right now, through its node ref.
fn read_clocks(media_ref: &NodeRef) -> Option<(Option<u64>, u64)> {
    media_ref
        .cast::<web_sys::HtmlAudioElement>()
        .map(|element| (media_position(&element), media_duration(&element)))
}

#[function_component(AudioBar)]
pub fn audio_bar(props: &AudioBarProps) -> Html {
    let style = audio_bar_style();
    let media_ref = use_node_ref();
    let playing = use_state_eq(|| false);
    let current = use_state_eq(|| 0.0f64);
    let total = use_state_eq(|| None::<f64>);
    let failed = use_state_eq(|| false);

    // One session per track (see the video player's note): the overlay
    // keys this bar by path; the path check is the un-keyed fallback.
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
        let current = current.clone();
        let total = total.clone();
        let playing = playing.clone();
        use_effect_with(props.path.clone(), move |_path| {
            failed.set(false);
            current.set(0.0);
            total.set(None);
            playing.set(false);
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
                if let Some(element) = media_ref.cast::<web_sys::HtmlAudioElement>() {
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
        let total = total.clone();
        let current = current.clone();
        Callback::from(move |_: yew::Event| {
            if let Some(element) = media_ref.cast::<web_sys::HtmlAudioElement>() {
                total.set(Some(element.duration()));
                // The opening seek, once (see `media::issue_resume_seek`).
                if issue_resume_seek(&shared, &element) {
                    current.set(element.current_time());
                }
            }
        })
    };
    let on_durationchange = {
        let media_ref = media_ref.clone();
        let total = total.clone();
        Callback::from(move |_: yew::Event| {
            if let Some(element) = media_ref.cast::<web_sys::HtmlAudioElement>() {
                total.set(Some(element.duration()));
            }
        })
    };
    let on_play = {
        let playing = playing.clone();
        // Recovery, as in the video player: a successful play clears an
        // earlier failure instead of leaving 无法播放 beside a playing bar.
        let failed = failed.clone();
        Callback::from(move |_: yew::Event| {
            playing.set(true);
            failed.set(false);
        })
    };
    let on_pause = {
        let playing = playing.clone();
        let shared = shared.clone();
        let ctx = ctx.clone();
        let clocks = clocks.clone();
        Callback::from(move |_: yew::Event| {
            playing.set(false);
            // The element has already stopped, so its clock is the position.
            let (position, duration) = clocks();
            flush_position(&shared, &ctx, position, duration, true, false);
        })
    };
    let on_ended = {
        let playing = playing.clone();
        let shared = shared.clone();
        let ctx = ctx.clone();
        let clocks = clocks.clone();
        Callback::from(move |_: yew::Event| {
            playing.set(false);
            let (_position, duration) = clocks();
            flush_finished(&shared, &ctx, duration);
        })
    };
    let on_timeupdate = {
        let media_ref = media_ref.clone();
        let shared = shared.clone();
        let ctx = ctx.clone();
        let current = current.clone();
        Callback::from(move |_: yew::Event| {
            if let Some(element) = media_ref.cast::<web_sys::HtmlAudioElement>() {
                current.set(element.current_time());
                let position = media_position(&element);
                let duration = media_duration(&element);
                // 每 10 秒: the gate turns a 4 Hz event into one request
                // per ten seconds of listening.
                flush_position(&shared, &ctx, position, duration, false, false);
            }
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
    let on_error = {
        let failed = failed.clone();
        Callback::from(move |_: yew::Event| failed.set(true))
    };

    let on_toggle = {
        let media_ref = media_ref.clone();
        let failed = failed.clone();
        Callback::from(move |_: MouseEvent| {
            let Some(element) = media_ref.cast::<web_sys::HtmlAudioElement>() else {
                return;
            };
            if element.paused() {
                // A rejected play() is a browser policy (autoplay without
                // a gesture) or a dead source; either way the bar says so
                // rather than showing a play icon on silent speakers.
                match element.play() {
                    Ok(promise) => {
                        let failed = failed.clone();
                        yew::platform::spawn_local(async move {
                            let rejected =
                                wasm_bindgen_futures::JsFuture::from(promise).await.is_err();
                            if rejected {
                                failed.set(true);
                            }
                        });
                    }
                    Err(_) => failed.set(true),
                }
            } else {
                let _ = element.pause();
            }
        })
    };

    let on_seek = {
        let media_ref = media_ref.clone();
        let shared = shared.clone();
        let total = total.clone();
        let current = current.clone();
        Callback::from(move |event: InputEvent| {
            let Some(input) = event
                .target()
                .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok())
            else {
                return;
            };
            let Ok(value) = input.value().parse::<f64>() else {
                return;
            };
            let Some(end) = *total else {
                return;
            };
            if !end.is_finite() || end <= 0.0 || !value.is_finite() {
                return;
            }
            let Some(element) = media_ref.cast::<web_sys::HtmlAudioElement>() else {
                return;
            };
            // A deliberate seek is no longer a resume, whatever the
            // element does next — and no later loadedmetadata may yank
            // the listener back to where the track opened.
            {
                let mut shared = shared.borrow_mut();
                shared.resume_issued = true;
                shared.resume_in_flight = false;
                shared.session.clear_resume();
            }
            element.set_current_time((value / 100.0) * end);
            current.set(element.current_time());
        })
    };

    let on_close_click = {
        let on_close = props.on_close.clone();
        Callback::from(move |_: MouseEvent| on_close.emit(()))
    };

    let elapsed_text = {
        let text = format_clock(Some(*current));
        if text.is_empty() {
            "0:00".to_string()
        } else {
            text
        }
    };
    let length_text = {
        let text = format_clock(*total);
        if text.is_empty() {
            "--:--".to_string()
        } else {
            text
        }
    };
    // 0–100 for the range input; an unknown duration leaves the bar empty
    // rather than lying.
    let percent = match *total {
        Some(end) if end.is_finite() && end > 0.0 => ((*current / end) * 100.0).clamp(0.0, 100.0),
        _ => 0.0,
    };
    // A native range input has no "how far along" pseudo-element, so the
    // two colours come from an inline gradient over the design tokens.
    let fill = format!(
        "background: linear-gradient(to right, var(--accent) {percent}%, var(--track) {percent}%)"
    );

    html! {
        <div class={style.get_class_name().to_string()}>
            <div class="bar">
                <audio
                    ref={media_ref}
                    src={stream_url(&props.path)}
                    preload="metadata"
                    onloadedmetadata={on_loadedmetadata}
                    ondurationchange={on_durationchange}
                    onplay={on_play}
                    onpause={on_pause}
                    onended={on_ended}
                    ontimeupdate={on_timeupdate}
                    onseeking={on_seeking}
                    onseeked={on_seeked}
                    onerror={on_error}
                />
                <span class="name" title={props.path.clone()}>{ props.name.clone() }</span>
                <button
                    class="play"
                    type="button"
                    onclick={on_toggle}
                    title={if *playing { "暂停" } else { "播放" }}
                    aria-label={if *playing { "暂停" } else { "播放" }}
                >
                    <span aria-hidden="true">{ if *playing { "⏸" } else { "▶" } }</span>
                </button>
                <span class="time elapsed">{ elapsed_text }</span>
                <input
                    class="seek"
                    type="range"
                    min="0"
                    max="100"
                    step="0.1"
                    value={percent.to_string()}
                    style={fill}
                    oninput={on_seek}
                    aria-label="播放进度"
                    disabled={total.is_none()}
                />
                <span class="time length">{ length_text }</span>
                if *failed {
                    <span class="error" role="status">{ "无法播放" }</span>
                }
                <a
                    class="download"
                    href={download_url(&props.path)}
                    download=""
                    title="下载（保留原始文件名）"
                    aria-label={format!("下载 {}", props.name)}
                >
                    { "下载" }
                </a>
                <button class="close" type="button" onclick={on_close_click} title="关闭（Esc）">
                    { "关闭" }
                </button>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_bar_reflows_by_its_own_container() {
        let css = audio_bar_style().get_style_str().to_string();
        assert!(
            css.contains("container-name: audio-bar") && css.contains("@container audio-bar"),
            "audio-bar container query missing:\n{css}"
        );
    }
}
