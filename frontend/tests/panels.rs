#![cfg(target_arch = "wasm32")]

use wasm_bindgen_test::wasm_bindgen_test;

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::task::{Poll, Waker};

use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;

use yew::prelude::*;

use one_go_frontend::components::favorite_button::FavoriteButton;
use one_go_frontend::components::favorites_panel::FavoritesPanel;
use one_go_frontend::components::lock_modal::LockModal;
use one_go_frontend::components::recent_panel::RecentPanel;
use one_go_frontend::components::state_panel::{StatePanel, StateRow};
use one_go_frontend::state::favorites::{use_favorites_store, FavoritesStore};
use one_go_frontend::state::panel::{panel_target, use_panel_store, PanelKind, PanelStore};
use one_go_frontend::styles::GlobalTheme;
use one_go_frontend::types::{Favorite, ItemSnapshot};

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

/// Sleeps for `ms` of real time (a macrotask), so network fetches can settle.
async fn sleep_ms(ms: i32) {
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

fn heart_button(root: &web_sys::Element) -> web_sys::HtmlButtonElement {
    root.query_selector("button[aria-label]")
        .unwrap()
        .expect("heart button missing")
        .dyn_into()
        .unwrap()
}

fn snapshot_a() -> ItemSnapshot {
    ItemSnapshot {
        item_id: "a".to_string(),
        name: "a.mp4".to_string(),
        path: "/相册/a.mp4".to_string(),
        kind: "video".to_string(),
    }
}

fn favorite_a() -> Favorite {
    Favorite {
        item_id: "a".to_string(),
        name: "a.mp4".to_string(),
        path: "/相册/a.mp4".to_string(),
        kind: "video".to_string(),
        added_at: (js_sys::Date::now() as i64) - 60_000,
    }
}

#[derive(Properties, PartialEq)]
struct SharedHarnessProps {
    favorites: Rc<RefCell<Option<FavoritesStore>>>,
    panels: Rc<RefCell<Option<PanelStore>>>,
}

/// The app-root shape in miniature: one shared favorites store and one
/// shared panel store above a heart and a favorites panel, exactly the two
/// readers that must never disagree.
#[function_component(SharedHarness)]
fn shared_harness(props: &SharedHarnessProps) -> Html {
    let favorites = use_favorites_store();
    let panels = use_panel_store();
    *props.favorites.borrow_mut() = Some(favorites.clone());
    *props.panels.borrow_mut() = Some(panels.clone());

    let toggle_panel = {
        let panels = panels.clone();
        Callback::from(move |_| panels.toggle(PanelKind::Favorites))
    };
    let close_panel = {
        let panels = panels.clone();
        Callback::from(move |_| panels.close())
    };
    let open_row = {
        let panels = panels.clone();
        Callback::from(move |row: StateRow| {
            panels.request(panel_target(&row.path, &row.kind));
        })
    };

    let open = panels.is_open(PanelKind::Favorites);
    html! {
        <ContextProvider<FavoritesStore> context={favorites}>
            <ContextProvider<PanelStore> context={panels}>
                <button type="button" onclick={toggle_panel}>{ "收藏" }</button>
                <FavoriteButton snapshot={snapshot_a()} />
                <FavoritesPanel {open} on_close={close_panel} on_open={open_row} />
            </ContextProvider<PanelStore>>
        </ContextProvider<FavoritesStore>>
    }
}

#[wasm_bindgen_test]
async fn shared_favorites_heart_and_panel_stay_in_sync() {
    let favorites_slot: Rc<RefCell<Option<FavoritesStore>>> = Rc::new(RefCell::new(None));
    let panels_slot: Rc<RefCell<Option<PanelStore>>> = Rc::new(RefCell::new(None));
    let root = root_with_id("panels-shared-root");
    let _handle = yew::Renderer::<SharedHarness>::with_root_and_props(
        root.clone().into(),
        SharedHarnessProps {
            favorites: favorites_slot.clone(),
            panels: panels_slot.clone(),
        },
    )
    .render();
    ticks(10).await;

    // Before any list has been read the heart must not claim "unsaved": it
    // renders `…`, carries no `aria-pressed`, and refuses the click.
    let heart = heart_button(&root);
    assert!(heart.disabled(), "heart must be disabled while unknown");
    assert_eq!(
        heart.get_attribute("aria-pressed"),
        None,
        "unknown heart must drop aria-pressed, not set it false"
    );
    assert_eq!(
        heart.get_attribute("aria-label").as_deref(),
        Some("收藏状态读取中")
    );

    // Open the panel. Its refresh-on-open fetch fails in the test server;
    // wait for that failure to land in the store so nothing in flight can
    // overwrite the seed below.
    click(&button_by_text(&root, "收藏"));
    let store = favorites_slot
        .borrow()
        .as_ref()
        .expect("store captured")
        .clone();
    let mut settled = false;
    for _ in 0..50 {
        sleep_ms(100).await;
        if !store.state().error.is_empty() {
            settled = true;
            break;
        }
    }
    assert!(settled, "panel refresh never settled");
    ticks(10).await;

    // Preload one favourite through the test state action.
    store.seed(vec![favorite_a()]);
    ticks(10).await;

    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("a.mp4"),
        "seeded row missing in panel: {text}"
    );
    let heart = heart_button(&root);
    assert_eq!(heart.get_attribute("aria-pressed").as_deref(), Some("true"));
    assert_eq!(heart.text_content().unwrap_or_default().trim(), "♥");

    // One place removes, the other follows in the same ticks: the store
    // action empties both the panel row and the heart.
    store.apply_toggle(&snapshot_a(), js_sys::Date::now() as i64);
    ticks(10).await;
    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("还没有收藏任何文件"),
        "panel did not empty after removal: {text}"
    );
    let heart = heart_button(&root);
    assert_eq!(
        heart.get_attribute("aria-pressed").as_deref(),
        Some("false")
    );
    assert_eq!(heart.text_content().unwrap_or_default().trim(), "♡");

    // And back the other way: favouriting from the heart side grows the
    // panel row again.
    store.apply_toggle(&snapshot_a(), js_sys::Date::now() as i64);
    ticks(10).await;
    let text = root.text_content().unwrap_or_default();
    assert!(text.contains("a.mp4"), "row did not return: {text}");
    let heart = heart_button(&root);
    assert_eq!(heart.get_attribute("aria-pressed").as_deref(), Some("true"));

    // A row click writes exactly one pending navigation and closes the
    // panel; consuming it once leaves nothing for a second consume.
    let open_button = root
        .query_selector("button[title=\"/相册/a.mp4\"]")
        .unwrap()
        .expect("row open button missing");
    click(&open_button);
    ticks(10).await;
    let panels = panels_slot
        .borrow()
        .as_ref()
        .expect("panels captured")
        .clone();
    assert!(
        !panels.is_open(PanelKind::Favorites),
        "panel must close on open"
    );
    let pending = panels.pending().expect("pending target missing");
    assert_eq!(pending.dir, "/相册");
    assert_eq!(pending.preview.as_deref(), Some("/相册/a.mp4"));
    panels.consume();
    assert_eq!(
        panels.pending(),
        None,
        "pending must be consumed exactly once"
    );
    panels.consume();
    assert_eq!(panels.pending(), None);
}

#[derive(Properties, PartialEq)]
struct EscHarnessProps {
    panels: Rc<RefCell<Option<PanelStore>>>,
}

#[function_component(EscHarness)]
fn esc_harness(props: &EscHarnessProps) -> Html {
    let favorites = use_favorites_store();
    let panels = use_panel_store();
    *props.panels.borrow_mut() = Some(panels.clone());

    let toggle_panel = {
        let panels = panels.clone();
        Callback::from(move |_| panels.toggle(PanelKind::Favorites))
    };
    let close_panel = {
        let panels = panels.clone();
        Callback::from(move |_| panels.close())
    };
    let open_row = Callback::from(|_row: StateRow| {});
    let open = panels.is_open(PanelKind::Favorites);
    html! {
        <ContextProvider<FavoritesStore> context={favorites}>
            <ContextProvider<PanelStore> context={panels}>
                <button type="button" onclick={toggle_panel}>{ "收藏" }</button>
                <FavoritesPanel {open} on_close={close_panel} on_open={open_row} />
            </ContextProvider<PanelStore>>
        </ContextProvider<FavoritesStore>>
    }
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

#[wasm_bindgen_test]
async fn escape_closes_only_the_panel() {
    let hits: Rc<Cell<usize>> = Rc::new(Cell::new(0));
    let panels_slot: Rc<RefCell<Option<PanelStore>>> = Rc::new(RefCell::new(None));
    // A bubble-phase listener on <body>: if the panel's capture handler
    // stops propagation, this must never hear the Escape.
    {
        let hits = hits.clone();
        let callback = Closure::wrap(Box::new(move |_event: web_sys::Event| {
            hits.set(hits.get() + 1);
        }) as Box<dyn FnMut(web_sys::Event)>);
        web_sys::window()
            .unwrap()
            .document()
            .unwrap()
            .body()
            .unwrap()
            .add_event_listener_with_callback("keydown", callback.as_ref().unchecked_ref())
            .unwrap();
        callback.forget();
    }

    let root = root_with_id("panels-esc-root");
    let _handle = yew::Renderer::<EscHarness>::with_root_and_props(
        root.clone().into(),
        EscHarnessProps {
            panels: panels_slot.clone(),
        },
    )
    .render();
    // Wait for the first render to land rather than assuming a fixed
    // number of microtask turns is enough.
    for _ in 0..50 {
        ticks(5).await;
        if root.query_selector("button").unwrap().is_some() {
            break;
        }
        sleep_ms(50).await;
    }

    click(&button_by_text(&root, "收藏"));
    ticks(10).await;
    assert!(
        root.text_content().unwrap_or_default().contains("收藏"),
        "panel did not open"
    );
    assert!(
        root.query_selector("section[role=\"dialog\"]")
            .unwrap()
            .is_some(),
        "panel dialog missing after open"
    );

    // A non-Escape key leaves the panel alone (and does reach body bubble).
    dispatch_keydown("a");
    ticks(10).await;
    assert!(
        root.query_selector("section[role=\"dialog\"]")
            .unwrap()
            .is_some(),
        "non-Escape key closed the panel"
    );
    assert_eq!(hits.get(), 1, "ordinary keydown should bubble to body");

    // Escape closes the panel and stops propagation: the body bubble
    // listener (standing in for whatever sits under the panel, e.g. the
    // preview overlay's own handler) hears nothing.
    dispatch_keydown("Escape");
    ticks(10).await;
    assert!(
        root.query_selector("section[role=\"dialog\"]")
            .unwrap()
            .is_none(),
        "Escape did not close the panel"
    );
    assert_eq!(hits.get(), 1, "Escape must not propagate past the panel");

    // A second Escape with nothing open is a no-op for the panel store.
    dispatch_keydown("Escape");
    ticks(10).await;
    let panels = panels_slot
        .borrow()
        .as_ref()
        .expect("panels captured")
        .clone();
    assert_eq!(panels.current(), None);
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
    let rows = vec![StateRow {
        item_id: "a".to_string(),
        name: "a.mp4".to_string(),
        path: "/相册/a.mp4".to_string(),
        kind: "video".to_string(),
        at: js_sys::Date::now() as i64,
    }];
    html! {
        <>
            <GlobalTheme />
            <header class="topbar"><span>{ "one-go" }</span></header>
            <StatePanel
                kind={PanelKind::Favorites}
                {rows}
                loading={false}
                loaded={true}
                error={String::new()}
                empty_text={"还没有收藏任何文件。打开一个文件，点心形即可收藏。".to_string()}
                on_close={Callback::from(|_| {})}
                on_open={Callback::from(|_row: StateRow| {})}
            />
            <LockModal
                locked_at={"/相册".to_string()}
                target={"/相册/2024".to_string()}
                on_submit={Callback::from(|_: (String, String)| {})}
            />
        </>
    }
}

#[wasm_bindgen_test]
async fn layer_order_topbar_above_backdrop_panel_below_preview() {
    let root = root_with_id("panels-layer-root");
    let _handle = yew::Renderer::<LayerHarness>::with_root_and_props(
        root.clone().into(),
        LayerHarnessProps {},
    )
    .render();
    ticks(20).await;

    let topbar = root
        .query_selector(".topbar")
        .unwrap()
        .expect("topbar missing");
    let backdrop = root
        .query_selector("div[aria-hidden=\"true\"]")
        .unwrap()
        .expect("backdrop missing");
    let panel = root
        .query_selector("section[role=\"dialog\"]")
        .unwrap()
        .expect("panel missing");
    // The lock modal / preview overlay layer: walk up from its title to the
    // fixed root that carries the z-index.
    let title = root
        .query_selector("h2")
        .unwrap()
        .expect("lock title missing");
    let mut overlay = title.clone();
    for _ in 0..4 {
        if computed_z_index(&overlay) == 20 {
            break;
        }
        overlay = overlay.parent_element().expect("overlay ancestor missing");
    }

    let topbar_z = computed_z_index(&topbar);
    let backdrop_z = computed_z_index(&backdrop);
    let panel_z = computed_z_index(&panel);
    let overlay_z = computed_z_index(&overlay);
    assert_eq!(topbar_z, 16, "topbar layer changed");
    assert_eq!(backdrop_z, 15, "backdrop layer changed");
    assert_eq!(panel_z, 15, "panel layer changed");
    assert_eq!(overlay_z, 20, "preview/lock overlay layer changed");
    assert!(topbar_z > backdrop_z, "topbar must sit above the backdrop");
    assert!(
        panel_z < overlay_z,
        "panel must sit below the preview overlay"
    );
}

#[wasm_bindgen_test]
async fn recent_panel_opens_and_reports_its_failed_load() {
    let root = root_with_id("panels-recent-root");
    let _handle = yew::Renderer::<RecentPanel>::with_root_and_props(
        root.clone().into(),
        one_go_frontend::components::recent_panel::RecentPanelProps {
            open: true,
            on_close: Callback::from(|_| {}),
            on_open: Callback::from(|_row: StateRow| {}),
        },
    )
    .render();
    ticks(10).await;
    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("最近访问"),
        "recent panel title missing: {text}"
    );

    let mut settled = false;
    for _ in 0..50 {
        sleep_ms(100).await;
        let text = root.text_content().unwrap_or_default();
        if text.contains("请求失败") || text.contains("读取失败") {
            settled = true;
            break;
        }
    }
    assert!(settled, "recent panel load never settled");
}
