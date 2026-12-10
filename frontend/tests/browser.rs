#![cfg(target_arch = "wasm32")]

use wasm_bindgen::JsCast;
use wasm_bindgen_test::wasm_bindgen_test;

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

use std::cell::RefCell;
use std::rc::Rc;

use yew::prelude::*;
use yew_router::prelude::*;

use nubeshelf_frontend::components::breadcrumb::Breadcrumb;
use nubeshelf_frontend::components::file_list::FileList;
use nubeshelf_frontend::components::lock_modal::LockModal;
use nubeshelf_frontend::lib::sort::{SortBy, SortDir};
use nubeshelf_frontend::lib::view_mode::ViewMode;
use nubeshelf_frontend::route::preview_path_from_query;
use nubeshelf_frontend::state::SiteStore;
use nubeshelf_frontend::state::site::use_site_store;
use nubeshelf_frontend::types::{Item, ItemKind};
use nubeshelf_frontend::views::browser_view::{BrowserView, ViewModeToggle, ViewModeToggleProps};

/// Yields one microtask turn, letting Yew's scheduled render run.
async fn tick() {
    let mut yielded = false;
    futures_util::future::poll_fn(move |cx| {
        if yielded {
            std::task::Poll::Ready(())
        } else {
            yielded = true;
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        }
    })
    .await;
}

async fn ticks(n: usize) {
    for _ in 0..n {
        tick().await;
    }
}

fn root_with_id(id: &str) -> web_sys::Element {
    let document = web_sys::window().unwrap().document().unwrap();
    let root = document.create_element("div").unwrap();
    root.set_id(id);
    document.body().unwrap().append_child(&root).unwrap();
    root
}

fn item(name: &str, kind: ItemKind) -> Item {
    Item {
        id: name.to_string(),
        name: name.to_string(),
        kind,
        size: Some(10),
        modified: Some("2024-06-01T00:00:00Z".to_string()),
        progress: None,
    }
}

fn button_by_text(root: &web_sys::Element, text: &str) -> web_sys::Element {
    let buttons = root.query_selector_all("button").unwrap();
    for i in 0..buttons.length() {
        let el: web_sys::Element = buttons.item(i).unwrap().dyn_into().unwrap();
        if el.text_content().unwrap_or_default().contains(text) {
            return el;
        }
    }
    panic!(
        "no button containing {text:?} in: {}",
        root.text_content().unwrap_or_default()
    );
}

#[derive(Properties, PartialEq)]
struct FileListHarnessProps {
    items: Vec<Item>,
    mode: ViewMode,
    truncated: bool,
}

#[function_component(FileListHarness)]
fn file_list_harness(props: &FileListHarnessProps) -> Html {
    let on_open = Callback::from(|_: Item| {});
    // Echoes the last header click as `last-sort:<wire>` so tests can assert
    // which sortable heading was clicked.
    let last_sort = use_state_eq(String::new);
    let on_sort = {
        let last_sort = last_sort.clone();
        Callback::from(move |by: SortBy| {
            last_sort.set(
                match by {
                    SortBy::Name => "name",
                    SortBy::Size => "size",
                    SortBy::Modified => "modified",
                }
                .to_string(),
            )
        })
    };
    html! {
        <>
            <span>{ format!("last-sort:{}", *last_sort) }</span>
            <FileList items={props.items.clone()} dir="/相册" mode={props.mode}
                truncated={props.truncated} {on_open}
                sort_by={SortBy::Name} sort_dir={SortDir::Asc} {on_sort} />
        </>
    }
}

#[wasm_bindgen_test]
async fn file_list_grid_list_empty_and_truncated_notice() {
    let special = item("100% #1 相册", ItemKind::Folder);
    let photo = item("a.png", ItemKind::Image);

    // Grid with the 2000-item notice: the nasty name shows verbatim.
    let root = root_with_id("browser-list-grid-root");
    let _handle = yew::Renderer::<FileListHarness>::with_root_and_props(
        root.clone().into(),
        FileListHarnessProps {
            items: vec![special.clone(), photo.clone()],
            mode: ViewMode::Grid,
            truncated: true,
        },
    )
    .render();
    ticks(10).await;
    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("100% #1 相册"),
        "special-name card missing: {text}"
    );
    assert!(text.contains("a.png"), "photo card missing: {text}");
    assert!(
        text.contains("仅显示前 2000 项"),
        "truncated notice missing: {text}"
    );
    // Grid mode has no sortable header row: no button carries a heading label.
    let grid_buttons = root.query_selector_all("button").unwrap();
    for i in 0..grid_buttons.length() {
        let el: web_sys::Element = grid_buttons.item(i).unwrap().dyn_into().unwrap();
        let label = el.text_content().unwrap_or_default();
        assert!(
            !label.contains("修改时间"),
            "grid mode must have no sort-header button: {label}"
        );
    }

    // List mode: headings appear.
    let root = root_with_id("browser-list-list-root");
    let _handle = yew::Renderer::<FileListHarness>::with_root_and_props(
        root.clone().into(),
        FileListHarnessProps {
            items: vec![special.clone(), photo],
            mode: ViewMode::List,
            truncated: false,
        },
    )
    .render();
    ticks(10).await;
    let text = root.text_content().unwrap_or_default();
    for heading in ["名称", "类型", "大小", "修改时间"] {
        assert!(
            text.contains(heading),
            "list heading {heading} missing: {text}"
        );
    }
    assert!(text.contains("100% #1 相册"), "row name missing: {text}");

    // Sortable headings are buttons; the current one (Name/Asc) shows ↑ and
    // says so in its aria-label.
    let name_button = button_by_text(&root, "名称");
    assert!(
        name_button.text_content().unwrap_or_default().contains("↑"),
        "active sort heading must show the ascending arrow: {}",
        name_button.text_content().unwrap_or_default()
    );
    assert!(
        name_button
            .get_attribute("aria-label")
            .unwrap_or_default()
            .contains("升序"),
        "active sort heading aria-label must name the direction"
    );
    for label in ["大小", "修改时间"] {
        button_by_text(&root, label);
    }
    // 类型 and 操作 are plain labels, never buttons.
    let buttons = root.query_selector_all("button").unwrap();
    for i in 0..buttons.length() {
        let el: web_sys::Element = buttons.item(i).unwrap().dyn_into().unwrap();
        let label = el.text_content().unwrap_or_default();
        assert!(
            !label.contains("类型") && !label.contains("操作"),
            "non-sortable heading rendered as a button: {label}"
        );
    }
    // Clicking 大小 reports SortBy::Size through on_sort.
    button_by_text(&root, "大小")
        .dyn_into::<web_sys::HtmlElement>()
        .unwrap()
        .click();
    ticks(10).await;
    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("last-sort:size"),
        "clicking the 大小 header must emit SortBy::Size: {text}"
    );

    // Empty directory states the fact, not an error.
    let root = root_with_id("browser-list-empty-root");
    let _handle = yew::Renderer::<FileListHarness>::with_root_and_props(
        root.clone().into(),
        FileListHarnessProps {
            items: Vec::new(),
            mode: ViewMode::Grid,
            truncated: false,
        },
    )
    .render();
    ticks(10).await;
    let text = root.text_content().unwrap_or_default();
    assert!(text.contains("此目录为空"), "empty state missing: {text}");
}

/// Two image cards and a button that swaps their order, so a test can move
/// an item into the position another item's thumbnail just failed at.
#[function_component(ThumbSwapHarness)]
fn thumb_swap_harness() -> Html {
    let swapped = use_state_eq(|| false);
    let items = if *swapped {
        vec![
            item("b.png", ItemKind::Image),
            item("a.png", ItemKind::Image),
        ]
    } else {
        vec![
            item("a.png", ItemKind::Image),
            item("b.png", ItemKind::Image),
        ]
    };
    let on_open = Callback::from(|_: Item| {});
    let on_swap = {
        let swapped = swapped.clone();
        Callback::from(move |_| swapped.set(true))
    };
    html! {
        <>
            <button type="button" onclick={on_swap}>{ "切换顺序" }</button>
            <FileList items={items} dir="/相册" mode={ViewMode::Grid}
                truncated={false} {on_open} sort_by={SortBy::Name}
                sort_dir={SortDir::Asc} on_sort={Callback::from(|_: SortBy| {})} />
        </>
    }
}

fn thumb_imgs(root: &web_sys::Element) -> Vec<web_sys::Element> {
    let nodes = root.query_selector_all("img.thumb").unwrap();
    (0..nodes.length())
        .filter_map(|i| nodes.item(i))
        .map(|n| n.dyn_into().unwrap())
        .collect()
}

#[wasm_bindgen_test]
async fn failed_thumbnail_does_not_stick_to_the_next_item_at_that_position() {
    let root = root_with_id("browser-thumb-swap-root");
    let _handle = yew::Renderer::<ThumbSwapHarness>::with_root(root.clone().into()).render();
    ticks(10).await;

    let imgs = thumb_imgs(&root);
    assert_eq!(
        imgs.len(),
        2,
        "both cards start with a thumbnail: {}",
        root.text_content().unwrap_or_default()
    );
    let first_src = imgs[0].get_attribute("src").unwrap_or_default();
    assert!(
        first_src.contains("a.png"),
        "first card is a.png: {first_src}"
    );

    // a.png's thumbnail fails: its card falls back to the icon.
    imgs[0]
        .dispatch_event(&web_sys::Event::new("error").unwrap())
        .unwrap();
    ticks(10).await;
    let imgs = thumb_imgs(&root);
    assert_eq!(imgs.len(), 1, "failed thumb must fall back to the icon");
    assert!(
        imgs[0]
            .get_attribute("src")
            .unwrap_or_default()
            .contains("b.png")
    );

    // b.png moves into a.png's old position (first card). The failure must
    // stay with a.png, not stick to the position: b.png keeps its thumbnail.
    button_by_text(&root, "切换顺序")
        .dyn_into::<web_sys::HtmlElement>()
        .unwrap()
        .click();
    ticks(10).await;

    let buttons = root.query_selector_all("button").unwrap();
    // [切换顺序, first card, second card]
    let first_card: web_sys::Element = buttons.item(1).unwrap().dyn_into().unwrap();
    assert!(
        first_card
            .text_content()
            .unwrap_or_default()
            .contains("b.png"),
        "first card after the swap must be b.png: {}",
        first_card.text_content().unwrap_or_default()
    );
    let thumb = first_card
        .query_selector("img.thumb")
        .unwrap()
        .expect("b.png must keep its thumbnail after moving into a.png's position");
    let src = thumb.get_attribute("src").unwrap_or_default();
    assert!(
        src.contains("b.png"),
        "surviving thumb must be b.png's: {src}"
    );
}

/// A harness supplying the mode state the real toggle reports back through.
#[function_component(ModeHarness)]
fn mode_harness() -> Html {
    let mode = use_state_eq(|| ViewMode::Grid);
    let on_change = {
        let mode = mode.clone();
        Callback::from(move |next: ViewMode| mode.set(next))
    };
    let on_open = Callback::from(|_: Item| {});
    html! {
        <>
            <ViewModeToggle mode={*mode} {on_change} />
            <FileList items={vec![item("a.png", ItemKind::Image)]} dir="/相册"
                mode={*mode} {on_open} sort_by={SortBy::Name} sort_dir={SortDir::Asc}
                on_sort={Callback::from(|_: SortBy| {})} />
        </>
    }
}

#[wasm_bindgen_test]
async fn mode_toggle_switches_aria_pressed() {
    let root = root_with_id("browser-mode-root");
    let _handle = yew::Renderer::<ModeHarness>::with_root(root.clone().into()).render();
    ticks(10).await;

    let grid = button_by_text(&root, "网格");
    let list = button_by_text(&root, "列表");
    assert_eq!(grid.get_attribute("aria-pressed").as_deref(), Some("true"));
    assert_eq!(list.get_attribute("aria-pressed").as_deref(), Some("false"));

    list.dyn_into::<web_sys::HtmlElement>().unwrap().click();
    ticks(10).await;

    let grid = button_by_text(&root, "网格");
    let list = button_by_text(&root, "列表");
    assert_eq!(grid.get_attribute("aria-pressed").as_deref(), Some("false"));
    assert_eq!(list.get_attribute("aria-pressed").as_deref(), Some("true"));
    // The listing followed the toggle into list mode.
    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("修改时间"),
        "list did not switch to rows: {text}"
    );

    // The props-only form renders the toggle's pressed state faithfully too.
    let root = root_with_id("browser-mode-props-root");
    let _handle = yew::Renderer::<ViewModeToggle>::with_root_and_props(
        root.clone().into(),
        ViewModeToggleProps {
            mode: ViewMode::List,
            on_change: Callback::from(|_: ViewMode| {}),
        },
    )
    .render();
    ticks(10).await;
    assert_eq!(
        button_by_text(&root, "列表")
            .get_attribute("aria-pressed")
            .as_deref(),
        Some("true")
    );
}

#[derive(Properties, PartialEq)]
struct LockHarnessProps {
    record: Rc<RefCell<Vec<(String, String)>>>,
}

/// Simulates the parent (BrowserView): records the submission and answers a
/// wrong password by setting the error prop — the modal must stay open.
#[function_component(LockHarness)]
fn lock_harness(props: &LockHarnessProps) -> Html {
    let error = use_state_eq(String::new);
    let on_submit = {
        let record = props.record.clone();
        let error = error.clone();
        Callback::from(move |(locked_at, password): (String, String)| {
            record.borrow_mut().push((locked_at, password));
            error.set("密码错误".to_string());
        })
    };
    html! {
        <LockModal
            locked_at={"/MyPhotos".to_string()}
            target={"/MyPhotos/2024".to_string()}
            {on_submit}
            error={(*error).clone()}
        />
    }
}

#[wasm_bindgen_test]
async fn lock_modal_submits_original_locked_at_and_stays_open_on_failure() {
    let record: Rc<RefCell<Vec<(String, String)>>> = Rc::new(RefCell::new(Vec::new()));
    let root = root_with_id("browser-lock-root");
    let _handle = yew::Renderer::<LockHarness>::with_root_and_props(
        root.clone().into(),
        LockHarnessProps {
            record: record.clone(),
        },
    )
    .render();
    ticks(10).await;

    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("此文件夹已加锁"),
        "lock title missing: {text}"
    );
    assert!(
        text.contains("MyPhotos"),
        "locked folder name missing: {text}"
    );
    assert!(
        text.contains("/MyPhotos/2024") && text.contains("子目录里"),
        "deeper-target hint missing: {text}"
    );

    let input = root
        .query_selector("#lockPassword")
        .unwrap()
        .expect("password input missing");
    let input: web_sys::HtmlInputElement = input.dyn_into().unwrap();
    input.set_value("hunter2");
    input
        .dispatch_event(&web_sys::Event::new("input").unwrap())
        .unwrap();
    ticks(10).await;

    button_by_text(&root, "解锁")
        .dyn_into::<web_sys::HtmlElement>()
        .unwrap()
        .click();
    ticks(10).await;

    assert_eq!(
        *record.borrow(),
        vec![("/MyPhotos".to_string(), "hunter2".to_string())],
        "submit callback must receive the original locked_at and the typed password"
    );
    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("此文件夹已加锁"),
        "modal closed on failure: {text}"
    );
    assert!(
        text.contains("密码错误"),
        "failure message not shown: {text}"
    );
}

/// The breadcrumb inside a router: every crumb is a link with an encoded
/// href, except the current directory, which is plain text.
#[function_component(BreadcrumbHarness)]
fn breadcrumb_harness() -> Html {
    html! {
        <BrowserRouter>
            <Breadcrumb path={"/相册/2024".to_string()} />
        </BrowserRouter>
    }
}

#[wasm_bindgen_test]
async fn breadcrumb_links_and_current_crumb() {
    let root = root_with_id("browser-crumb-root");
    let _handle = yew::Renderer::<BreadcrumbHarness>::with_root(root.clone().into()).render();
    ticks(20).await;
    let text = root.text_content().unwrap_or_default();
    for crumb in ["根目录", "相册", "2024"] {
        assert!(text.contains(crumb), "crumb {crumb} missing: {text}");
    }
    let links = root.query_selector_all("a").unwrap();
    assert!(
        links.length() >= 2,
        "expected crumb links, got {}: {text}",
        links.length()
    );
    let link_at = |i: u32| -> web_sys::Element { links.item(i).unwrap().dyn_into().unwrap() };
    let first_href = link_at(0).get_attribute("href").unwrap_or_default();
    let second_href = link_at(1).get_attribute("href").unwrap_or_default();
    assert!(
        first_href.contains('%') || first_href == "/",
        "root href: {first_href}"
    );
    assert!(
        second_href.contains("%E7%9B%B8%E5%86%8C"),
        "encoded album href expected, got: {second_href}"
    );
}

/// Mirrors `BrowserView`'s preview read exactly: the router location's
/// `query_str()` fed to `preview_path_from_query`. Rendering the answer as
/// text lets the test pin the gloo wire format (`?preview=…`, leading `?`
/// included) at integration level, where the host tests cannot see it
/// (Task 12 fix round 1, defect 1).
#[function_component(LocationPreviewHarness)]
fn location_preview_harness() -> Html {
    let location = use_location();
    let preview = location
        .as_ref()
        .and_then(|location| preview_path_from_query(location.query_str()));
    let shown = preview.unwrap_or_else(|| "none".to_string());
    html! { <div>{ shown }</div> }
}

#[function_component(LocationPreviewRoot)]
fn location_preview_root() -> Html {
    html! {
        <BrowserRouter>
            <LocationPreviewHarness />
        </BrowserRouter>
    }
}

#[wasm_bindgen_test]
async fn location_query_with_leading_question_mark_yields_preview() {
    let window = web_sys::window().unwrap();
    let history = window.history().unwrap();
    history
        .push_state_with_url(
            &wasm_bindgen::JsValue::NULL,
            "",
            Some("/?preview=%2F%E7%9B%B8%E5%86%8C%2Fa.pdf"),
        )
        .unwrap();

    let root = root_with_id("browser-location-preview-root");
    let _handle = yew::Renderer::<LocationPreviewRoot>::with_root(root.clone().into()).render();
    ticks(20).await;
    let text = root.text_content().unwrap_or_default();

    // Restore the test page URL for the suites that mount routers after us.
    history
        .push_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/"))
        .unwrap();

    assert!(
        text.contains("/相册/a.pdf"),
        "location-shaped query (?preview=…) must resolve to the preview path, got: {text:?}"
    );
}

/// The full `BrowserView` under the same three contexts `App` provides. Its
/// mount-time listing fetch fails against the test server, but the toolbar
/// renders regardless. Its sort select is grid-only: list mode sorts from
/// the headers (see `browser_toolbar_sort_only_in_grid_mode`).
#[function_component(BrowserViewHarness)]
fn browser_view_harness() -> Html {
    let site: SiteStore = use_site_store();
    html! {
        <ContextProvider<SiteStore> context={site}>
            <BrowserRouter>
                <BrowserView path={String::new()} />
            </BrowserRouter>
        </ContextProvider<SiteStore>>
    }
}

#[wasm_bindgen_test]
async fn browser_toolbar_sort_only_in_grid_mode() {
    let root = root_with_id("browser-toolbar-sort-mode-root");
    let _handle = yew::Renderer::<BrowserViewHarness>::with_root(root.clone().into()).render();

    // Default mode is grid: the toolbar carries the sort select and the
    // standalone direction button (grid has no headers to sort from).
    let mut found = false;
    for _ in 0..100 {
        if root.query_selector("#sortBy").unwrap().is_some() {
            found = true;
            break;
        }
        ticks(5).await;
    }
    assert!(found, "grid mode must render the toolbar sort select");
    button_by_text(&root, "↑");

    // List mode sorts from the headers instead: the toolbar controls go.
    button_by_text(&root, "列表")
        .dyn_into::<web_sys::HtmlElement>()
        .unwrap()
        .click();
    ticks(10).await;
    assert!(
        root.query_selector("#sortBy").unwrap().is_none(),
        "list mode must not render the toolbar sort select"
    );
    let buttons = root.query_selector_all("button").unwrap();
    for i in 0..buttons.length() {
        let el: web_sys::Element = buttons.item(i).unwrap().dyn_into().unwrap();
        let label = el.text_content().unwrap_or_default();
        assert_ne!(
            label.trim(),
            "↑",
            "list mode must not render the standalone direction toggle"
        );
        assert_ne!(
            label.trim(),
            "↓",
            "list mode must not render the standalone direction toggle"
        );
    }

    // Restore grid (the toggle persists the choice to localStorage, which
    // later BrowserView harnesses in this page would otherwise inherit).
    button_by_text(&root, "网格")
        .dyn_into::<web_sys::HtmlElement>()
        .unwrap()
        .click();
    ticks(10).await;
    assert!(
        root.query_selector("#sortBy").unwrap().is_some(),
        "switching back to grid must bring the toolbar sort select back"
    );
}

/// Fetch stub for a truncated listing: one item, `truncated: true`.
/// Installed per-test and restored afterwards so later suites in the same
/// page keep seeing the real (failing) network.
const LIST_STUB_BODY: &str = r#"
const url = typeof input === 'string' ? input : input.url;
(window.__listUrls = window.__listUrls || []).push(String(url));
if (String(url).indexOf('/api/list') !== -1) {
  return Promise.resolve(new Response(JSON.stringify({ path: '/', locked: false, lockedAt: null, truncated: true, items: [{ id: '1', name: 'alpha.txt', kind: 'file', size: 1, modified: null, progress: null }] }), { status: 200, headers: { 'Content-Type': 'application/json' } }));
}
return Promise.resolve(new Response(JSON.stringify({ error: { code: 'not_found', message: 'nope' } }), { status: 404, headers: { 'Content-Type': 'application/json' } }));
"#;

/// Sleeps for `ms` of real time (a macrotask), so network fetches settle.
async fn sleep_ms(ms: i32) {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::task::{Poll, Waker};
    use wasm_bindgen::JsCast;
    struct State {
        done: bool,
        waker: Option<Waker>,
    }
    let state = Rc::new(RefCell::new(State {
        done: false,
        waker: None,
    }));
    let timer_state = state.clone();
    let on_timeout = wasm_bindgen::closure::Closure::once(move || {
        let mut state = timer_state.borrow_mut();
        state.done = true;
        if let Some(waker) = state.waker.take() {
            waker.wake();
        }
    });
    web_sys::window()
        .unwrap()
        .set_timeout_with_callback_and_timeout_and_arguments_0(
            on_timeout.as_ref().unchecked_ref(),
            ms,
        )
        .unwrap();
    on_timeout.forget();
    futures_util::future::poll_fn(move |cx| {
        if state.borrow().done {
            Poll::Ready(())
        } else {
            state.borrow_mut().waker = Some(cx.waker().clone());
            Poll::Pending
        }
    })
    .await;
}

fn install_list_stub() {
    let window = web_sys::window().unwrap();
    let global = js_sys::global();
    let ctor: js_sys::Function =
        js_sys::Reflect::get(&global, &wasm_bindgen::JsValue::from("Function"))
            .unwrap()
            .dyn_into()
            .unwrap();
    let args = js_sys::Array::new();
    args.push(&wasm_bindgen::JsValue::from("input"));
    args.push(&wasm_bindgen::JsValue::from("init"));
    args.push(&wasm_bindgen::JsValue::from(LIST_STUB_BODY));
    let fetch_fn = js_sys::Reflect::construct(&ctor, &args).unwrap();
    let original = js_sys::Reflect::get(
        window.unchecked_ref(),
        &wasm_bindgen::JsValue::from("fetch"),
    )
    .unwrap();
    js_sys::Reflect::set(
        window.unchecked_ref(),
        &wasm_bindgen::JsValue::from("__origFetch"),
        &original,
    )
    .unwrap();
    js_sys::Reflect::set(
        window.unchecked_ref(),
        &wasm_bindgen::JsValue::from("fetch"),
        &fetch_fn,
    )
    .unwrap();
}

fn restore_fetch() {
    let window = web_sys::window().unwrap();
    let original = js_sys::Reflect::get(
        window.unchecked_ref(),
        &wasm_bindgen::JsValue::from("__origFetch"),
    )
    .unwrap();
    js_sys::Reflect::set(
        window.unchecked_ref(),
        &wasm_bindgen::JsValue::from("fetch"),
        &original,
    )
    .unwrap();
}

#[wasm_bindgen_test]
async fn search_empty_state_keeps_truncated_banner() {
    install_list_stub();
    let root = root_with_id("browser-search-banner-root");
    let _handle = yew::Renderer::<BrowserViewHarness>::with_root(root.clone().into()).render();

    // Wait for the toolbar search box (the listing fetch settles behind it).
    let mut input: Option<web_sys::HtmlInputElement> = None;
    for _ in 0..100 {
        if let Some(el) = root.query_selector("#fileSearch").unwrap() {
            input = Some(el.dyn_into().unwrap());
            break;
        }
        ticks(5).await;
    }
    let input = input.expect("search input never rendered");
    // The stubbed listing settles on macrotasks; wait for the item itself.
    for _ in 0..200 {
        if root
            .text_content()
            .unwrap_or_default()
            .contains("alpha.txt")
        {
            break;
        }
        sleep_ms(10).await;
    }
    let loaded = root.text_content().unwrap_or_default();
    assert!(
        loaded.contains("alpha.txt"),
        "stubbed listing never landed: {loaded}"
    );

    // A query with no matches in the loaded (truncated) prefix.
    input.set_value("zzz-no-match");
    input
        .dispatch_event(&web_sys::Event::new("input").unwrap())
        .unwrap();
    for _ in 0..200 {
        if root
            .text_content()
            .unwrap_or_default()
            .contains("没有匹配的文件或目录")
        {
            break;
        }
        sleep_ms(10).await;
    }
    let text = root.text_content().unwrap_or_default();
    restore_fetch();

    assert!(
        text.contains("没有匹配的文件或目录"),
        "search-empty state missing: {text}"
    );
    assert!(
        text.contains("仅显示前 2000 项"),
        "truncated banner must coexist with the search-empty state: {text}"
    );
}

/// Fetch stub for the README-at-bottom render: the listing carries a
/// mixed-case `ReadMe.MD`, and `/api/raw` answers a small markdown body.
const README_STUB_BODY: &str = r#"
const url = typeof input === 'string' ? input : input.url;
if (String(url).indexOf('/api/raw') !== -1) {
  return Promise.resolve(new Response('# 说明标题\n\nHello readme body', { status: 200, headers: { 'Content-Type': 'text/plain' } }));
}
if (String(url).indexOf('/api/list') !== -1) {
  return Promise.resolve(new Response(JSON.stringify({ path: '/', locked: false, lockedAt: null, truncated: false, items: [{ id: '1', name: 'notes.txt', kind: 'file', size: 1, modified: null, progress: null }, { id: '2', name: 'ReadMe.MD', kind: 'file', size: 42, modified: null, progress: null }] }), { status: 200, headers: { 'Content-Type': 'application/json' } }));
}
return Promise.resolve(new Response(JSON.stringify({ error: { code: 'not_found', message: 'nope' } }), { status: 404, headers: { 'Content-Type': 'application/json' } }));
"#;

fn install_readme_stub() {
    let window = web_sys::window().unwrap();
    let global = js_sys::global();
    let ctor: js_sys::Function =
        js_sys::Reflect::get(&global, &wasm_bindgen::JsValue::from("Function"))
            .unwrap()
            .dyn_into()
            .unwrap();
    let args = js_sys::Array::new();
    args.push(&wasm_bindgen::JsValue::from("input"));
    args.push(&wasm_bindgen::JsValue::from("init"));
    args.push(&wasm_bindgen::JsValue::from(README_STUB_BODY));
    let fetch_fn = js_sys::Reflect::construct(&ctor, &args).unwrap();
    let original = js_sys::Reflect::get(
        window.unchecked_ref(),
        &wasm_bindgen::JsValue::from("fetch"),
    )
    .unwrap();
    js_sys::Reflect::set(
        window.unchecked_ref(),
        &wasm_bindgen::JsValue::from("__origFetch"),
        &original,
    )
    .unwrap();
    js_sys::Reflect::set(
        window.unchecked_ref(),
        &wasm_bindgen::JsValue::from("fetch"),
        &fetch_fn,
    )
    .unwrap();
}

#[wasm_bindgen_test]
async fn readme_case_insensitive_renders_below_listing() {
    install_readme_stub();
    let root = root_with_id("browser-readme-root");
    let _handle = yew::Renderer::<BrowserViewHarness>::with_root(root.clone().into()).render();

    // The rendered README body lands after the raw fetch settles.
    for _ in 0..200 {
        if root
            .text_content()
            .unwrap_or_default()
            .contains("Hello readme body")
        {
            break;
        }
        sleep_ms(10).await;
    }
    let text = root.text_content().unwrap_or_default();
    restore_fetch();

    assert!(
        text.contains("Hello readme body"),
        "case-insensitive README.md must render below the listing: {text}"
    );
    assert!(
        text.contains("目录说明"),
        "README card chrome (tag) missing: {text}"
    );
}

/// Fetch stub for whole-drive search: `/api/list` succeeds normally, the
/// first `/api/search` answers "building", later polls answer ready with
/// one file under /Photos and the folder itself.
const SEARCH_STUB_BODY: &str = r#"
const url = String(typeof input === 'string' ? input : input.url);
if (url.indexOf('/api/search') !== -1) {
  window.__searchCalls = (window.__searchCalls || 0) + 1;
  if (window.__searchCalls === 1) {
    return Promise.resolve(new Response(JSON.stringify({ ready: false, building: true, error: null, items: [], truncated: false, indexComplete: true }), { status: 200, headers: { 'Content-Type': 'application/json' } }));
  }
  return Promise.resolve(new Response(JSON.stringify({ ready: true, building: false, error: null, truncated: false, indexComplete: true, items: [
    { id: 'f1', name: 'cat.jpg', kind: 'image', size: 10, modified: '2026-01-01T00:00:00Z', path: '/Photos/cat.jpg', progress: null },
    { id: 'f2', name: 'Photos', kind: 'folder', size: null, modified: null, path: '/Photos', progress: null }
  ] }), { status: 200, headers: { 'Content-Type': 'application/json' } }));
}
if (url.indexOf('/api/list') !== -1) {
  return Promise.resolve(new Response(JSON.stringify({ path: '/', locked: false, lockedAt: null, truncated: false, items: [{ id: '1', name: 'alpha.txt', kind: 'file', size: 1, modified: null, progress: null }] }), { status: 200, headers: { 'Content-Type': 'application/json' } }));
}
return Promise.resolve(new Response(JSON.stringify({ error: { code: 'not_found', message: 'nope' } }), { status: 404, headers: { 'Content-Type': 'application/json' } }));
"#;

fn install_search_stub() {
    let window = web_sys::window().unwrap();
    let global = js_sys::global();
    let ctor: js_sys::Function =
        js_sys::Reflect::get(&global, &wasm_bindgen::JsValue::from("Function"))
            .unwrap()
            .dyn_into()
            .unwrap();
    let args = js_sys::Array::new();
    args.push(&wasm_bindgen::JsValue::from("input"));
    args.push(&wasm_bindgen::JsValue::from("init"));
    args.push(&wasm_bindgen::JsValue::from(SEARCH_STUB_BODY));
    let fetch_fn = js_sys::Reflect::construct(&ctor, &args).unwrap();
    let original = js_sys::Reflect::get(
        window.unchecked_ref(),
        &wasm_bindgen::JsValue::from("fetch"),
    )
    .unwrap();
    js_sys::Reflect::set(
        window.unchecked_ref(),
        &wasm_bindgen::JsValue::from("__origFetch"),
        &original,
    )
    .unwrap();
    js_sys::Reflect::set(
        window.unchecked_ref(),
        &wasm_bindgen::JsValue::from("fetch"),
        &fetch_fn,
    )
    .unwrap();
}

#[wasm_bindgen_test]
async fn global_search_building_then_ready_shows_paths() {
    let window = web_sys::window().unwrap();
    let history = window.history().unwrap();
    history
        .push_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/?q=cat"))
        .unwrap();
    install_search_stub();

    let root = root_with_id("browser-global-search-root");
    let _handle = yew::Renderer::<BrowserViewHarness>::with_root(root.clone().into()).render();

    // Poll past the building answer (the component re-checks on a timer)
    // until the ready result rows land.
    for _ in 0..600 {
        if root
            .text_content()
            .unwrap_or_default()
            .contains("/Photos/cat.jpg")
        {
            break;
        }
        sleep_ms(10).await;
    }
    let text = root.text_content().unwrap_or_default();
    restore_fetch();
    history
        .push_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/"))
        .unwrap();

    assert!(
        text.contains("全盘搜索"),
        "global search heading missing: {text}"
    );
    assert!(
        text.contains("/Photos/cat.jpg"),
        "result rows must show the virtual path: {text}"
    );
    assert!(text.contains("cat.jpg"), "result name missing: {text}");
}
