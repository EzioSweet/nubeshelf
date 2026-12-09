#![cfg(target_arch = "wasm32")]

use wasm_bindgen_test::wasm_bindgen_test;

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use wasm_bindgen::JsCast;

use yew::prelude::*;

use one_go_frontend::components::viewer::audio_bar::AudioBar;
use one_go_frontend::components::viewer::video_player::VideoPlayer;
use one_go_frontend::components::viewer::viewer_overlay::ViewerOverlay;
use one_go_frontend::state::favorites::use_favorites_store;
use one_go_frontend::state::favorites::FavoritesStore;
use one_go_frontend::state::panel::{use_panel_store, PanelStore};
use one_go_frontend::types::{Item, ItemKind, Progress};

/// Yields one macrotask turn, letting Yew's scheduled render run.
///
/// A timer turn rather than a microtask turn: when a scheduler batch
/// crosses Yew's 16ms yield deadline (first `<video>`/`<audio>` creation
/// in headless Firefox can), the remaining renders/effects are deferred
/// to a `setTimeout`, and microtask-only yields would starve them
/// forever — the DOM would never commit and no effect would register.
async fn tick() {
    sleep_ms(1).await;
}

async fn ticks(n: usize) {
    for _ in 0..n {
        tick().await;
    }
}

/// A real-timer wait (a macrotask turn). Creating the first media element
/// can push Yew's scheduler batch past its 16ms yield deadline, deferring
/// effect registration/teardown to a `setTimeout` that the microtask-only
/// `ticks` never fire — so media mounts/closes settle through here.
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

fn dispatch_event(target: &web_sys::Element, kind: &str) {
    let event = web_sys::Event::new(kind).unwrap();
    target.dispatch_event(&event).unwrap();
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

fn dispatch_visibilitychange() {
    let event = web_sys::Event::new("visibilitychange").unwrap();
    web_sys::window()
        .unwrap()
        .document()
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

fn video_el(root: &web_sys::Element) -> web_sys::HtmlVideoElement {
    root.query_selector("video")
        .unwrap()
        .expect("video element missing")
        .dyn_into()
        .unwrap()
}

type PathSlot = Rc<RefCell<Option<Callback<String>>>>;

#[derive(Properties, PartialEq)]
struct VideoHarnessProps {
    start_path: String,
    slot: PathSlot,
    open_slot: Rc<RefCell<Option<Callback<()>>>>,
    progress: Option<Progress>,
}

#[function_component(VideoHarness)]
fn video_harness(props: &VideoHarnessProps) -> Html {
    let path = use_state_eq(|| props.start_path.clone());
    let open = use_state_eq(|| true);
    *props.slot.borrow_mut() = Some({
        let path = path.clone();
        Callback::from(move |next: String| path.set(next))
    });
    *props.open_slot.borrow_mut() = Some({
        let open = open.clone();
        Callback::from(move |_: ()| open.set(false))
    });
    html! {
        if *open {
            <VideoPlayer
                key={(*path).clone()}
                path={(*path).clone()}
                item_id={"id-clip.mp4".to_string()}
                progress={props.progress}
                admin_authenticated={false}
            />
        }
    }
}

#[wasm_bindgen_test]
async fn video_element_has_native_controls_and_no_autoplay() {
    let slot: PathSlot = Rc::new(RefCell::new(None));
    let open_slot: Rc<RefCell<Option<Callback<()>>>> = Rc::new(RefCell::new(None));
    let root = root_with_id("media-video-attribs-root");
    let handle = yew::Renderer::<VideoHarness>::with_root_and_props(
        root.clone().into(),
        VideoHarnessProps {
            start_path: "/相册/clip.mp4".to_string(),
            slot,
            open_slot,
            progress: None,
        },
    )
    .render();
    ticks(20).await;

    let video = video_el(&root);
    let el: web_sys::Element = video.clone().into();
    assert!(el.has_attribute("controls"), "native controls required");
    assert!(el.has_attribute("playsinline"), "playsinline required");
    let controlslist = el.get_attribute("controlslist").unwrap_or_default();
    assert!(
        controlslist.contains("nodownload"),
        "download must be suppressed via controlslist=nodownload: {controlslist}"
    );
    assert!(!el.has_attribute("autoplay"), "no autoplay attribute");
    assert!(!video.autoplay(), "autoplay property must be false");
    let src = el.get_attribute("src").unwrap_or_default();
    assert!(
        src.contains("/api/stream") && src.contains("clip.mp4"),
        "video must stream via /api/stream: {src}"
    );
    assert!(
        !src.contains("/api/preview"),
        "media must not use the PDF-only /api/preview: {src}"
    );
    assert_eq!(
        el.get_attribute("preload").as_deref(),
        Some("metadata"),
        "preload=metadata keeps the open cheap and resume-ready"
    );
    handle.destroy();
    ticks(10).await;
}

#[wasm_bindgen_test]
async fn video_error_text_clears_when_playback_recovers() {
    let slot: PathSlot = Rc::new(RefCell::new(None));
    let open_slot: Rc<RefCell<Option<Callback<()>>>> = Rc::new(RefCell::new(None));
    let root = root_with_id("media-video-recover-root");
    let handle = yew::Renderer::<VideoHarness>::with_root_and_props(
        root.clone().into(),
        VideoHarnessProps {
            start_path: "/相册/clip.mp4".to_string(),
            slot,
            open_slot,
            progress: None,
        },
    )
    .render();
    ticks(20).await;

    let video = video_el(&root);
    let el: web_sys::Element = video.clone().into();
    dispatch_event(&el, "error");
    ticks(20).await;
    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("视频无法播放"),
        "error must be stated after an error event: {text}"
    );

    // A later successful play is the recovery: the error text must go, not
    // stick beside a playing video.
    dispatch_event(&el, "play");
    ticks(20).await;
    let text = root.text_content().unwrap_or_default();
    assert!(
        !text.contains("视频无法播放"),
        "error text must clear on play: {text}"
    );
    handle.destroy();
    ticks(10).await;
}

#[wasm_bindgen_test]
async fn audio_error_text_clears_when_playback_recovers() {
    let slot: PathSlot = Rc::new(RefCell::new(None));
    let closes = Rc::new(Cell::new(0usize));
    let root = root_with_id("media-audio-recover-root");
    let handle = yew::Renderer::<AudioHarness>::with_root_and_props(
        root.clone().into(),
        AudioHarnessProps {
            start_path: "/相册/song.mp3".to_string(),
            slot,
            closes,
        },
    )
    .render();
    ticks(20).await;

    let audio = root
        .query_selector("audio")
        .unwrap()
        .expect("audio element missing");
    dispatch_event(&audio, "error");
    ticks(20).await;
    let text = root.text_content().unwrap_or_default();
    assert!(text.contains("无法播放"), "error must show after an error event: {text}");

    dispatch_event(&audio, "play");
    ticks(20).await;
    let text = root.text_content().unwrap_or_default();
    assert!(!text.contains("无法播放"), "error text must clear on play: {text}");
    handle.destroy();
    ticks(10).await;
}

#[wasm_bindgen_test]
async fn loadedmetadata_resumes_exactly_once() {
    let slot: PathSlot = Rc::new(RefCell::new(None));
    let open_slot: Rc<RefCell<Option<Callback<()>>>> = Rc::new(RefCell::new(None));
    let root = root_with_id("media-resume-root");
    let handle = yew::Renderer::<VideoHarness>::with_root_and_props(
        root.clone().into(),
        VideoHarnessProps {
            start_path: "/相册/clip.mp4".to_string(),
            slot,
            open_slot,
            progress: Some(Progress {
                position_ms: 30_000,
                duration_ms: 100_000,
            }),
        },
    )
    .render();
    ticks(20).await;

    let video = video_el(&root);
    let el: web_sys::Element = video.clone().into();
    dispatch_event(&el, "loadedmetadata");
    ticks(20).await;
    let after_first = video.current_time();
    assert!(
        (after_first - 30.0).abs() < 0.5,
        "first loadedmetadata must resume-seek to the saved position, got {after_first}"
    );

    // Move the clock somewhere else, then fire loadedmetadata again: a
    // second resume seek would yank the viewer back to 30s.
    video.set_current_time(5.0);
    ticks(5).await;
    let moved = video.current_time();
    dispatch_event(&el, "loadedmetadata");
    ticks(20).await;
    assert!(
        (video.current_time() - moved).abs() < 0.5,
        "second loadedmetadata must not re-seek (was {moved}, now {})",
        video.current_time()
    );
    handle.destroy();
    ticks(10).await;
}

#[wasm_bindgen_test]
async fn path_change_leaves_exactly_one_media_element() {
    let slot: PathSlot = Rc::new(RefCell::new(None));
    let open_slot: Rc<RefCell<Option<Callback<()>>>> = Rc::new(RefCell::new(None));
    let root = root_with_id("media-path-root");
    let handle = yew::Renderer::<VideoHarness>::with_root_and_props(
        root.clone().into(),
        VideoHarnessProps {
            start_path: "/相册/clip.mp4".to_string(),
            slot: slot.clone(),
            open_slot,
            progress: None,
        },
    )
    .render();
    ticks(20).await;
    assert_eq!(
        root.query_selector_all("video").unwrap().length(),
        1,
        "one video before the switch"
    );

    let set_path = slot.borrow().clone().expect("path slot captured");
    set_path.emit("/相册/other.mp4".to_string());
    ticks(30).await;

    let videos = root.query_selector_all("video").unwrap();
    assert_eq!(videos.length(), 1, "switching files must leave one <video>");
    let only: web_sys::Element = videos.item(0).unwrap().dyn_into().unwrap();
    let src = only.get_attribute("src").unwrap_or_default();
    assert!(
        src.contains("other.mp4"),
        "the surviving element must be the new file: {src}"
    );
    handle.destroy();
    ticks(10).await;
}

#[wasm_bindgen_test]
async fn close_pauses_and_drops_visibility_and_key_listeners() {
    let slot: PathSlot = Rc::new(RefCell::new(None));
    let open_slot: Rc<RefCell<Option<Callback<()>>>> = Rc::new(RefCell::new(None));
    let root = root_with_id("media-close-root");
    let handle = yew::Renderer::<VideoHarness>::with_root_and_props(
        root.clone().into(),
        VideoHarnessProps {
            start_path: "/相册/clip.mp4".to_string(),
            slot,
            open_slot: open_slot.clone(),
            progress: Some(Progress {
                position_ms: 30_000,
                duration_ms: 100_000,
            }),
        },
    )
    .render();
    ticks(20).await;

    let video = video_el(&root);
    assert!(video.paused(), "no autoplay: element starts paused");

    let close = open_slot.borrow().clone().expect("open slot captured");
    close.emit(());
    ticks(30).await;
    // Teardown (report-then-pause) is an effect cleanup: settle through a
    // macrotask so a scheduler yield cannot defer it past the asserts.
    sleep_ms(50).await;

    assert!(
        root.query_selector("video").unwrap().is_none(),
        "close must remove the media element"
    );
    assert!(video.paused(), "close must pause the element");
    // Any leaked visibility/key listener would fire into the dead
    // component here; it must be inert (no panic, nothing reappears).
    dispatch_visibilitychange();
    dispatch_keydown("Escape");
    ticks(20).await;
    assert!(root.query_selector("video").unwrap().is_none());
    handle.destroy();
    ticks(10).await;
}

/// The overlay shape in miniature, for the key-ownership assertions.
#[derive(Properties, PartialEq)]
struct OverlayHarnessProps {
    items: Vec<Item>,
    start_path: String,
    nav: Rc<RefCell<Vec<String>>>,
    closes: Rc<Cell<usize>>,
    panels: Rc<RefCell<Option<PanelStore>>>,
}

#[function_component(OverlayHarness)]
fn overlay_harness(props: &OverlayHarnessProps) -> Html {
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
    html! {
        <ContextProvider<FavoritesStore> context={favorites}>
            <ContextProvider<PanelStore> context={panels}>
                if *open {
                    <ViewerOverlay
                        path={(*path).clone()}
                        dir={"/相册".to_string()}
                        items={props.items.clone()}
                        admin_authenticated={false}
                        {on_navigate}
                        {on_close}
                    />
                }
            </ContextProvider<PanelStore>>
        </ContextProvider<FavoritesStore>>
    }
}

fn mount_overlay(
    id: &str,
    items: Vec<Item>,
    start_path: &str,
) -> (
    web_sys::Element,
    Rc<RefCell<Vec<String>>>,
    Rc<Cell<usize>>,
    yew::AppHandle<OverlayHarness>,
) {
    let nav: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let closes = Rc::new(Cell::new(0usize));
    let panels: Rc<RefCell<Option<PanelStore>>> = Rc::new(RefCell::new(None));
    let root = root_with_id(id);
    let handle = yew::Renderer::<OverlayHarness>::with_root_and_props(
        root.clone().into(),
        OverlayHarnessProps {
            items,
            start_path: start_path.to_string(),
            nav: nav.clone(),
            closes: closes.clone(),
            panels,
        },
    )
    .render();
    (root, nav, closes, handle)
}

#[wasm_bindgen_test]
async fn arrow_keys_do_not_step_images_over_video_or_audio() {
    let items = vec![
        item("a.jpg", ItemKind::Image),
        item("clip.mp4", ItemKind::Video),
        item("song.mp3", ItemKind::Audio),
        item("b.jpg", ItemKind::Image),
    ];

    // Over a video, the arrows belong to the player, never to image paging.
    let (root, nav, closes, handle) =
        mount_overlay("media-arrows-video-root", items.clone(), "/相册/clip.mp4");
    ticks(20).await;
    assert!(
        root.query_selector("video").unwrap().is_some(),
        "video missing"
    );
    dispatch_keydown("ArrowRight");
    dispatch_keydown("ArrowLeft");
    ticks(20).await;
    assert_eq!(
        *nav.borrow(),
        Vec::<String>::new(),
        "video arrows must not navigate images"
    );
    assert!(
        root.query_selector("video").unwrap().is_some(),
        "video must survive arrow keys"
    );
    // Effect registration may have been deferred by a scheduler yield on
    // the first <video> creation (see `sleep_ms`).
    sleep_ms(50).await;
    dispatch_keydown("Escape");
    ticks(20).await;
    sleep_ms(50).await;
    assert_eq!(closes.get(), 1, "Escape still closes the video preview");
    assert_eq!(body_overflow(), "", "video close restores scroll");
    handle.destroy();
    ticks(10).await;

    // Over the audio bar the same guard holds, and the bar never locks.
    let (root, nav, closes, handle) =
        mount_overlay("media-arrows-audio-root", items, "/相册/song.mp3");
    ticks(20).await;
    let audio = root
        .query_selector("audio")
        .unwrap()
        .expect("audio element missing");
    let src = audio.get_attribute("src").unwrap_or_default();
    assert!(
        src.contains("/api/stream") && src.contains("song.mp3") && !src.contains("/api/preview"),
        "audio must stream via /api/stream: {src}"
    );
    assert!(
        body_overflow() != "hidden",
        "audio bar must leave the page scrollable"
    );
    dispatch_keydown("ArrowRight");
    ticks(20).await;
    assert_eq!(
        *nav.borrow(),
        Vec::<String>::new(),
        "audio arrows must not navigate images"
    );
    sleep_ms(50).await;
    dispatch_keydown("Escape");
    ticks(20).await;
    assert_eq!(closes.get(), 1, "Escape closes the audio bar");
    handle.destroy();
    ticks(10).await;
}

#[derive(Properties, PartialEq)]
struct AudioHarnessProps {
    start_path: String,
    slot: PathSlot,
    closes: Rc<Cell<usize>>,
}

#[function_component(AudioHarness)]
fn audio_harness(props: &AudioHarnessProps) -> Html {
    let favorites = use_favorites_store();
    let panels = use_panel_store();
    let path = use_state_eq(|| props.start_path.clone());
    *props.slot.borrow_mut() = Some({
        let path = path.clone();
        Callback::from(move |next: String| path.set(next))
    });
    let closes = props.closes.clone();
    let on_close = Callback::from(move |_: ()| closes.set(closes.get() + 1));
    html! {
        <ContextProvider<FavoritesStore> context={favorites}>
            <ContextProvider<PanelStore> context={panels}>
                <AudioBar
                    key={(*path).clone()}
                    path={(*path).clone()}
                    name={"song.mp3".to_string()}
                    item_id={"id-song.mp3".to_string()}
                    progress={None}
                    admin_authenticated={false}
                    on_close={on_close}
                />
            </ContextProvider<PanelStore>>
        </ContextProvider<FavoritesStore>>
    }
}

#[wasm_bindgen_test]
async fn audio_bar_has_no_autoplay_and_close_button_closes() {
    let slot: PathSlot = Rc::new(RefCell::new(None));
    let closes = Rc::new(Cell::new(0usize));
    let root = root_with_id("media-audio-root");
    let handle = yew::Renderer::<AudioHarness>::with_root_and_props(
        root.clone().into(),
        AudioHarnessProps {
            start_path: "/相册/song.mp3".to_string(),
            slot: slot.clone(),
            closes: closes.clone(),
        },
    )
    .render();
    ticks(20).await;

    let audio: web_sys::HtmlAudioElement = root
        .query_selector("audio")
        .unwrap()
        .expect("audio element missing")
        .dyn_into()
        .unwrap();
    let el: web_sys::Element = audio.clone().into();
    assert!(!el.has_attribute("autoplay"), "no autoplay attribute");
    assert!(!audio.autoplay(), "autoplay property must be false");
    assert_eq!(el.get_attribute("preload").as_deref(), Some("metadata"));
    let text = root.text_content().unwrap_or_default();
    assert!(text.contains("song.mp3"), "track name missing: {text}");
    assert!(text.contains("下载"), "download link missing: {text}");
    assert!(text.contains("关闭"), "close button missing: {text}");

    // Switching tracks in place leaves exactly one <audio>, re-keyed.
    let set_path = slot.borrow().clone().expect("path slot captured");
    set_path.emit("/相册/next.mp3".to_string());
    ticks(30).await;
    let audios = root.query_selector_all("audio").unwrap();
    assert_eq!(audios.length(), 1, "switching tracks must leave one <audio>");
    let only: web_sys::Element = audios.item(0).unwrap().dyn_into().unwrap();
    let src = only.get_attribute("src").unwrap_or_default();
    assert!(
        src.contains("next.mp3"),
        "the surviving element must be the new track: {src}"
    );

    // The bar's own 关闭 button reports the close.
    let buttons = root.query_selector_all("button").unwrap();
    let mut clicked = false;
    for i in 0..buttons.length() {
        let button: web_sys::Element = buttons.item(i).unwrap().dyn_into().unwrap();
        if button.get_attribute("title").as_deref() == Some("关闭（Esc）") {
            button
                .dyn_into::<web_sys::HtmlElement>()
                .unwrap()
                .click();
            clicked = true;
            break;
        }
    }
    assert!(clicked, "bar close button missing");
    ticks(10).await;
    assert_eq!(closes.get(), 1, "close button must emit on_close once");
    handle.destroy();
    ticks(10).await;
}
