#![cfg(target_arch = "wasm32")]

use wasm_bindgen_test::wasm_bindgen_test;

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

use std::cell::RefCell;
use std::rc::Rc;
use std::task::{Poll, Waker};

use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;

use yew::prelude::*;

use one_go_frontend::app::{App, BrandLogo, BrandLogoProps};
use one_go_frontend::styles::GlobalTheme;

/// Yields one microtask turn, letting Yew's scheduled first render run.
/// (A macrotask would also let the in-flight `/api/config` fetch settle,
/// which the first phase of the test must not wait for.)
async fn tick() {
    // Wake immediately and pend once: yields one microtask turn to Yew's
    // scheduled render without letting timers or fetches (macrotasks) run.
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
    // The timer holds the callback until it fires; forgetting it here keeps
    // the Rust closure alive until then (one leaked closure per sleep).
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

/// The topbar nav hooks as plain elements under the real global stylesheet:
/// the open panel's entry (`navActive` class / `aria-expanded="true"`) must
/// sit pressed-in (inset shadow on the shared base colour), and the group
/// must centre its entries.
#[function_component(NavActiveHarness)]
fn nav_active_harness() -> Html {
    html! {
        <>
            <GlobalTheme />
            <nav class="navGroup">
                <button class="navActive" type="button" aria-expanded="true">{ "收藏" }</button>
                <button class="nav" type="button" aria-expanded="false">{ "最近访问" }</button>
            </nav>
        </>
    }
}

#[wasm_bindgen_test]
async fn active_nav_entry_paints_recessed_and_group_centres() {
    let document = web_sys::window().unwrap().document().unwrap();
    let root = document.create_element("div").unwrap();
    root.set_id("shell-nav-active-root");
    document.body().unwrap().append_child(&root).unwrap();
    let _handle = yew::Renderer::<NavActiveHarness>::with_root(root.clone().into()).render();
    for _ in 0..50 {
        tick().await;
        if root.query_selector(".navActive").unwrap().is_some() {
            break;
        }
    }

    let window = web_sys::window().unwrap();
    let computed = |el: &web_sys::Element, prop: &str| -> String {
        window
            .get_computed_style(el)
            .unwrap()
            .unwrap()
            .get_property_value(prop)
            .unwrap_or_default()
    };
    let active = root
        .query_selector(".navActive")
        .unwrap()
        .expect("active entry");
    let bg = computed(&active, "background-color");
    assert!(
        bg.contains("43, 46, 53"),
        "active entry must paint the shared dark base (rgb 43,46,53), got {bg:?}"
    );
    let shadow = computed(&active, "box-shadow");
    assert!(
        shadow.contains("inset"),
        "active entry must sit pressed-in (inset shadow), got {shadow:?}"
    );
    assert_eq!(
        computed(&active, "font-weight"),
        "500",
        "active entry weight"
    );

    let group = root
        .query_selector(".navGroup")
        .unwrap()
        .expect("nav group");
    assert_eq!(
        computed(&group, "display"),
        "inline-flex",
        "nav group display"
    );
    assert_eq!(
        computed(&group, "justify-content"),
        "center",
        "nav group must centre its entries"
    );
    assert_eq!(
        computed(&group, "flex-grow"),
        "1",
        "nav group must take the middle space"
    );
}

fn mount_brand_logo(id: &str, value: &str) -> web_sys::Element {
    let document = web_sys::window().unwrap().document().unwrap();
    let root = document.create_element("div").unwrap();
    root.set_id(id);
    document.body().unwrap().append_child(&root).unwrap();
    let handle = yew::Renderer::<BrandLogo>::with_root_and_props(
        root.clone().into(),
        BrandLogoProps {
            value: value.to_string(),
        },
    )
    .render();
    // The three roots outlive this helper for the rest of the test; forgetting
    // the handle keeps each renderer mounted (a handful of leaked roots in a
    // test process, like `sleep_ms`'s closures).
    std::mem::forget(handle);
    root
}

#[wasm_bindgen_test]
async fn brand_logo_renders_emoji_text_image_and_nothing_for_empty() {
    // Emoji / word logo: literal text in a .logo span, no <img>.
    let root = mount_brand_logo("shell-brand-emoji-root", "🗂️");
    for _ in 0..50 {
        tick().await;
        if root.text_content().unwrap_or_default().contains("🗂️") {
            break;
        }
    }
    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("🗂️"),
        "emoji logo must render as text: {text:?}"
    );
    assert!(
        root.query_selector("img").unwrap().is_none(),
        "emoji logo must not render an <img>"
    );
    assert!(
        root.query_selector(".logo").unwrap().is_some(),
        "emoji logo must use the .logo text rule"
    );

    // Image-address logo: an <img class="logoImg"> with that src.
    let root = mount_brand_logo("shell-brand-image-root", "https://cdn.example.com/logo.png");
    for _ in 0..50 {
        tick().await;
        if root.query_selector("img.logoImg").unwrap().is_some() {
            break;
        }
    }
    let img = root
        .query_selector("img.logoImg")
        .unwrap()
        .expect("image logo must render <img class=logoImg>");
    assert_eq!(
        img.get_attribute("src").as_deref(),
        Some("https://cdn.example.com/logo.png")
    );

    // A broken image address falls back to the text instead of a broken glyph.
    img.dispatch_event(&web_sys::Event::new("error").unwrap())
        .unwrap();
    for _ in 0..50 {
        tick().await;
        if root.query_selector(".logo").unwrap().is_some() {
            break;
        }
    }
    assert!(
        root.query_selector("img.logoImg").unwrap().is_none(),
        "broken image logo must drop the <img>"
    );
    assert!(
        root.text_content()
            .unwrap_or_default()
            .contains("https://cdn.example.com/logo.png"),
        "broken image logo must fall back to its text"
    );

    // Empty logo: nothing (the title next to it is the shell's fallback).
    let root = mount_brand_logo("shell-brand-empty-root", "");
    for _ in 0..20 {
        tick().await;
    }
    assert_eq!(
        root.text_content().unwrap_or_default(),
        "",
        "empty logo renders nothing"
    );
    assert!(root.query_selector("img").unwrap().is_none());
    assert!(root.query_selector(".logo").unwrap().is_none());
}

#[wasm_bindgen_test]
async fn shell_does_not_mount_browser_before_guard_decides() {
    let document = web_sys::window().unwrap().document().unwrap();
    let root = document.create_element("div").unwrap();
    root.set_id("shell-test-root");
    document.body().unwrap().append_child(&root).unwrap();
    let _handle = yew::Renderer::<App>::with_root(root.clone().into()).render();

    // The first load has not settled (config is None), so the shell shows its
    // loading notice and, critically, has not mounted the browser placeholder
    // (which would fire listing calls the instance may not be ready for).
    let mut text = String::new();
    for _ in 0..50 {
        tick().await;
        text = root.text_content().unwrap_or_default();
        if text.contains("加载中") {
            break;
        }
    }
    assert!(
        text.contains("加载中"),
        "expected loading notice, got: {text}"
    );
    assert!(
        !text.contains("Browser"),
        "browser mounted before the guard decided: {text}"
    );

    // Second phase: let the in-flight load actually settle. The test
    // harness has no `/api/config`, so the load fails and the shell must
    // leave the loading branch for its error notice — proof the new site
    // state propagated through context to the Shell, not just that the
    // first render happened to look right.
    for _ in 0..50 {
        sleep_ms(100).await;
        text = root.text_content().unwrap_or_default();
        if !text.contains("加载中") {
            break;
        }
    }
    assert!(
        !text.contains("加载中"),
        "shell stuck on loading after the load settled: {text}"
    );
    assert!(
        !text.contains("Browser"),
        "browser mounted after a failed load: {text}"
    );
}
