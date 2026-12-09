#![cfg(target_arch = "wasm32")]

use wasm_bindgen::JsCast;
use wasm_bindgen_test::wasm_bindgen_test;

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

use std::cell::RefCell;
use std::rc::Rc;

use yew::prelude::*;
use yew_router::prelude::*;

use one_go_frontend::components::breadcrumb::Breadcrumb;
use one_go_frontend::components::file_list::FileList;
use one_go_frontend::components::lock_modal::LockModal;
use one_go_frontend::lib::view_mode::ViewMode;
use one_go_frontend::types::{Item, ItemKind};
use one_go_frontend::views::browser_view::{ViewModeToggle, ViewModeToggleProps};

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
    html! {
        <FileList items={props.items.clone()} dir="/相册" mode={props.mode}
            truncated={props.truncated} {on_open} />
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
                mode={*mode} {on_open} />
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
