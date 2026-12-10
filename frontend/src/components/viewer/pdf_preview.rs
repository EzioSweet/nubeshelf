//! PDF 内嵌预览 — an `<iframe>` on `/api/preview`.
//!
//! A port of the old Solid `PdfPreview.tsx`. `/api/preview` and not
//! `/api/stream`, and that choice is load-bearing: the preview endpoint is
//! always proxied, forces `Content-Disposition: inline`, and sets the
//! content type from the file's extension. A redirect hands Microsoft's
//! headers to the browser instead, and those are `attachment` with a
//! generic type — which downloads the file rather than showing it.
//!
//! The frame is deliberately unsandboxed: browsers implement a sandboxed
//! response by disallowing plugin content, so a `sandbox` CSP on a PDF
//! stops Chrome's own viewer from painting it. There is no load-failure
//! signal here: an `<iframe>` gives the parent no error event, so a locked
//! or missing file shows whatever the browser paints for the error
//! response — and nobody should add a spinner that can never turn red.

use stylist::Style;
use stylist::css;
use yew::prelude::*;

use crate::api::preview_url;

#[derive(Properties, PartialEq)]
pub struct PdfPreviewProps {
    /// The document to show, as a drive path.
    pub path: String,
}

fn pdf_preview_style() -> Style {
    Style::new(css!(
        r##"
        /* The root must be definite-sized: the `.box`/`.frame` percentage
           chain against an auto-sized flex item collapses to the iframe's
           intrinsic 300×150, leaving the stage's margins showing on the
           sides. */
        width: 100%;
        height: 100%;
        min-height: 0;

        & .box {
            width: 100%;
            height: 100%;
            min-height: 0;
            overscroll-behavior: contain;
        }

        & .frame {
            display: block;
            width: 100%;
            height: 100%;
            border: 0;
            background: var(--bg);
        }
    "##
    ))
    .expect("built-in component stylesheet must parse")
}

#[function_component(PdfPreview)]
pub fn pdf_preview(props: &PdfPreviewProps) -> Html {
    let style = pdf_preview_style();
    html! {
        <div class={style.get_class_name().to_string()}>
            <div class="box">
                <iframe class="frame" src={preview_url(&props.path)} title={props.path.clone()} />
            </div>
        </div>
    }
}
