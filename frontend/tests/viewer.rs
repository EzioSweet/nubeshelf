#![cfg(target_arch = "wasm32")]

use wasm_bindgen_test::wasm_bindgen_test;

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use wasm_bindgen::JsCast;

use yew::prelude::*;

use one_go_frontend::components::favorites_panel::FavoritesPanel;
use one_go_frontend::components::state_panel::{StatePanel, StateRow};
use one_go_frontend::components::viewer::viewer_overlay::ViewerOverlay;
use one_go_frontend::state::favorites::{use_favorites_store, FavoritesStore};
use one_go_frontend::state::panel::{use_panel_store, PanelKind, PanelStore};
use one_go_frontend::styles::GlobalTheme;
use one_go_frontend::types::{Item, ItemKind};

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

async fn sleep_ms(ms: i32) {
    use std::task::{Poll, Waker};
    use wasm_bindgen::closure::Closure;
    struct State {
        done: bool,
        waker: Option<Waker>,
    }
    let state = Rc::new(RefCell::new(State {
        done: false,
        waker: None,
    }));
    let timer_state = state.clone();
    let on_timeout = Closure::once(move || {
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
        let mut state = state.borrow_mut();
        if state.done {
            Poll::Ready(())
        } else {
            state.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    })
    .await;
}

fn root_with_id(id: &str) -> web_sys::Element {
    let document = web_sys::window().unwrap().document().unwrap();
    let root = document.create_element("div").unwrap();
    root.set_id(id);
    document.body().unwrap().append_child(&root).unwrap();
    root
}

fn click(el: &web_sys::Element) {
    el.clone()
        .dyn_into::<web_sys::HtmlElement>()
        .unwrap()
        .click();
}

fn dispatch_keydown(key: &str) {
    let init = web_sys::KeyboardEventInit::new();
    init.set_key(key);
    init.set_bubbles(true);
    let event =
        web_sys::KeyboardEvent::new_with_keyboard_event_init_dict("keydown", &init).unwrap();
    web_sys::window()
        .unwrap()
        .document()
        .unwrap()
        .body()
        .unwrap()
        .dispatch_event(&event)
        .unwrap();
}

fn body_overflow() -> String {
    web_sys::window()
        .unwrap()
        .document()
        .unwrap()
        .body()
        .unwrap()
        .style()
        .get_property_value("overflow")
        .unwrap_or_default()
}

fn item(name: &str, kind: ItemKind) -> Item {
    Item {
        id: format!("id-{name}"),
        name: name.to_string(),
        kind,
        size: Some(10),
        modified: Some("2024-06-01T00:00:00Z".to_string()),
        progress: None,
    }
}

fn image_items() -> Vec<Item> {
    vec![
        item("a.jpg", ItemKind::Image),
        item("b.jpg", ItemKind::Image),
        item("movie.mp4", ItemKind::Video),
        item("c.jpg", ItemKind::Image),
    ]
}

#[derive(Properties, PartialEq)]
struct HarnessProps {
    items: Vec<Item>,
    start_path: String,
    admin: bool,
    nav: Rc<RefCell<Vec<String>>>,
    closes: Rc<Cell<usize>>,
    panels: Rc<RefCell<Option<PanelStore>>>,
}

/// The `BrowserView` shape in miniature: `?preview=` held in state, a
/// navigate writes it back (replace), a close unmounts the overlay.
#[function_component(Harness)]
fn harness(props: &HarnessProps) -> Html {
    let favorites = use_favorites_store();
    let panels = use_panel_store();
    *props.panels.borrow_mut() = Some(panels.clone());

    let path = use_state_eq(|| props.start_path.clone());
    let open = use_state_eq(|| true);

    let on_navigate = {
        let nav = props.nav.clone();
        let path = path.clone();
        Callback::from(move |next: String| {
            nav.borrow_mut().push(next.clone());
            path.set(next);
        })
    };
    let on_close = {
        let closes = props.closes.clone();
        let open = open.clone();
        Callback::from(move |_| {
            closes.set(closes.get() + 1);
            open.set(false);
        })
    };
    let close_panel = {
        let panels = panels.clone();
        Callback::from(move |_| panels.close())
    };
    let open_row = Callback::from(|_row: StateRow| {});

    html! {
        <ContextProvider<FavoritesStore> context={favorites}>
            <ContextProvider<PanelStore> context={panels.clone()}>
                if *open {
                    <ViewerOverlay
                        path={(*path).clone()}
                        dir={"/相册".to_string()}
                        items={props.items.clone()}
                        admin_authenticated={props.admin}
                        {on_navigate}
                        {on_close}
                    />
                }
                <FavoritesPanel open={panels.is_open(PanelKind::Favorites)} on_close={close_panel} on_open={open_row} />
            </ContextProvider<PanelStore>>
        </ContextProvider<FavoritesStore>>
    }
}

fn mount_harness(
    id: &str,
    items: Vec<Item>,
    start_path: &str,
    admin: bool,
) -> (
    web_sys::Element,
    Rc<RefCell<Vec<String>>>,
    Rc<Cell<usize>>,
    Rc<RefCell<Option<PanelStore>>>,
    yew::AppHandle<Harness>,
) {
    let nav: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let closes = Rc::new(Cell::new(0usize));
    let panels: Rc<RefCell<Option<PanelStore>>> = Rc::new(RefCell::new(None));
    let root = root_with_id(id);
    let handle = yew::Renderer::<Harness>::with_root_and_props(
        root.clone().into(),
        HarnessProps {
            items,
            start_path: start_path.to_string(),
            admin,
            nav: nav.clone(),
            closes: closes.clone(),
            panels: panels.clone(),
        },
    )
    .render();
    (root, nav, closes, panels, handle)
}

fn img_src(root: &web_sys::Element) -> String {
    root.query_selector("img")
        .unwrap()
        .expect("viewer img missing")
        .get_attribute("src")
        .unwrap_or_default()
}

fn button_by_title(root: &web_sys::Element, needle: &str) -> web_sys::Element {
    let buttons = root.query_selector_all("button").unwrap();
    for i in 0..buttons.length() {
        let el: web_sys::Element = buttons.item(i).unwrap().dyn_into().unwrap();
        if el
            .get_attribute("title")
            .unwrap_or_default()
            .contains(needle)
        {
            return el;
        }
    }
    panic!(
        "no button with title containing {needle:?} in: {}",
        root.text_content().unwrap_or_default()
    );
}

#[wasm_bindgen_test]
async fn image_buttons_and_keyboard_replace_through_same_sequence() {
    let (root, nav, _closes, _panels, handle) =
        mount_harness("viewer-seq-root", image_items(), "/相册/a.jpg", false);
    ticks(20).await;

    let src = img_src(&root);
    assert!(
        src.contains("/api/stream") && src.contains("a.jpg"),
        "image must come from /api/stream: {src}"
    );
    let text = root.text_content().unwrap_or_default();
    assert!(text.contains("1 / 3"), "position caption missing: {text}");

    // The on-screen next chevron steps to the next *image*, skipping the video.
    click(&button_by_title(&root, "下一张"));
    ticks(20).await;
    assert_eq!(*nav.borrow(), vec!["/相册/b.jpg".to_string()]);
    assert!(
        img_src(&root).contains("b.jpg"),
        "img did not step: {}",
        img_src(&root)
    );

    // Keyboard ArrowRight takes the same replace path, wrapping at the end.
    dispatch_keydown("ArrowRight");
    ticks(20).await;
    dispatch_keydown("ArrowRight");
    ticks(20).await;
    assert_eq!(
        *nav.borrow(),
        vec![
            "/相册/b.jpg".to_string(),
            "/相册/c.jpg".to_string(),
            "/相册/a.jpg".to_string()
        ],
        "keyboard must wrap c -> a through the same sequence"
    );

    // ArrowLeft wraps backwards off the first image.
    dispatch_keydown("ArrowLeft");
    ticks(20).await;
    assert_eq!(nav.borrow().last().map(String::as_str), Some("/相册/c.jpg"));
    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("3 / 3"),
        "position after wrap missing: {text}"
    );
    handle.destroy();
    ticks(10).await;
}

#[wasm_bindgen_test]
async fn escape_closes_and_restores_scroll() {
    // A previous test may have left the body locked if it forgot a close;
    // start from the stylesheet default this test owns.
    let _ = body_overflow();
    let (root, _nav, closes, _panels, handle) =
        mount_harness("viewer-esc-root", image_items(), "/相册/a.jpg", false);
    ticks(20).await;
    assert_eq!(body_overflow(), "hidden", "framed preview must lock scroll");

    dispatch_keydown("Escape");
    ticks(20).await;
    assert_eq!(closes.get(), 1, "Escape must close the preview once");
    assert!(
        root.query_selector("section[aria-label=\"a.jpg\"]")
            .unwrap()
            .is_none(),
        "overlay frame must unmount on close"
    );
    assert_eq!(
        body_overflow(),
        "",
        "body overflow must be restored after unmount"
    );
    handle.destroy();
    ticks(10).await;
}

#[wasm_bindgen_test]
async fn scrim_closes_and_restores_scroll() {
    let (root, _nav, closes, _panels, handle) =
        mount_harness("viewer-scrim-root", image_items(), "/相册/a.jpg", false);
    ticks(20).await;
    assert_eq!(body_overflow(), "hidden");

    let scrim = root
        .query_selector(".scrim")
        .unwrap()
        .expect("scrim missing");
    click(&scrim);
    ticks(20).await;
    assert_eq!(closes.get(), 1, "scrim click must close the preview");
    assert!(root
        .query_selector("section[aria-label=\"a.jpg\"]")
        .unwrap()
        .is_none());
    assert_eq!(body_overflow(), "", "scroll must unlock after scrim close");
    handle.destroy();
    ticks(10).await;
}

#[wasm_bindgen_test]
async fn audio_bar_does_not_lock_scroll_but_escape_closes() {
    let items = vec![item("song.mp3", ItemKind::Audio)];
    let (root, _nav, closes, _panels, handle) =
        mount_harness("viewer-audio-root", items, "/相册/song.mp3", false);
    ticks(20).await;
    // Same scheduler-yield settle as the video test: the first media
    // element can defer effect registration past the microtask ticks.
    sleep_ms(50).await;

    assert!(
        root.query_selector("audio").unwrap().is_some(),
        "audio element missing"
    );
    let text = root.text_content().unwrap_or_default();
    assert!(text.contains("song.mp3"), "track name missing: {text}");
    assert_ne!(
        body_overflow(),
        "hidden",
        "audio bar must leave the page scrollable"
    );

    dispatch_keydown("Escape");
    ticks(20).await;
    assert_eq!(closes.get(), 1, "Escape must still close the audio bar");
    handle.destroy();
    ticks(10).await;
}

#[wasm_bindgen_test]
async fn video_player_is_framed_and_locks_scroll() {
    let items = vec![item("clip.mp4", ItemKind::Video)];
    let (root, _nav, closes, _panels, handle) =
        mount_harness("viewer-video-root", items, "/相册/clip.mp4", false);
    ticks(20).await;
    // A macrotask turn: creating the first <video> can push Yew's scheduler
    // batch past its 16ms yield deadline, deferring effect registration
    // (the Escape listener, the scroll lock) to a setTimeout the
    // microtask-only ticks never fire.
    sleep_ms(50).await;

    assert!(
        root.query_selector("video").unwrap().is_some(),
        "video element missing"
    );
    assert!(
        root.query_selector("section[aria-label=\"clip.mp4\"]")
            .unwrap()
            .is_some(),
        "video player must sit in the framed overlay"
    );

    dispatch_keydown("Escape");
    ticks(20).await;
    sleep_ms(50).await;
    assert_eq!(closes.get(), 1);
    assert_eq!(body_overflow(), "", "video close must restore scroll");
    handle.destroy();
    ticks(10).await;
}

#[wasm_bindgen_test]
async fn heart_disabled_when_listing_has_no_item_id() {
    // The preview path names a file this listing does not hold (a deep link):
    // the suffix still picks the lightbox, but there is no id to key a
    // favourite on, so the heart renders disabled rather than hidden.
    let items = vec![item("b.jpg", ItemKind::Image)];
    let (root, _nav, _closes, _panels, handle) =
        mount_harness("viewer-heart-root", items, "/相册/a.jpg", true);
    ticks(20).await;

    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("图片"),
        "suffix fallback kind missing: {text}"
    );
    let heart = root
        .query_selector("button[aria-label=\"这个文件还不能收藏\"]")
        .unwrap()
        .expect("disabled heart missing");
    let heart: web_sys::HtmlButtonElement = heart.dyn_into().unwrap();
    assert!(heart.disabled(), "id-less heart must be disabled");
    handle.destroy();
    ticks(10).await;
}

#[wasm_bindgen_test]
async fn escape_closes_panel_not_preview() {
    let (root, _nav, closes, panels_slot, handle) =
        mount_harness("viewer-esc-layer-root", image_items(), "/相册/a.jpg", false);
    ticks(20).await;
    assert!(root
        .query_selector("section[aria-label=\"a.jpg\"]")
        .unwrap()
        .is_some());

    // Open the panel while the preview is up (the audio-bar flow reaches
    // the same coexistence with no scrim in the way). The old product's
    // rule — kept here — is explicit deferral: the panel owns Escape even
    // though the overlay's z-index is higher, so the first press closes
    // only the panel and the preview stays.
    let panels = panels_slot
        .borrow()
        .as_ref()
        .expect("panels captured")
        .clone();
    panels.toggle(PanelKind::Favorites);
    ticks(20).await;
    assert!(root
        .query_selector("section[aria-label=\"收藏\"]")
        .unwrap()
        .is_some());
    assert_eq!(panels.current(), Some(PanelKind::Favorites));

    dispatch_keydown("Escape");
    ticks(20).await;
    assert_eq!(closes.get(), 0, "first Escape must not close the preview");
    assert!(
        root.query_selector("section[aria-label=\"a.jpg\"]")
            .unwrap()
            .is_some(),
        "preview must stay open behind the panel"
    );
    assert_eq!(
        panels.current(),
        None,
        "first Escape closes the panel that owns the key"
    );
    assert!(root
        .query_selector("section[aria-label=\"收藏\"]")
        .unwrap()
        .is_none());

    dispatch_keydown("Escape");
    ticks(20).await;
    assert_eq!(closes.get(), 1, "second Escape closes the preview");
    assert!(
        root.query_selector("section[aria-label=\"a.jpg\"]")
            .unwrap()
            .is_none(),
        "preview must be gone after the panel has closed"
    );
    handle.destroy();
    ticks(10).await;
}

fn computed_z_index(el: &web_sys::Element) -> i32 {
    let style = web_sys::window()
        .unwrap()
        .get_computed_style(el)
        .unwrap()
        .expect("computed style missing");
    style
        .get_property_value("z-index")
        .unwrap_or_default()
        .trim()
        .parse()
        .unwrap_or(i32::MIN)
}

#[derive(Properties, PartialEq)]
struct LayerHarnessProps {}

#[function_component(LayerHarness)]
fn layer_harness(_props: &LayerHarnessProps) -> Html {
    let favorites = use_favorites_store();
    let panels = use_panel_store();
    html! {
        <ContextProvider<FavoritesStore> context={favorites}>
            <ContextProvider<PanelStore> context={panels}>
                <GlobalTheme />
                <header class="topbar"><span>{ "one-go" }</span></header>
                <StatePanel
                    kind={PanelKind::Favorites}
                    rows={Vec::<StateRow>::new()}
                    loading={false}
                    loaded={true}
                    error={String::new()}
                    empty_text={"还没有收藏任何文件。".to_string()}
                    on_close={Callback::from(|_| {})}
                    on_open={Callback::from(|_row: StateRow| {})}
                />
                <ViewerOverlay
                    path={"/相册/a.jpg".to_string()}
                    dir={"/相册".to_string()}
                    items={vec![item("a.jpg", ItemKind::Image)]}
                    admin_authenticated={false}
                    on_navigate={Callback::from(|_: String| {})}
                    on_close={Callback::from(|_| {})}
                />
            </ContextProvider<PanelStore>>
        </ContextProvider<FavoritesStore>>
    }
}

#[wasm_bindgen_test]
async fn layer_order_overlay_above_topbar_above_panel() {
    let root = root_with_id("viewer-layer-root");
    let _handle = yew::Renderer::<LayerHarness>::with_root_and_props(
        root.clone().into(),
        LayerHarnessProps {},
    )
    .render();
    ticks(30).await;

    let topbar = root
        .query_selector(".topbar")
        .unwrap()
        .expect("topbar missing");
    let panel = root
        .query_selector("section[aria-label=\"收藏\"]")
        .unwrap()
        .expect("panel missing");
    let frame = root
        .query_selector("section[aria-label=\"a.jpg\"]")
        .unwrap()
        .expect("viewer frame missing");
    let scrim = root
        .query_selector(".scrim")
        .unwrap()
        .expect("scrim missing");

    let topbar_z = computed_z_index(&topbar);
    let panel_z = computed_z_index(&panel);
    let frame_z = computed_z_index(&frame);
    let scrim_z = computed_z_index(&scrim);
    assert_eq!(frame_z, 20, "viewer frame layer changed");
    assert_eq!(scrim_z, 20, "viewer scrim layer changed");
    assert_eq!(topbar_z, 16, "topbar layer changed");
    assert_eq!(panel_z, 15, "panel layer changed");
    assert!(
        frame_z > topbar_z && topbar_z > panel_z,
        "overlay > topbar > panel required, got frame={frame_z} topbar={topbar_z} panel={panel_z}"
    );
    _handle.destroy();
    ticks(10).await;
}

#[wasm_bindgen_test]
async fn pdf_iframe_uses_preview_url() {
    let items = vec![item("doc.pdf", ItemKind::File)];
    let (root, _nav, _closes, _panels, handle) =
        mount_harness("viewer-pdf-root", items, "/相册/doc.pdf", false);
    ticks(20).await;

    let iframe = root
        .query_selector("iframe")
        .unwrap()
        .expect("pdf iframe missing");
    let src = iframe.get_attribute("src").unwrap_or_default();
    assert!(
        src.contains("/api/preview") && src.contains("doc.pdf"),
        "PDF must load through /api/preview: {src}"
    );
    let text = root.text_content().unwrap_or_default();
    assert!(text.contains("PDF"), "PDF caption missing: {text}");

    // Close it so its scroll lock does not leak into the next test.
    dispatch_keydown("Escape");
    ticks(20).await;
    assert_eq!(body_overflow(), "");
    handle.destroy();
    ticks(10).await;
}

#[wasm_bindgen_test]
async fn text_preview_loads_then_reports_failure_honestly() {
    let items = vec![item("notes.txt", ItemKind::File)];
    let (root, _nav, _closes, _panels, handle) =
        mount_harness("viewer-text-root", items, "/相册/notes.txt", false);
    ticks(20).await;

    // The test server has no /api/raw, so the fetch settles as a failure the
    // panel states in words (never a spinner forever, never markup).
    let mut settled = false;
    for _ in 0..50 {
        sleep_ms(100).await;
        let text = root.text_content().unwrap_or_default();
        if text.contains("请求失败") || text.contains("读取失败") || text.contains("文件过大")
        {
            settled = true;
            break;
        }
    }
    assert!(
        settled,
        "text preview never settled: {}",
        root.text_content().unwrap_or_default()
    );

    dispatch_keydown("Escape");
    ticks(20).await;
    assert_eq!(body_overflow(), "");
    handle.destroy();
    ticks(10).await;
}
