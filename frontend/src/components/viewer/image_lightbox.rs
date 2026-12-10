//! 图片灯箱 — one image, centred, with the arrows that page through the
//! directory.
//!
//! A port of the old Solid `ImageLightbox.tsx`. The picture comes from
//! `/api/stream` (`stream_url`, as the old lightbox used): in the default
//! `redirect` mode the browser fetches it straight from Microsoft's CDN,
//! and in `proxy` mode the server relays the bytes. `/api/preview` is
//! deliberately NOT used here — it downgrades `image/svg+xml` to
//! `text/plain` + nosniff, so a listing-tagged SVG could never render as
//! a picture (and it always proxies). It stays the PDF iframe's endpoint.
//! The
//! arrows are the shell's business: this component is handed `on_prev` /
//! `on_next` and knows nothing about the listing, so the sequence rule
//! (`next_image`) lives in one place and the same buttons serve the keyboard.
//!
//! A failed load is stated as a fact rather than left as a broken-image
//! icon: an `<img>` cannot read the response body, so the copy says what the
//! visitor can act on (close and retry) instead of inventing a cause.

use stylist::Style;
use stylist::css;
use yew::prelude::*;

use crate::api::stream_url;
use crate::lib::path::display_name;

#[derive(Properties, PartialEq)]
pub struct ImageLightboxProps {
    /// The image to show, as a drive path.
    pub path: String,
    /// Steps to the previous image; `None` when there is nowhere to go (the
    /// shell omits it for a single-image directory, where a step would land
    /// back where it started).
    #[prop_or_default]
    pub on_prev: Option<Callback<()>>,
    #[prop_or_default]
    pub on_next: Option<Callback<()>>,
}

fn image_lightbox_style() -> Style {
    Style::new(css!(
        r##"
        & .box {
            position: relative;
            display: flex;
            max-width: 100%;
            max-height: 100%;
            align-items: center;
            justify-content: center;
        }

        & .image {
            max-width: 100%;
            max-height: 100%;
            min-height: 0;
            object-fit: contain;
            border-radius: var(--radius-sm);
            box-shadow: var(--neu-raised-sm);
        }

        & .arrow {
            position: absolute;
            top: 50%;
            display: flex;
            width: 2.5rem;
            height: 2.5rem;
            align-items: center;
            justify-content: center;
            padding: 0;
            border: 0;
            border-radius: var(--radius-pill);
            background: var(--bg);
            box-shadow: var(--neu-raised-sm);
            color: var(--text);
            font-size: 1.5rem;
            line-height: 1;
            cursor: pointer;
            transform: translateY(-50%);
            transition: box-shadow 200ms ease-out, color 200ms ease-out;
        }

        & .arrow:hover {
            box-shadow: var(--neu-raised-xs);
            color: var(--accent);
        }

        & .arrow:active {
            box-shadow: var(--neu-recessed-sm);
        }

        & .arrow:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 2px;
        }

        & .prev {
            left: var(--space-3);
        }

        & .next {
            right: var(--space-3);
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

#[function_component(ImageLightbox)]
pub fn image_lightbox(props: &ImageLightboxProps) -> Html {
    let style = image_lightbox_style();
    let failed = use_state_eq(|| false);

    // A new path is a new attempt: the old failure must not stick.
    {
        let failed = failed.clone();
        use_effect_with(props.path.clone(), move |_path| {
            failed.set(false);
            || {}
        });
    }

    let on_error = {
        let failed = failed.clone();
        Callback::from(move |_: yew::Event| failed.set(true))
    };

    let picture = if *failed {
        html! { <p class="error" role="status">{ "图片无法加载，可能是目录已加锁或文件已删除。" }</p> }
    } else {
        html! {
            <img class="image" src={stream_url(&props.path)} alt={display_name(&props.path).to_string()} onerror={on_error} />
        }
    };

    let prev = match &props.on_prev {
        Some(on_prev) => {
            let on_prev = on_prev.clone();
            let onclick = Callback::from(move |_| on_prev.emit(()));
            html! {
                <button class="arrow prev" type="button" {onclick} title="上一张（←）" aria-label="上一张">
                    <span aria-hidden="true">{ "‹" }</span>
                </button>
            }
        }
        None => Html::default(),
    };
    let next = match &props.on_next {
        Some(on_next) => {
            let on_next = on_next.clone();
            let onclick = Callback::from(move |_| on_next.emit(()));
            html! {
                <button class="arrow next" type="button" {onclick} title="下一张（→）" aria-label="下一张">
                    <span aria-hidden="true">{ "›" }</span>
                </button>
            }
        }
        None => Html::default(),
    };

    html! {
        <div class={style.get_class_name().to_string()}>
            <div class="box">
                { picture }
                { prev }
                { next }
            </div>
        </div>
    }
}
