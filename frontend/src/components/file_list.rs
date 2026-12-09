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

use stylist::css;
use stylist::Style;
use yew::prelude::*;

use crate::components::file_card::FileCard;
use crate::lib::format::east_offset_minutes;
use crate::lib::path::child_path;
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
}

/// The list layout's column labels, one per column of the shared row
/// geometry — the icon column comes first and has no label.
const HEADINGS: [(&str, bool); 5] = [
    ("名称", false),
    ("类型", false),
    ("大小", true),
    ("修改时间", true),
    ("操作", true),
];

fn file_list_style() -> Style {
    Style::new(css!(
        r##"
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
        "##
    ))
    .expect("built-in component stylesheet must parse")
}

#[function_component(FileList)]
pub fn file_list(props: &FileListProps) -> Html {
    let style = file_list_style();
    let banner = if props.truncated {
        html! { <p class="banner" role="status">{ "仅显示前 2000 项" }</p> }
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
                    .map(|(label, right)| {
                        if *right {
                            html! { <span class="right">{ *label }</span> }
                        } else {
                            html! { <span>{ *label }</span> }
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
