#![cfg(target_arch = "wasm32")]

use wasm_bindgen_test::wasm_bindgen_test;

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

use one_go_frontend::app::App;

/// Yields one microtask turn, letting Yew's scheduled first render run.
/// (A macrotask would also let the in-flight `/api/config` fetch settle,
/// which this test must not wait for.)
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
}
