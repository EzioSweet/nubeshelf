#![cfg(target_arch = "wasm32")]

use wasm_bindgen::JsCast;
use wasm_bindgen_test::wasm_bindgen_test;

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

use one_go_frontend::styles::GlobalTheme;

const TOKENS: [&str; 9] = [
    "--bg",
    "--surface",
    "--text",
    "--muted",
    "--accent",
    "--radius",
    "--font-sans",
    "--font-mono",
    "--topbar-h",
];

fn mount() -> yew::AppHandle<GlobalTheme> {
    let document = web_sys::window().unwrap().document().unwrap();
    let root = document.create_element("div").unwrap();
    root.set_id("theme-test-root");
    document.body().unwrap().append_child(&root).unwrap();
    yew::Renderer::<GlobalTheme>::with_root(root.into()).render()
}

fn style_text() -> String {
    let document = web_sys::window().unwrap().document().unwrap();
    let styles = document.query_selector_all("style").unwrap();
    let mut text = String::new();
    for i in 0..styles.length() {
        let el = styles.item(i).unwrap();
        if let Some(s) = el.text_content() {
            text.push_str(&s);
            text.push('\n');
        }
    }
    text
}

fn computed_body_background() -> String {
    let window = web_sys::window().unwrap();
    let document = window.document().unwrap();
    let body = document.body().unwrap();
    let style = window.get_computed_style(&body).unwrap().unwrap();
    style.get_property_value("background-color").unwrap_or_default()
}

/// Yields one microtask turn, letting Yew's scheduled first render run so
/// the stylesheet is injected before it is read.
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
async fn both_themes_define_every_token_and_body_uses_them() {
    let _handle = mount();
    for _ in 0..50 {
        tick().await;
        if style_text().contains(":root") {
            break;
        }
    }

    let css = style_text();
    assert!(css.contains(":root"), "dark :root block missing:\n{css}");
    assert!(
        css.contains("[data-theme=\"light\"]"),
        "light block missing:\n{css}"
    );
    // Each token is declared once in :root and once in the light block, so it
    // must appear at least twice in the generated stylesheet.
    for token in TOKENS {
        let needle = format!("{token}:");
        let count = css.matches(&needle).count();
        assert!(count >= 2, "{token} declared {count} time(s), expected both themes:\n{css}");
    }

    // body uses var(--font-sans): the computed family is the token's list, not
    // the UA default.
    let window = web_sys::window().unwrap();
    let document = window.document().unwrap();
    let body = document.body().unwrap();
    let computed = window.get_computed_style(&body).unwrap().unwrap();
    let font_family = computed.get_property_value("font-family").unwrap_or_default();
    assert!(!font_family.is_empty(), "body font-family is empty");
    assert!(
        font_family.contains("system-ui"),
        "body font-family {font_family:?} does not come from --font-sans"
    );

    // Switching the attribute flips the painted background.
    let dark_bg = computed_body_background();
    assert!(!dark_bg.is_empty() && dark_bg != "transparent", "dark bg: {dark_bg}");
    let html = document.document_element().unwrap();
    html.set_attribute("data-theme", "light").unwrap();
    let light_bg = computed_body_background();
    html.remove_attribute("data-theme").unwrap();
    assert!(
        light_bg != dark_bg,
        "background did not change with theme: dark={dark_bg} light={light_bg}"
    );
    let _ = html;
    let _ = JsCast::dyn_into::<web_sys::Element>(body);
}
