//! The listing itself: a grid of tiles or a table of rows, plus the empty
//! state and the 2000-item truncation notice.
//!
//! A port of the old Solid `FileList.tsx` (with `BrowserView`'s truncation
//! banner folded in as the `truncated` prop: it announces the same listing
//! the cards below it show, and one component owning both keeps the notice
//! impossible to show over a directory it does not describe). The two
//! layouts are one component because the data, the click and the empty
//! message are identical and only the container differs. The list header
//! lives here too, since its columns only mean something next to the rows
//! they label; header and rows read the same `--listing-row-*` geometry
//! variables, so the labels cannot drift away from the values they label.
//!
//! "Empty" is stated as a fact about *this* directory, never as an error: an
//! empty folder is a normal thing to find. Loading and failure are
//! `BrowserView`'s to render, and neither reaches this component.

use stylist::Style;
use stylist::css;
use yew::prelude::*;

use crate::components::file_card::FileCard;
use crate::lib::format::east_offset_minutes;
use crate::lib::path::child_path;
use crate::lib::sort::{SortBy, SortDir};
use crate::lib::view_mode::ViewMode;
use crate::types::Item;

#[derive(Properties, PartialEq)]
pub struct FileListProps {
    /// Already sorted by the store; the list never re-orders on its own.
    pub items: Vec<Item>,
    /// The directory the items came from — each card's path is this plus the entry's own name.
    pub dir: String,
    pub mode: ViewMode,
    /// The server hit its 2000-item cap; the listing is a prefix of the directory.
    #[prop_or_default]
    pub truncated: bool,
    pub on_open: Callback<Item>,
    /// The active sort key, shown by the arrow on its header button.
    pub sort_by: SortBy,
    /// The active direction, shown by that arrow (`↑` asc, `↓` desc).
    pub sort_dir: SortDir,
    /// A sortable header was clicked; the caller decides the new sort
    /// (toggle vs. the new key's default direction) and re-orders.
    pub on_sort: Callback<SortBy>,
}

/// The list layout's column labels, one per column of the shared row
/// geometry — the icon column comes first and has no label. The third field
/// is the column's sort key: `Some` renders a clickable header button,
/// `None` a plain label (类型/操作 have no sort key).
const HEADINGS: [(&str, bool, Option<SortBy>); 5] = [
    ("名称", false, Some(SortBy::Name)),
    ("类型", false, None),
    ("大小", true, Some(SortBy::Size)),
    ("修改时间", true, Some(SortBy::Modified)),
    ("操作", true, None),
];

fn file_list_style() -> Style {
    Style::new(css!(
        r##"
        /* Named container for the list header: at narrow listing widths
           the header drops the same columns the rows drop (see the
           `file-row` container in `FileCard`, whose thresholds must stay
           in step with the two below — header and rows are two views of
           one geometry, and a header naming a column its rows dropped
           would misalign every label). */
        container-type: inline-size;
        container-name: listing;

        /* --- the 2000-item cap --- */
        & .banner {
            margin: 0 0 var(--space-3);
            padding: var(--space-2) var(--space-3);
            border-radius: var(--radius-sm);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            color: var(--warning);
            font-size: 0.85rem;
        }

        /* --- grid layout ---
           `auto-fill` with a fluid track: the tiles reflow from one column on
           a phone to as many as fit, with no breakpoint of their own. */
        & .grid {
            display: grid;
            grid-template-columns: repeat(auto-fill, minmax(9.5rem, 1fr));
            gap: var(--space-3);
        }

        /* --- list layout --- */
        & .list {
            display: flex;
            flex-direction: column;
            gap: 1px;
            padding: var(--space-3);
            border-radius: var(--radius-lg);
            background: var(--bg);
            box-shadow: var(--neu-raised);
        }

        /* The header labels the rows' columns, so it shares their geometry. */
        & .head {
            display: grid;
            grid-template-columns: var(--listing-row-columns);
            gap: var(--listing-row-gap);
            padding: var(--listing-row-padding);
            color: var(--text-faint);
            font-size: 0.75rem;
        }

        & .right {
            text-align: right;
        }

        /* Sortable headings are buttons that look like the labels around
           them: no box of their own, the header's faint colour inherited,
           and the cell's own alignment (start for 名称, end for the
           right-aligned columns) so the label stays over its values. */
        & .head-sort {
            justify-self: start;
            padding: 0;
            border: 0;
            background: transparent;
            color: inherit;
            font: inherit;
            text-align: left;
            cursor: pointer;
        }

        & .head-sort.right {
            justify-self: end;
            text-align: right;
        }

        & .head-sort:hover {
            color: var(--text);
        }

        & .head-sort:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 1px;
        }

        /* --- empty --- */
        & .empty {
            margin: 0;
            padding: var(--space-6);
            border-radius: var(--radius-lg);
            background: var(--bg);
            box-shadow: var(--neu-raised);
            color: var(--muted);
            text-align: center;
        }

        /* Narrow listing: the date column (the widest secondary, 10rem)
           goes first, then the type column — the name keeps the room.
           The track list loses exactly the dropped tracks, so the
           remaining labels stay over their values. The list itself is
           shortened through the shared `--listing-row-columns` variable
           rather than a second track list here: the header above and
           every row in `FileCard` read that variable, so one override
           on `.list` (a descendant of this container — a container
           never styles itself) moves both, and the variable's consumers
           cannot drift from the header that labels them. */
        @container listing (max-width: 640px) {
            & .list {
                --listing-row-columns: 1.5rem minmax(0, 1fr) 4rem 6rem 2.5rem;
            }

            & .col-date {
                display: none;
            }
        }

        @container listing (max-width: 480px) {
            & .list {
                --listing-row-columns: 1.5rem minmax(0, 1fr) 6rem 2.5rem;
            }

            & .col-kind {
                display: none;
            }
        }
        "##
    ))
    .expect("built-in component stylesheet must parse")
}

#[function_component(FileList)]
pub fn file_list(props: &FileListProps) -> Html {
    let style = file_list_style();
    let banner = if props.truncated {
        html! { <p class="banner" role="status">{ "仅显示前 2000\u{00a0}项" }</p> }
    } else {
        Html::default()
    };

    // The visitor's zone, once for the whole listing — every card formats
    // its date with this same value instead of rebuilding it per render.
    let east_offset = east_offset_minutes();

    let body = if props.items.is_empty() {
        html! { <p class="empty">{ "此目录为空" }</p> }
    } else {
        let cards: Vec<Html> = props
            .items
            .iter()
            .map(|item| {
                let path = child_path(&props.dir, &item.name);
                html! {
                    <FileCard
                        key={path.clone()}
                        item={item.clone()}
                        path={path.clone()}
                        east_offset={east_offset}
                        mode={props.mode}
                        on_open={props.on_open.clone()}
                    />
                }
            })
            .collect();

        match props.mode {
            ViewMode::Grid => {
                html! { <div class="grid">{ cards }</div> }
            }
            ViewMode::List => {
                let headings: Vec<Html> = HEADINGS
                    .iter()
                    .map(|(label, right, by)| match by {
                        Some(by) => {
                            let by = *by;
                            let active = by == props.sort_by;
                            let (arrow, aria) = if active {
                                match props.sort_dir {
                                    SortDir::Asc => {
                                        ("↑", format!("按{label}排序，当前升序，点击改为降序"))
                                    }
                                    SortDir::Desc => {
                                        ("↓", format!("按{label}排序，当前降序，点击改为升序"))
                                    }
                                }
                            } else {
                                ("", format!("按{label}排序"))
                            };
                            let on_sort = props.on_sort.clone();
                            let onclick = Callback::from(move |_| on_sort.emit(by));
                            // The `col-*` class is the cell's column name:
                            // the container queries above drop whole
                            // columns by it (`.col-date`, then `.col-kind`
                            // for the plain label below).
                            let col = match by {
                                SortBy::Name => "col-name",
                                SortBy::Size => "col-size",
                                SortBy::Modified => "col-date",
                            };
                            let class = if *right {
                                format!("head-sort right {col}")
                            } else {
                                format!("head-sort {col}")
                            };
                            let arrow = if active {
                                html! {
                                    <span aria-hidden="true">{ " " }{ arrow }</span>
                                }
                            } else {
                                Html::default()
                            };
                            html! {
                                <button
                                    type="button"
                                    class={class}
                                    title={aria.clone()}
                                    aria-label={aria}
                                    {onclick}
                                >
                                    { *label }{ arrow }
                                </button>
                            }
                        }
                        None => {
                            // 类型 is the second column `col-kind` drops at
                            // the narrow breakpoint; 操作 (`col-actions`)
                            // stays at every width.
                            let col = if *label == "类型" {
                                "col-kind"
                            } else {
                                "col-actions"
                            };
                            if *right {
                                html! { <span class={format!("right {col}")}>{ *label }</span> }
                            } else {
                                html! { <span class={col}>{ *label }</span> }
                            }
                        }
                    })
                    .collect();
                html! {
                    <div class="list">
                        <div class="head">
                            <span aria-hidden="true" />
                            { headings }
                        </div>
                        { cards }
                    </div>
                }
            }
        }
    };

    html! {
        <div class={style.get_class_name().to_string()}>
            { banner }
            { body }
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_header_reflows_by_the_listing_container() {
        let css = file_list_style().get_style_str().to_string();
        assert!(
            css.contains("container-name: listing") && css.contains("@container listing"),
            "listing container query missing:\n{css}"
        );
        // The narrow track lists must lose exactly the dropped columns:
        // date first (640px), then kind (480px) — the same thresholds the
        // rows use in `FileCard`'s `file-row` container. They travel
        // through the shared variable (a row is its own container and
        // cannot shorten its own wrapper track list), so both the header
        // and the rows shorten from this one override.
        assert!(
            css.contains("col-date"),
            "date cell must be droppable:\n{css}"
        );
        assert!(
            css.contains("col-kind"),
            "kind cell must be droppable:\n{css}"
        );
        assert!(
            css.contains("--listing-row-columns: 1.5rem minmax(0, 1fr) 6rem 2.5rem"),
            "narrowest shared track list missing:\n{css}"
        );
    }
}
