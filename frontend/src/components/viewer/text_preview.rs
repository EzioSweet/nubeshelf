//! 文本预览 — the body of a file, as text, in a `<pre>`.
//!
//! A port of the old Solid `TextPreview.tsx`. The bytes come from `/api/raw`
//! (`raw_text`), which caps the read at 1 MiB: a preview that streamed a
//! 2 GB log would hang the tab, so the server refuses with 413 and this
//! panel says 文件过大.
//!
//! The body is rendered as **text nodes** (Yew escapes interpolated text),
//! never markup: a `.html` file in someone's drive is untrusted content, and
//! the backend already downgrades a scriptable type to `text/plain` —
//! printing its markup literally is the matching half of that decision.
//!
//! Markdown files (and only those) additionally offer a rendered view:
//! `lib::markdown` parses the same bytes into a block/inline tree of plain
//! strings, and `render_block`/`render_inlines` below rebuild them as Yew
//! nodes — still text nodes all the way down, so rendered and raw are the
//! same safety story told two ways.
//!
//! The fetch never panics into the component: a failure becomes a rendered
//! sentence through `describe_preview_failure`. A result that arrives after
//! the path moved on (or after unmount) is discarded via the effect cleanup
//! flag, the RAII half of the keyed-resource rule.

use std::cell::Cell;
use std::rc::Rc;

use stylist::Style;
use stylist::css;
use yew::prelude::*;

use crate::api::raw_text;
use crate::lib::markdown::{Block, Inline, parse_blocks};

use super::preview::{describe_preview_failure, is_markdown_path};

#[derive(Properties, PartialEq)]
pub struct TextPreviewProps {
    /// The file to read, as a drive path.
    pub path: String,
    /// Extra class for the root element, so a host can bound this
    /// preview's height (the directory README card caps the scroll box).
    #[prop_or_default]
    pub class: String,
}

#[derive(Clone, PartialEq)]
enum Outcome {
    Loading,
    Ready(String),
    Failed(String),
}

/// Which face of the body is showing. Markdown opens rendered; every
/// other text file is raw-only and gets no toggle at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewMode {
    Rendered,
    Raw,
}

/// The rendered/raw toggle exists only once a Markdown body is on
/// screen: while loading or failed there is nothing for it to switch
/// between, and a switch that visibly flips but changes nothing is a
/// dead control.
fn show_controls(markdown: bool, ready: bool) -> bool {
    markdown && ready
}

fn default_mode(path: &str) -> PreviewMode {
    if is_markdown_path(path) {
        PreviewMode::Rendered
    } else {
        PreviewMode::Raw
    }
}

fn text_preview_style() -> Style {
    Style::new(css!(
        r##"
        /* Definite root size, same reason as PdfPreview: without it the
           `.box` percentage height resolves against an auto height and
           long bodies grow past the stage instead of scrolling. */
        width: 100%;
        height: 100%;
        min-height: 0;

        & .box {
            width: 100%;
            height: 100%;
            overflow: auto;
            overscroll-behavior: contain;
            padding: var(--space-4);
            box-sizing: border-box;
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
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            color: var(--danger);
            font-size: 0.85rem;
        }

        /* --- rendered/raw switch (Markdown only) --- */
        & .controls {
            display: inline-flex;
            gap: var(--space-1);
            padding: var(--space-1);
            margin-bottom: var(--space-3);
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
        }

        & .mode-btn,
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

        & .mode-btn:hover {
            color: var(--text);
        }

        & .mode-btn:active,
        & .mode-active:active {
            box-shadow: var(--neu-recessed-sm);
        }

        & .mode-btn:focus-visible,
        & .mode-active:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 1px;
        }

        /* --- the rendered document --- */
        & .markdown {
            color: var(--text);
            font-size: 0.92rem;
            line-height: 1.65;
            overflow-wrap: break-word;
        }

        & .markdown h1,
        & .markdown h2,
        & .markdown h3,
        & .markdown h4,
        & .markdown h5,
        & .markdown h6 {
            margin: var(--space-4) 0 var(--space-2);
            font-weight: 500;
            line-height: 1.3;
            text-wrap: balance;
        }

        & .markdown h1 { font-size: 1.5rem; }
        & .markdown h2 { font-size: 1.3rem; }
        & .markdown h3 { font-size: 1.15rem; }
        & .markdown h4,
        & .markdown h5,
        & .markdown h6 { font-size: 1rem; }

        & .markdown p {
            margin: 0 0 var(--space-3);
        }

        & .markdown ul,
        & .markdown ol {
            margin: 0 0 var(--space-3);
            padding-left: var(--space-6);
        }

        & .markdown li {
            margin-bottom: var(--space-1);
        }

        & .markdown blockquote {
            margin: 0 0 var(--space-3);
            padding: var(--space-2) var(--space-3);
            border-radius: var(--radius-sm);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            color: var(--muted);
        }

        & .markdown hr {
            margin: var(--space-4) 0;
            height: 4px;
            border: 0;
            border-radius: var(--radius-pill);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
        }

        & .markdown a {
            color: var(--accent);
            text-decoration: underline;
            text-underline-offset: 2px;
        }

        & .markdown a:hover {
            color: var(--accent-hover);
        }

        & .markdown a:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 2px;
        }

        & .md-pre {
            margin: 0 0 var(--space-3);
            padding: var(--space-3);
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-recessed);
            overflow: auto;
            font-family: var(--font-mono);
            font-size: 0.85rem;
            line-height: 1.55;
            white-space: pre;
        }

        & .md-code {
            padding: 0 var(--space-1);
            border-radius: var(--radius-sm);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            font-family: var(--font-mono);
            font-size: 0.85em;
        }
        "##
    ))
    .expect("built-in component stylesheet must parse")
}

/// Renders one inline run. Every payload reaches the DOM as a text node;
/// the only elements ever built are the formatting tags themselves.
fn render_inlines(inlines: &[Inline]) -> Vec<Html> {
    inlines
        .iter()
        .map(|inline| match inline {
            Inline::Text(s) => html! { { s.clone() } },
            Inline::Code(s) => html! { <code class="md-code">{ s.clone() }</code> },
            Inline::Emph(s) => html! { <em>{ s.clone() }</em> },
            Inline::Strong(s) => html! { <strong>{ s.clone() }</strong> },
            Inline::Link { text, url } => {
                if url.starts_with("http://") || url.starts_with("https://") {
                    html! {
                        <a href={url.clone()} target="_blank" rel="noopener noreferrer">
                            { text.clone() }
                        </a>
                    }
                } else {
                    html! { <a href={url.clone()}>{ text.clone() }</a> }
                }
            }
        })
        .collect()
}

fn render_block(block: &Block) -> Html {
    match block {
        Block::Heading(level, inlines) => {
            let body = render_inlines(inlines);
            match level {
                1 => html! { <h1>{ body }</h1> },
                2 => html! { <h2>{ body }</h2> },
                3 => html! { <h3>{ body }</h3> },
                4 => html! { <h4>{ body }</h4> },
                5 => html! { <h5>{ body }</h5> },
                _ => html! { <h6>{ body }</h6> },
            }
        }
        Block::Paragraph(inlines) => html! { <p>{ render_inlines(inlines) }</p> },
        Block::CodeBlock(source) => {
            html! { <pre class="md-pre"><code>{ source.clone() }</code></pre> }
        }
        Block::UnorderedList(items) => {
            let rendered: Vec<Html> = items
                .iter()
                .map(|item| html! { <li>{ render_inlines(item) }</li> })
                .collect();
            html! { <ul>{ rendered }</ul> }
        }
        Block::OrderedList(items) => {
            let rendered: Vec<Html> = items
                .iter()
                .map(|item| html! { <li>{ render_inlines(item) }</li> })
                .collect();
            html! { <ol>{ rendered }</ol> }
        }
        Block::Blockquote(inlines) => {
            html! { <blockquote>{ render_inlines(inlines) }</blockquote> }
        }
        Block::HorizontalRule => html! { <hr /> },
    }
}

#[function_component(TextPreview)]
pub fn text_preview(props: &TextPreviewProps) -> Html {
    let style = text_preview_style();
    let outcome = use_state_eq(|| Outcome::Loading);
    let mode = use_state_eq(|| default_mode(&props.path));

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

    // A new file starts in its own default mode: Markdown rendered, the
    // rest raw. The toggle only ever appears for Markdown, so a raw
    // default here can never strand the visitor without the switch.
    {
        let mode = mode.clone();
        use_effect_with(props.path.clone(), move |path| {
            mode.set(default_mode(path));
            || {}
        });
    }

    let markdown = is_markdown_path(&props.path);
    let controls_visible = show_controls(markdown, matches!(&*outcome, Outcome::Ready(_)));
    let choose = |next: PreviewMode| {
        let mode = mode.clone();
        Callback::from(move |_| mode.set(next))
    };
    let controls = if controls_visible {
        html! {
            <div class="controls" role="group" aria-label="预览模式">
                <button
                    type="button"
                    class={if *mode == PreviewMode::Rendered { "mode-active" } else { "mode-btn" }}
                    aria-pressed={if *mode == PreviewMode::Rendered { "true" } else { "false" }}
                    onclick={choose(PreviewMode::Rendered)}
                >
                    { "渲染视图" }
                </button>
                <button
                    type="button"
                    class={if *mode == PreviewMode::Raw { "mode-active" } else { "mode-btn" }}
                    aria-pressed={if *mode == PreviewMode::Raw { "true" } else { "false" }}
                    onclick={choose(PreviewMode::Raw)}
                >
                    { "源码视图" }
                </button>
            </div>
        }
    } else {
        Html::default()
    };

    // One branch at a time: while a new path is in flight the panel shows
    // 加载中… and never the previous file's body underneath it.
    let body = match &*outcome {
        Outcome::Loading => html! { <p class="note" role="status">{ "加载中…" }</p> },
        Outcome::Ready(body) => {
            if markdown && *mode == PreviewMode::Rendered {
                let blocks: Vec<Html> = parse_blocks(body).iter().map(render_block).collect();
                html! { <article class="markdown">{ blocks }</article> }
            } else {
                html! { <pre class="text">{ body.clone() }</pre> }
            }
        }
        Outcome::Failed(message) => {
            html! { <p class="error" role="alert">{ message.clone() }</p> }
        }
    };

    let root_class = if props.class.is_empty() {
        style.get_class_name().to_string()
    } else {
        format!("{} {}", style.get_class_name(), props.class)
    };
    html! {
        <div class={root_class}>
            <div class="box">
                { controls }
                { body }
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_toggle_only_on_ready_markdown() {
        assert!(show_controls(true, true));
        assert!(
            !show_controls(true, false),
            "no toggle while loading/failed"
        );
        assert!(!show_controls(false, true), "no toggle for plain text");
        assert!(!show_controls(false, false));
    }

    #[test]
    fn markdown_opens_rendered_other_text_opens_raw() {
        assert_eq!(default_mode("/docs/README.md"), PreviewMode::Rendered);
        assert_eq!(default_mode("/docs/guide.MARKDOWN"), PreviewMode::Rendered);
        assert_eq!(default_mode("/code/main.rs"), PreviewMode::Raw);
        assert_eq!(default_mode("/logs/app.log"), PreviewMode::Raw);
    }
}
