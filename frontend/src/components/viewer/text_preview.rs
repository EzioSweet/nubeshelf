//! 文本预览 — the body of a file, as text, in a `<pre>`.
//!
//! A port of the old Solid `TextPreview.tsx`. The bytes come from `/api/raw`
//! (`raw_text`), which caps the read at 1 MiB: a preview that streamed a
//! 2 GB log would hang the tab, so the server refuses with 413 and this
//! panel says 文件过大.
//!
//! The body is rendered as a **text node** (Yew escapes interpolated text),
//! never markup: a `.html` file in someone's drive is untrusted content, and
//! the backend already downgrades a scriptable type to `text/plain` —
//! printing its markup literally is the matching half of that decision.
//!
//! The fetch never panics into the component: a failure becomes a rendered
//! sentence through `describe_preview_failure`. A result that arrives after
//! the path moved on (or after unmount) is discarded via the effect cleanup
//! flag, the RAII half of the keyed-resource rule.

use std::cell::Cell;
use std::rc::Rc;

use stylist::css;
use stylist::Style;
use yew::prelude::*;

use crate::api::raw_text;

use super::preview::describe_preview_failure;

#[derive(Properties, PartialEq)]
pub struct TextPreviewProps {
    /// The file to read, as a drive path.
    pub path: String,
}

#[derive(Clone, PartialEq)]
enum Outcome {
    Loading,
    Ready(String),
    Failed(String),
}

fn text_preview_style() -> Style {
    Style::new(css!(
        r##"
        & .box {
            width: 100%;
            height: 100%;
            overflow: auto;
            padding: var(--space-4);
        }

        & .text {
            margin: 0;
            color: var(--text);
            font-family: var(--font-mono);
            font-size: 0.85rem;
            line-height: 1.6;
            white-space: pre-wrap;
            overflow-wrap: break-word;
        }

        & .note {
            margin: 0;
            color: var(--muted);
            font-size: 0.9rem;
        }

        & .error {
            margin: 0;
            padding: var(--space-3);
            border: 1px solid var(--danger);
            border-radius: var(--radius);
            background: var(--danger-soft);
            color: var(--danger);
            font-size: 0.85rem;
        }
        "##
    ))
    .expect("built-in component stylesheet must parse")
}

#[function_component(TextPreview)]
pub fn text_preview(props: &TextPreviewProps) -> Html {
    let style = text_preview_style();
    let outcome = use_state_eq(|| Outcome::Loading);

    {
        let outcome = outcome.clone();
        use_effect_with(props.path.clone(), move |path| {
            let cancelled = Rc::new(Cell::new(false));
            let fetch_flag = cancelled.clone();
            let outcome = outcome.clone();
            outcome.set(Outcome::Loading);
            let path = (*path).clone();
            yew::platform::spawn_local(async move {
                let next = match raw_text(&path).await {
                    Ok(body) => Outcome::Ready(body),
                    Err(error) => Outcome::Failed(describe_preview_failure(&error)),
                };
                if !fetch_flag.get() {
                    outcome.set(next);
                }
            });
            move || cancelled.set(true)
        });
    }

    // One branch at a time: while a new path is in flight the panel shows
    // 加载中… and never the previous file's body underneath it.
    let body = match &*outcome {
        Outcome::Loading => html! { <p class="note">{ "加载中…" }</p> },
        Outcome::Ready(body) => html! { <pre class="text">{ body.clone() }</pre> },
        Outcome::Failed(message) => {
            html! { <p class="error" role="alert">{ message.clone() }</p> }
        }
    };

    html! {
        <div class={style.get_class_name().to_string()}>
            <div class="box">
                { body }
            </div>
        </div>
    }
}
