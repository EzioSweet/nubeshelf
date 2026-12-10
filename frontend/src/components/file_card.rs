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
//! they did not. (The full progress-reporting rules live in `state::progress`;
//! [`progress_label`] here is its display half.)
//!
//! In the row layout the bar sits inside the name column rather than as a
//! sixth grid cell: the header in `FileList` labels exactly five columns,
//! and a column nobody labelled would misalign every row against it (both
//! read the shared `--listing-row-*` geometry variables).
//!
//! The heart toggle is deliberately **not** here: the card's open control
//! is a `<button>`, and nested interactive content is invalid HTML and
//! unreachable by keyboard; the heart lives in the preview overlay's
//! header. The copy-link button, by contrast, is a **sibling** of the open
//! button inside a plain wrapper — never nested — so it stays reachable
//! by keyboard while the card surface remains one button.

use stylist::Style;
use stylist::css;
use yew::prelude::*;

use crate::api::thumb_url;
use crate::components::copy_link_button::CopyLinkButton;
use crate::components::flat_icon::{FlatIcon, icon_for_item};
use crate::components::viewer::preview::{viewer_for, wants_thumbnail};
use crate::lib::format::{format_date, format_size, kind_label};
use crate::lib::view_mode::ViewMode;
use crate::state::progress::{progress_label, progress_percent};
use crate::types::{Item, ItemKind};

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
    /// The visitor's zone, minutes east of UTC — computed once per listing
    /// render by `FileList` and handed to every card, rather than rebuilt
    /// from JS `Date` by each card on every render.
    pub east_offset: i32,
    /// What a click does — a folder navigates, a file opens a preview.
    pub on_open: Callback<Item>,
}

// `wants_thumbnail` lives in `components::viewer::preview`;
// `progress_label`/`progress_percent` are the canonical helpers in
// `state::progress` (Task 8 consolidation — one home for the arithmetic,
// so the card, the overlay caption and the players cannot drift).

fn file_card_style() -> Style {
    Style::new(css!(
        r##"
        position: relative;
        border-radius: var(--radius);
        background: var(--bg);
        color: var(--text);
        transition: box-shadow 200ms ease-out, transform 200ms ease-out;

        &:hover {
            box-shadow: var(--neu-raised-sm);
        }

        /* --- grid tile --- */
        &.tile {
            padding: var(--space-3);
            box-shadow: var(--neu-raised);
        }

        &.tile:hover {
            transform: translateY(-2px);
        }

        /* The global sheet kills the transition; the displacement itself
           must also go, or hover still jumps for reduced-motion visitors. */
        @media (prefers-reduced-motion: reduce) {
            &.tile:hover {
                transform: none;
            }
        }

        &.tile .open {
            display: flex;
            flex-direction: column;
            gap: var(--space-1);
            width: 100%;
            height: 100%;
        }

        &.tile .copy-link {
            position: absolute;
            top: var(--space-2);
            right: var(--space-2);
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

        /* --- list row ---
           The wrapper owns the shared six-column grid (the header in
           FileList reads the same variables); the open button spans the
           first five columns with the same track list spelled out — the
           first five tracks of `--listing-row-columns`, kept in sync by
           hand because `subgrid` breaks stylist's stylesheet handling
           (the wasm suite renders empty after the first card) — and the
           copy button takes the sixth. */
        &.row {
            /* A row is exactly as wide as the listing it sits in, so the
               row itself is the query container for its columns: where
               the row goes, its header (the `listing` container in
               `FileList`, same thresholds) goes with it. Only the row
               layout is a container — a grid tile's width says nothing
               about the listing, and size containment there would be
               pure cost. */
            container-type: inline-size;
            container-name: file-row;
            display: grid;
            grid-template-columns: var(--listing-row-columns);
            align-items: center;
            gap: var(--listing-row-gap);
            padding: var(--listing-row-padding);
            border-radius: var(--radius-sm);
        }

        &.row:hover {
            box-shadow: var(--neu-recessed-sm);
        }

        &.row .open {
            grid-column: 1 / 6;
            display: grid;
            grid-template-columns: 1.5rem minmax(0, 1fr) 4rem 6rem 10rem;
            align-items: center;
            gap: var(--listing-row-gap);
        }

        &.row .copy-link {
            grid-column: 6;
            justify-self: end;
        }

        /*
         * The name column's cell. It holds the name and, for a media item with a
         * saved position, the progress line under it — which is why it is a cell
         * of its own rather than the name span: the row's grid has exactly the
         * columns the shared geometry defines.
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

        /* Narrow row: drop columns the way the search rows do — date
           (10rem) first, then kind (4rem) — and shorten the open
           button's five tracks by exactly the dropped tracks, so the
           copy button's column and every remaining value stay where the
           header says they are. The wrapper's own track list is NOT
           shortened here: this element is the `file-row` container, and
           a container query never styles the container itself — the
           wrapper reads `--listing-row-columns`, which `FileList`'s
           `listing` container shortens on `.list` at the same two
           thresholds (this block's `.open` rules are descendants, so
           they do apply). Keep the thresholds in step verbatim. */
        @container file-row (max-width: 640px) {
            &.row .open {
                grid-column: 1 / 5;
                grid-template-columns: 1.5rem minmax(0, 1fr) 4rem 6rem;
            }

            &.row .copy-link {
                grid-column: 5;
            }

            & .row-date {
                display: none;
            }
        }

        @container file-row (max-width: 480px) {
            &.row .open {
                grid-column: 1 / 4;
                grid-template-columns: 1.5rem minmax(0, 1fr) 6rem;
            }

            &.row .copy-link {
                grid-column: 4;
            }

            & .row-kind {
                display: none;
            }
        }

        /* --- the open button itself --- */
        & .open {
            appearance: none;
            border: 0;
            background: transparent;
            color: inherit;
            font-family: inherit;
            text-align: left;
            cursor: pointer;
            padding: 0;
            min-width: 0;
        }

        & .open:active {
            box-shadow: var(--neu-recessed-sm);
            border-radius: inherit;
        }

        & .open:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: -2px;
        }

        /* --- progress --- */
        & .progress {
            display: flex;
            align-items: center;
            gap: var(--space-2);
            color: var(--muted);
            font-size: 0.7rem;
        }

        /* The unfilled part sits recessed, the filled part keeps the accent
           fill. `max-width` matters in the list layout, where the name
           column can be a thousand pixels wide and a track that long reads
           as a layout bug. */
        & .track {
            display: block;
            flex: 1;
            min-width: 2rem;
            max-width: 16rem;
            height: 3px;
            border-radius: var(--radius-pill);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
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

    // A new item at this position is a new attempt: the previous item's
    // failed thumbnail must not stick to it. (`FileList` also keys cards by
    // path, so this covers any un-keyed reuse.)
    {
        let thumb_failed = thumb_failed.clone();
        use_effect_with(props.path.clone(), move |_| {
            thumb_failed.set(false);
            || {}
        });
    }

    let size = format_size(props.item.size);
    let modified = format_date(props.item.modified.as_deref(), props.east_offset);
    let watched = progress_label(props.item.progress);

    let icon = if wants_thumbnail(props.item.kind) && !*thumb_failed {
        let on_error = {
            let thumb_failed = thumb_failed.clone();
            Callback::from(move |_: yew::Event| thumb_failed.set(true))
        };
        html! {
            <img class="thumb" src={thumb_url(&props.path)} alt="" loading="lazy"
                width="32" height="32" onerror={on_error} />
        }
    } else {
        html! {
            <span class="icon" aria-hidden="true">
                <FlatIcon kind={icon_for_item(&props.item)} />
            </span>
        }
    };

    let progress_line = if watched.is_empty() {
        Html::default()
    } else {
        let percent = progress_percent(props.item.progress);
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

    // Files (never folders — a folder has no download address) get a
    // copy-link sibling after the open button, in that DOM order: the
    // open control stays the card's first interactive element.
    let copy_button = if props.item.kind == ItemKind::Folder {
        Html::default()
    } else {
        html! {
            <CopyLinkButton
                class="copy-link"
                path={props.path.clone()}
                name={props.item.name.clone()}
            />
        }
    };

    // Files with no viewer (archives, unknown suffixes) download on
    // click rather than previewing — the tooltip says so up front.
    let button_title = if viewer_for(&props.item).is_none() && props.item.kind != ItemKind::Folder {
        format!("下载 {}", props.item.name)
    } else {
        props.item.name.clone()
    };

    html! {
        <div class={format!("{} {layout_class}", style.get_class_name())}>
            <button
                type="button"
                class="open"
                title={button_title}
                onclick={on_open}
            >
                { icon }
                { body }
            </button>
            { copy_button }
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{ItemKind, Progress};

    #[test]
    fn progress_label_honest_cases() {
        assert_eq!(progress_label(None), "");
        assert_eq!(
            progress_label(Some(Progress {
                position_ms: 0,
                duration_ms: 0
            })),
            ""
        );
        assert_eq!(
            progress_label(Some(Progress {
                position_ms: 42,
                duration_ms: 100
            })),
            "已看 42%"
        );
        assert_eq!(
            progress_percent(Some(Progress {
                position_ms: 150,
                duration_ms: 100
            })),
            100
        );
    }

    #[test]
    fn list_row_reflows_by_its_own_container() {
        let css = file_card_style().get_style_str().to_string();
        assert!(
            css.contains("container-name: file-row") && css.contains("@container file-row"),
            "file-row container query missing:\n{css}"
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
