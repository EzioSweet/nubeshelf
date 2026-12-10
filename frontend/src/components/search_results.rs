//! 全盘搜索结果 — the body the browser view shows for `?q=…`.
//!
//! The backend index builds in the background (and rebuilds every ten
//! minutes), so a search can legitimately answer "building" for a
//! while: this component polls on a three-second timer until the index
//! reports ready, then renders rows. A failure answer stops polling and
//! offers the manual rebuild (`POST /api/search/refresh`) instead of
//! spinning forever; the effect cleanup cancels the loop on unmount or
//! query change, so a stale answer can never paint over a newer search.
//!
//! Rows open through callbacks owned by `BrowserView`: a folder
//! navigates, a file navigates to its parent directory with the preview
//! query attached (so ←/→ stepping still works inside that directory).

use std::cell::Cell;
use std::rc::Rc;

use stylist::Style;
use stylist::css;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::JsFuture;
use yew::prelude::*;

use crate::api::{ApiError, refresh_search, search_path};
use crate::components::copy_link_button::CopyLinkButton;
use crate::components::flat_icon::{FlatIcon, icon_for_entry};
use crate::lib::format::{east_offset_minutes, format_date, format_size};
use crate::lib::path::parent_path;
use crate::state::progress::progress_label;
use crate::types::{ItemKind, SearchItem, SearchResponse};

#[derive(Properties, PartialEq)]
pub struct SearchResultsProps {
    /// The term from `?q=`, already known non-blank.
    pub query: String,
    /// A folder hit was chosen: navigate to its full virtual path.
    pub on_open_folder: Callback<String>,
    /// A file hit was chosen: `(parent directory, full path)` — the
    /// view navigates there with the preview query attached.
    pub on_open_file: Callback<(String, String)>,
    /// Leave search mode (drop `?q=`).
    pub on_clear: Callback<()>,
}

#[derive(Clone, PartialEq)]
enum Outcome {
    Loading,
    Building,
    Ready(SearchResponse),
    Failed(String),
}

/// The failure sentence for a search call, in the backend's own codes:
/// the message wins when there is one, the code's fallback otherwise.
fn describe_search_failure(error: &ApiError) -> String {
    let fallback = match error.code.as_str() {
        "reauthorize" => "OneDrive 授权已失效，请重新授权",
        "unconfigured" => "OneDrive 尚未授权",
        _ => "搜索失败，请重试",
    };
    if error.message.is_empty() {
        fallback.to_string()
    } else {
        error.message.clone()
    }
}

/// One macrotask sleep between polls (a microtask yield would spin the
/// poll loop against the still-building index).
async fn sleep_ms(ms: i32) {
    let promise = js_sys::Promise::new(&mut |resolve, _reject| {
        let resolve = resolve.clone();
        let callback = Closure::once(move || {
            let _ = resolve.call0(&wasm_bindgen::JsValue::NULL);
        });
        web_sys::window()
            .unwrap()
            .set_timeout_with_callback_and_timeout_and_arguments_0(
                callback.as_ref().unchecked_ref(),
                ms,
            )
            .unwrap();
        callback.forget();
    });
    let _ = JsFuture::from(promise).await;
}

fn search_results_style() -> Style {
    Style::new(css!(
        r##"
        /* Named container for the results list: a row's columns answer to
           the width this section actually gets inside the browser
           column (capped, padded, or split-screen shrunk), not to the
           viewport — the same section in a narrow pane must drop its
           date column even on a wide screen. */
        container-type: inline-size;
        container-name: search-results;
        display: flex;
        flex-direction: column;
        gap: var(--space-3);

        & .head {
            display: flex;
            flex-wrap: wrap;
            align-items: center;
            gap: var(--space-2);
        }

        & .title {
            margin: 0;
            font-size: 1rem;
            font-weight: 500;
            text-wrap: balance;
        }

        & .term {
            max-width: 16rem;
            overflow: hidden;
            padding: 2px var(--space-2);
            border-radius: var(--radius-pill);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            color: var(--text);
            font-family: var(--font-mono);
            font-size: 0.8rem;
            white-space: nowrap;
            text-overflow: ellipsis;
        }

        & .count {
            color: var(--muted);
            font-size: 0.8rem;
            font-variant-numeric: tabular-nums;
        }

        & .clear {
            margin-left: auto;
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

        & .clear:hover {
            box-shadow: var(--neu-raised-xs);
            color: var(--accent);
        }

        & .clear:active {
            box-shadow: var(--neu-recessed-sm);
        }

        & .clear:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 2px;
        }

        & .banner {
            margin: 0;
            padding: var(--space-2) var(--space-3);
            border-radius: var(--radius-sm);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            color: var(--warning);
            font-size: 0.85rem;
        }

        & .index-note {
            margin: 0;
            color: var(--muted);
            font-size: 0.85rem;
        }

        & .state {
            display: flex;
            flex-direction: column;
            align-items: flex-start;
            gap: var(--space-2);
            padding: var(--space-5);
            border-radius: var(--radius-lg);
            background: var(--bg);
            box-shadow: var(--neu-raised);
        }

        & .state-title {
            margin: 0;
            color: var(--text);
            font-size: 1rem;
            font-weight: 500;
            text-wrap: balance;
        }

        & .state-body {
            margin: 0;
            color: var(--muted);
            font-size: 0.9rem;
        }

        & .state-text {
            margin: 0;
            padding: var(--space-5);
            color: var(--muted);
            text-align: center;
        }

        & .list {
            display: flex;
            flex-direction: column;
            gap: 1px;
            padding: var(--space-3);
            border-radius: var(--radius-lg);
            background: var(--bg);
            box-shadow: var(--neu-raised);
        }

        & .row {
            display: grid;
            grid-template-columns: minmax(0, 1fr) 2.5rem;
            align-items: center;
            gap: var(--space-2);
            padding: var(--space-1) var(--space-2);
            border-radius: var(--radius-sm);
            transition: box-shadow 200ms ease-out;
        }

        & .row:hover {
            box-shadow: var(--neu-recessed-sm);
        }

        & .open {
            display: grid;
            grid-template-columns: 2rem minmax(0, 1fr) 6rem 10rem;
            align-items: center;
            gap: var(--space-3);
            min-width: 0;
            padding: var(--space-1) 0;
            appearance: none;
            border: 0;
            background: transparent;
            color: var(--text);
            font-family: inherit;
            text-align: left;
            cursor: pointer;
        }

        & .open:active {
            box-shadow: var(--neu-recessed-sm);
            border-radius: inherit;
        }

        & .open:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: -2px;
        }

        & .icon {
            font-size: 1.3rem;
            line-height: 1;
            text-align: center;
        }

        & .name-cell {
            display: flex;
            min-width: 0;
            flex-direction: column;
            gap: 1px;
        }

        & .name {
            overflow: hidden;
            font-size: 0.9rem;
            white-space: nowrap;
            text-overflow: ellipsis;
        }

        & .path {
            overflow: hidden;
            color: var(--muted);
            font-family: var(--font-mono);
            font-size: 0.75rem;
            white-space: nowrap;
            text-overflow: ellipsis;
        }

        & .watched {
            color: var(--text-faint);
            font-size: 0.7rem;
            font-variant-numeric: tabular-nums;
        }

        & .size,
        & .date {
            color: var(--muted);
            font-size: 0.8rem;
            text-align: right;
            white-space: nowrap;
            font-variant-numeric: tabular-nums;
        }

        & .result-copy {
            justify-self: end;
        }

        @container search-results (max-width: 640px) {
            & .date {
                display: none;
            }

            & .open {
                grid-template-columns: 2rem minmax(0, 1fr) 6rem;
            }
        }

        @container search-results (max-width: 480px) {
            & .size {
                display: none;
            }

            & .open {
                grid-template-columns: 2rem minmax(0, 1fr);
            }
        }
        "##
    ))
    .expect("built-in component stylesheet must parse")
}

fn result_row(props: &SearchResultsProps, item: &SearchItem, east_offset: i32) -> Html {
    let size = format_size(item.size);
    let modified = format_date(item.modified.as_deref(), east_offset);
    let watched = progress_label(item.progress);

    let open = {
        let on_open_folder = props.on_open_folder.clone();
        let on_open_file = props.on_open_file.clone();
        let path = item.path.clone();
        let is_folder = item.kind == ItemKind::Folder;
        Callback::from(move |_| {
            if is_folder {
                on_open_folder.emit(path.clone());
            } else {
                on_open_file.emit((parent_path(&path), path.clone()));
            }
        })
    };

    let copy_button = if item.kind == ItemKind::Folder {
        Html::default()
    } else {
        html! {
            <CopyLinkButton
                class="result-copy"
                path={item.path.clone()}
                name={item.name.clone()}
            />
        }
    };

    html! {
        <div class="row" key={item.path.clone()}>
            <button
                type="button"
                class="open"
                title={item.path.clone()}
                onclick={open}
            >
                <span class="icon" aria-hidden="true">
                    <FlatIcon kind={icon_for_entry(item.kind, &item.name)} />
                </span>
                <span class="name-cell">
                    <span class="name">{ item.name.clone() }</span>
                    <span class="path">{ item.path.clone() }</span>
                    if !watched.is_empty() {
                        <span class="watched">{ watched }</span>
                    }
                </span>
                <span class="size">{ if size.is_empty() { "—" } else { &size } }</span>
                <span class="date">{ if modified.is_empty() { "—" } else { &modified } }</span>
            </button>
            { copy_button }
        </div>
    }
}

#[function_component(SearchResults)]
pub fn search_results(props: &SearchResultsProps) -> Html {
    let style = search_results_style();
    let outcome = use_state_eq(|| Outcome::Loading);
    let refresh_tick = use_state_eq(|| 0i32);

    {
        let outcome = outcome.clone();
        let query = props.query.clone();
        let tick = *refresh_tick;
        use_effect_with((query, tick), move |(query, _tick)| {
            let cancelled = Rc::new(Cell::new(false));
            let flag = cancelled.clone();
            let outcome = outcome.clone();
            outcome.set(Outcome::Loading);
            let query = query.clone();
            yew::platform::spawn_local(async move {
                loop {
                    if flag.get() {
                        return;
                    }
                    match search_path(&query).await {
                        Ok(resp) if resp.ready => {
                            if !flag.get() {
                                outcome.set(Outcome::Ready(resp));
                            }
                            return;
                        }
                        Ok(resp) if resp.building || resp.error.is_none() => {
                            if !flag.get() {
                                outcome.set(Outcome::Building);
                            }
                            sleep_ms(2000).await;
                        }
                        Ok(resp) => {
                            if !flag.get() {
                                outcome.set(Outcome::Failed(
                                    resp.error.unwrap_or_else(|| "搜索失败，请重试".to_string()),
                                ));
                            }
                            return;
                        }
                        Err(error) => {
                            if !flag.get() {
                                outcome.set(Outcome::Failed(describe_search_failure(&error)));
                            }
                            return;
                        }
                    }
                }
            });
            move || cancelled.set(true)
        });
    }

    // Refresh first, then restart the poll: incrementing the tick first
    // would let the restarted poll read the pre-kick failure and stop
    // while the rebuild is actually in flight.
    let on_retry = {
        let refresh_tick = refresh_tick.clone();
        Callback::from(move |_| {
            let refresh_tick = refresh_tick.clone();
            yew::platform::spawn_local(async move {
                let _ = refresh_search().await;
                refresh_tick.set(*refresh_tick + 1);
            });
        })
    };
    let on_clear = props.on_clear.clone();
    let on_clear_click = Callback::from(move |_| on_clear.emit(()));

    let body = match &*outcome {
        Outcome::Loading => html! { <p class="state-text" role="status">{ "加载中…" }</p> },
        Outcome::Building => html! {
            <div class="state">
                <p class="state-title">{ "正在建立搜索索引…" }</p>
                <p class="state-body">
                    { "全盘索引正在构建，完成后这里会自动显示结果。" }
                </p>
                <button class="clear" type="button" onclick={on_retry.clone()}>
                    { "重新建立索引" }
                </button>
            </div>
        },
        Outcome::Failed(message) => html! {
            <div class="state">
                <p class="state-title">{ "搜索失败" }</p>
                <p class="state-body">{ message.clone() }</p>
                <button class="clear" type="button" onclick={on_retry.clone()}>
                    { "重新建立索引" }
                </button>
            </div>
        },
        Outcome::Ready(resp) => {
            let east_offset = east_offset_minutes();
            let rows: Vec<Html> = resp
                .items
                .iter()
                .map(|item| result_row(props, item, east_offset))
                .collect();
            html! {
                <>
                    <div class="head">
                        <h2 class="title">{ "全盘搜索" }</h2>
                        <span class="term" title={props.query.clone()}>{ props.query.clone() }</span>
                        <span class="count" role="status">
                            { format!("{}\u{00a0}项", resp.items.len()) }
                        </span>
                        <button class="clear" type="button" onclick={on_clear_click.clone()}>
                            { "清除搜索" }
                        </button>
                    </div>
                    if resp.truncated {
                        <p class="banner" role="status">{ "仅显示前 2000\u{00a0}项" }</p>
                    }
                    if resp.error.is_some() {
                        <p class="banner" role="status">{ "索引更新失败，显示上次的结果。" }</p>
                    }
                    if !resp.index_complete {
                        <p class="index-note">{ "索引未完整建立，结果可能不全。" }</p>
                    }
                    if resp.items.is_empty() {
                        <div class="state">
                            <p class="state-title">{ "没有匹配的文件或目录" }</p>
                            <p class="state-body">
                                { "全盘未找到包含该关键词的资源，请尝试更换关键词。" }
                            </p>
                            <button class="clear" type="button" onclick={on_clear_click.clone()}>
                                { "清除搜索条件" }
                            </button>
                        </div>
                    } else {
                        <div class="list">{ rows }</div>
                    }
                </>
            }
        }
    };

    html! {
        <section class={style.get_class_name().to_string()} aria-label="全盘搜索结果">
            { body }
        </section>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api_error(code: &str, message: &str) -> ApiError {
        ApiError {
            code: code.to_string(),
            message: message.to_string(),
            status: 500,
        }
    }

    #[test]
    fn search_rows_reflow_by_the_results_container() {
        let css = search_results_style().get_style_str().to_string();
        assert!(
            css.contains("container-name: search-results")
                && css.contains("@container search-results"),
            "search-results container query missing:\n{css}"
        );
        assert!(
            !css.contains("@media (max-width:"),
            "viewport breakpoints must be gone:\n{css}"
        );
    }

    #[test]
    fn describe_search_failure_maps_codes_and_falls_back() {
        assert_eq!(
            describe_search_failure(&api_error("reauthorize", "")),
            "OneDrive 授权已失效，请重新授权"
        );
        assert_eq!(
            describe_search_failure(&api_error("unconfigured", "")),
            "OneDrive 尚未授权"
        );
        assert_eq!(
            describe_search_failure(&api_error("upstream", "上游请求失败：timeout")),
            "上游请求失败：timeout"
        );
        assert_eq!(
            describe_search_failure(&api_error("upstream", "")),
            "搜索失败，请重试"
        );
    }
}
