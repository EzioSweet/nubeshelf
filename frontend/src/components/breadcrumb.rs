//! 面包屑 — the chain of directories from the root down to the one on screen.
//!
//! A port of the old Solid `Breadcrumb.tsx`. Every crumb except the last is
//! a real router link, so a drive path stays a URL: refresh, back/forward and
//! copy-the-address all work without this component knowing anything beyond
//! the route. The last crumb is the directory already on screen, so it is
//! plain text: linking to the page you are on only invites a reload.
//!
//! The link target is a [`Route`], so yew-router percent-encodes the href
//! itself (a name carrying `#`, `?`, `%` or a space survives), and the splat
//! comes back decoded — the two halves agree with `BrowserView`'s join.

use stylist::Style;
use stylist::css;
use yew::prelude::*;
use yew_router::prelude::*;

use crate::lib::path::breadcrumb_segments;
use crate::route::Route;

#[derive(Properties, PartialEq)]
pub struct BreadcrumbProps {
    /// The drive path on screen, as the store holds it (decoded).
    pub path: String,
}

fn breadcrumb_style() -> Style {
    Style::new(css!(
        r##"
        display: inline-flex;
        max-width: 100%;
        min-width: 0;
        padding: var(--space-1) var(--space-2);
        border-radius: var(--radius);
        background: var(--bg);
        box-shadow: var(--neu-raised-sm);

        & .list {
            display: flex;
            flex-wrap: wrap;
            align-items: center;
            gap: var(--space-1);
            margin: 0;
            padding: 0;
            list-style: none;
            font-size: 0.9rem;
        }

        & .item {
            display: inline-flex;
            align-items: center;
            min-width: 0;
        }

        & .link {
            max-width: 16rem;
            padding: var(--space-1) var(--space-2);
            border-radius: var(--radius-sm);
            color: var(--muted);
            text-decoration: none;
            white-space: nowrap;
            overflow: hidden;
            text-overflow: ellipsis;
            transition: color 200ms ease-out;
        }

        & .link:hover {
            color: var(--accent);
        }

        & .link:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 1px;
        }

        /* The directory on screen: pressed into the bar, no affordance to click. */
        & .current {
            max-width: 16rem;
            padding: var(--space-1) var(--space-2);
            border-radius: var(--radius-sm);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            color: var(--text);
            font-weight: 500;
            white-space: nowrap;
            overflow: hidden;
            text-overflow: ellipsis;
        }

        & .sep {
            color: var(--text-faint);
        }
    "##
    ))
    .expect("built-in component stylesheet must parse")
}

/// The route a crumb's drive path names: the root crumb is `Route::Root`,
/// everything below it the `/*path` catch-all without its leading slash.
fn crumb_route(path: &str) -> Route {
    if path == "/" {
        Route::Root
    } else {
        Route::Browser {
            path: path.trim_start_matches('/').to_string(),
        }
    }
}

#[function_component(Breadcrumb)]
pub fn breadcrumb(props: &BreadcrumbProps) -> Html {
    let style = breadcrumb_style();
    let crumbs = breadcrumb_segments(&props.path);
    let last = crumbs.len().saturating_sub(1);
    let items: Vec<Html> = crumbs
        .iter()
        .enumerate()
        .map(|(index, crumb)| {
            if index == last {
                html! {
                    <li class="item">
                        <span class="current" aria-current="page">{ crumb.name.clone() }</span>
                    </li>
                }
            } else {
                html! {
                    <li class="item">
                        <Link<Route> to={crumb_route(&crumb.path)} classes="link">
                            { crumb.name.clone() }
                        </Link<Route>>
                        <span class="sep" aria-hidden="true">{ "/" }</span>
                    </li>
                }
            }
        })
        .collect();

    html! {
        <nav class={style.get_class_name().to_string()} aria-label="路径">
            <ol class="list">
                { items }
            </ol>
        </nav>
    }
}
