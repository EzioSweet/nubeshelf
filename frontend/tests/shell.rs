#![cfg(target_arch = "wasm32")]

use wasm_bindgen_test::wasm_bindgen_test;

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

use std::cell::RefCell;
use std::rc::Rc;
use std::task::{Poll, Waker};

use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;

use one_go_frontend::app::App;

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
    assert!(text.contains("加载中"), "expected loading notice, got: {text}");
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
