//! One entry of a directory, as a tile (grid) or a row (list).
//!
//! A port of the old Solid `FileCard.tsx`. A button rather than a link: the
//! action is "open this item", which for a file is a preview overlay rather
//! than a URL a drive path could fill. Keyboard access comes free with the
//! element. The card does not decide what a click means — it knows `kind`
//! only to pick an icon, and the caller (`BrowserView`) owns navigation.
//!
//! ### The thumbnail
//!
//! An image or video entry gets `<img src="/api/thumb?path=…">` in place of
//! its emoji icon. The endpoint 302s to a presigned thumbnail and 404s when
//! the drive has none, so an `onerror` handler falls back to the icon the
//! card would have shown — `loading="lazy"` keeps a folder of a thousand
//! pictures from issuing a thousand requests up front.
//!
//! ### The progress line
//!
//! A media item whose listing row carries a saved position gets a bar and
//! `已看 xx%`. [`progress_label`] returns `""` for anything that has no honest
//! percentage (no saved row, or a duration of zero — a live stream), and both
//! layouts skip the line on the same condition: a card either has a real bar
//! or has no bar at all, never a 0% one claiming someone started something
//! they did not. (The full progress-reporting rules live with the media task;
//! the two pure helpers here are the display half of `stores/progress.ts`.)
//!
//! In the row layout the bar sits inside the name column rather than as a
//! sixth grid cell: the header in `FileList` labels exactly five columns,
//! and a column nobody labelled would misalign every row against it (both
//! read the shared `--listing-row-*` geometry variables).
//!
//! The heart toggle and the download link are deliberately **not** here: the
//! card is a `<button>`, and nested interactive content is invalid HTML and
//! unreachable by keyboard. Both live in the preview overlay's header.

use stylist::css;
use stylist::Style;
use yew::prelude::*;

use crate::api::thumb_url;
use crate::lib::format::{format_date, format_size, kind_icon, kind_label};
use crate::lib::view_mode::ViewMode;
use crate::types::{Item, ItemKind, Progress};

#[derive(Properties, PartialEq)]
pub struct FileCardProps {
    pub item: Item,
    /// The entry's drive path, i.e. the directory it was listed in plus its
    /// own name. Needed for one thing: `/api/thumb` is keyed by path, not by
    /// id, precisely so the folder-lock check applies to a thumbnail the
    /// same way it applies to the file.
    pub path: String,
    /// Grid draws a tile, list draws a row. Same data, same click, different shape.
    pub mode: ViewMode,
    /// What a click does — a folder navigates, a file opens a preview.
    pub on_open: Callback<Item>,
}

/// Whether this entry should ask `/api/thumb` for a card thumbnail: only
/// images and videos (the old `preview.ts` rule the view task revisits).
fn wants_thumbnail(kind: ItemKind) -> bool {
    matches!(kind, ItemKind::Image | ItemKind::Video)
}

/// The share of the file watched, 0–100, clamped. An unknown duration (0)
/// is 0: the only number a bar can draw without lying.
fn progress_percent(progress: &Progress) -> u32 {
    if progress.duration_ms == 0 {
        return 0;
    }
    let percent = (progress.position_ms as f64 / progress.duration_ms as f64 * 100.0).round();
    percent.clamp(0.0, 100.0) as u32
}

/// `已看 42%`, or `""` when there is nothing honest to say: no saved row, or
/// a zero duration (a live stream the drive stores rather than deletes).
fn progress_label(progress: Option<&Progress>) -> String {
    match progress {
        Some(progress) if progress.duration_ms > 0 => {
            format!("已看 {}%", progress_percent(progress))
        }
        _ => String::new(),
    }
}

/// The visitor's own zone, minutes east of UTC — the component layer's half
/// of `format_date` (JS `Date.getTimezoneOffset` counts west, hence the sign).
fn east_offset_minutes() -> i32 {
    #[cfg(target_arch = "wasm32")]
    {
        -(js_sys::Date::new_0().get_timezone_offset() as i32)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        0
    }
}

fn file_card_style() -> Style {
    Style::new(css!(
        r##"
        appearance: none;
        border: 1px solid var(--hairline);
        background: var(--surface);
        color: var(--text);
        font-family: inherit;
        text-align: left;
        cursor: pointer;

        &:hover {
            border-color: var(--border);
            background: var(--surface-hover);
        }

        &:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 1px;
        }

        /* --- grid tile --- */
        &.tile {
            display: flex;
            flex-direction: column;
            gap: var(--space-1);
            padding: var(--space-3);
            border-radius: var(--radius);
        }

        & .tile-body {
            overflow: hidden;
            color: var(--text);
            font-size: 0.9rem;
            line-height: 1.35;
            /* Two lines, then an ellipsis: a long file name must not push the meta line out of the tile. */
            display: -webkit-box;
            -webkit-line-clamp: 2;
            -webkit-box-orient: vertical;
            word-break: break-all;
        }

        & .tile-meta {
            overflow: hidden;
            color: var(--muted);
            font-size: 0.75rem;
            white-space: nowrap;
            text-overflow: ellipsis;
        }

        /* --- list row --- */
        &.row {
            display: grid;
            /* Shared listing geometry: the header in FileList reads the same variables. */
            grid-template-columns: var(--listing-row-columns);
            align-items: center;
            gap: var(--listing-row-gap);
            padding: var(--listing-row-padding);
            border-radius: var(--radius-sm);
        }

        /*
         * The name column's cell. It holds the name and, for a media item with a
         * saved position, the progress line under it — which is why it is a cell
         * of its own rather than the name span: the row's grid has exactly the
         * five columns the shared geometry defines.
         */
        & .row-name-cell {
            display: flex;
            min-width: 0;
            flex-direction: column;
            gap: 2px;
        }

        & .row-name {
            overflow: hidden;
            font-size: 0.9rem;
            white-space: nowrap;
            text-overflow: ellipsis;
        }

        & .row-kind,
        & .row-size,
        & .row-date {
            color: var(--muted);
            font-size: 0.8rem;
            white-space: nowrap;
        }

        & .row-size,
        & .row-date {
            text-align: right;
            font-variant-numeric: tabular-nums;
        }

        /* --- progress --- */
        & .progress {
            display: flex;
            align-items: center;
            gap: var(--space-2);
            color: var(--muted);
            font-size: 0.7rem;
        }

        /* The unfilled part is --track, the filled part --accent. `max-width`
           matters in the list layout, where the name column can be a thousand
           pixels wide and a track that long reads as a layout bug. */
        & .track {
            display: block;
            flex: 1;
            min-width: 2rem;
            max-width: 16rem;
            height: 3px;
            border-radius: var(--radius-pill);
            background: var(--track);
            overflow: hidden;
        }

        & .fill {
            display: block;
            height: 100%;
            border-radius: inherit;
            background: var(--accent);
        }

        & .watched {
            flex: none;
            color: var(--text-faint);
            font-variant-numeric: tabular-nums;
            white-space: nowrap;
        }

        /* --- shared --- */
        & .icon {
            font-size: 1.4rem;
            line-height: 1;
            text-align: center;
        }

        &.tile .icon {
            font-size: 2rem;
        }

        /*
         * A card thumbnail. Fixed square in both layouts, so a row keeps the
         * geometry the emoji icon had and a grid tile does not stretch to the
         * aspect ratio of whatever the drive returned. `object-fit: cover`
         * crops rather than squashes. The empty `alt` makes the thumbnail
         * decorative — the file name next to it is the accessible content.
         */
        & .thumb {
            display: block;
            width: 2rem;
            height: 2rem;
            flex: none;
            object-fit: cover;
            border-radius: var(--radius-sm);
        }

        &.tile .thumb {
            width: 3rem;
            height: 3rem;
        }
        "##
    ))
    .expect("built-in component stylesheet must parse")
}

#[function_component(FileCard)]
pub fn file_card(props: &FileCardProps) -> Html {
    let style = file_card_style();
    let thumb_failed = use_state_eq(|| false);
    let offset = east_offset_minutes();

    let size = format_size(props.item.size);
    let modified = format_date(props.item.modified.as_deref(), offset);
    let watched = progress_label(props.item.progress.as_ref());

    let icon = if wants_thumbnail(props.item.kind) && !*thumb_failed {
        let on_error = {
            let thumb_failed = thumb_failed.clone();
            Callback::from(move |_: yew::Event| thumb_failed.set(true))
        };
        html! {
            <img class="thumb" src={thumb_url(&props.path)} alt="" loading="lazy"
                onerror={on_error} />
        }
    } else {
        html! {
            <span class="icon" aria-hidden="true">{ kind_icon(props.item.kind) }</span>
        }
    };

    let progress_line = if watched.is_empty() {
        Html::default()
    } else {
        let percent = props
            .item
            .progress
            .as_ref()
            .map(progress_percent)
            .unwrap_or(0);
        html! {
            <span class="progress">
                <span class="track" aria-hidden="true">
                    <span class="fill" style={format!("width: {percent}%")} />
                </span>
                <span class="watched">{ watched.clone() }</span>
            </span>
        }
    };

    let on_open = {
        let on_open = props.on_open.clone();
        let item = props.item.clone();
        Callback::from(move |_| on_open.emit(item.clone()))
    };

    let (layout_class, body) = match props.mode {
        ViewMode::Grid => {
            let mut meta: Vec<String> = Vec::new();
            if !size.is_empty() {
                meta.push(size.clone());
            }
            if !modified.is_empty() {
                meta.push(modified.clone());
            }
            let meta = if meta.is_empty() {
                kind_label(props.item.kind).to_string()
            } else {
                meta.join(" · ")
            };
            (
                "tile",
                html! {
                    <>
                        <span class="tile-body">{ props.item.name.clone() }</span>
                        <span class="tile-meta">{ meta }</span>
                        { progress_line }
                    </>
                },
            )
        }
        ViewMode::List => (
            "row",
            html! {
                <>
                    <span class="row-name-cell">
                        <span class="row-name">{ props.item.name.clone() }</span>
                        { progress_line }
                    </span>
                    <span class="row-kind">{ kind_label(props.item.kind) }</span>
                    <span class="row-size">{ if size.is_empty() { "—" } else { &size } }</span>
                    <span class="row-date">{ if modified.is_empty() { "—" } else { &modified } }</span>
                </>
            },
        ),
    };

    html! {
        <button
            type="button"
            class={format!("{} {layout_class}", style.get_class_name())}
            title={props.item.name.clone()}
            onclick={on_open}
        >
            { icon }
            { body }
        </button>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_label_honest_cases() {
        assert_eq!(progress_label(None), "");
        assert_eq!(
            progress_label(Some(&Progress {
                position_ms: 0,
                duration_ms: 0
            })),
            ""
        );
        assert_eq!(
            progress_label(Some(&Progress {
                position_ms: 42,
                duration_ms: 100
            })),
            "已看 42%"
        );
        assert_eq!(
            progress_percent(&Progress {
                position_ms: 150,
                duration_ms: 100
            }),
            100
        );
    }

    #[test]
    fn thumbnail_only_for_image_and_video() {
        assert!(wants_thumbnail(ItemKind::Image));
        assert!(wants_thumbnail(ItemKind::Video));
        assert!(!wants_thumbnail(ItemKind::Folder));
        assert!(!wants_thumbnail(ItemKind::Audio));
        assert!(!wants_thumbnail(ItemKind::File));
    }
}
