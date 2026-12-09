#![cfg(target_arch = "wasm32")]

use wasm_bindgen::JsCast;
use wasm_bindgen_test::wasm_bindgen_test;

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

use nubeshelf_frontend::components::theme_toggle::ThemeToggle;
use nubeshelf_frontend::styles::GlobalTheme;

const TOKENS: [&str; 17] = [
    "--bg",
    "--surface",
    "--text",
    "--muted",
    "--accent",
    "--radius",
    "--font-sans",
    "--font-mono",
    "--topbar-h",
    "--neu-shadow",
    "--neu-highlight",
    "--neu-raised",
    "--neu-raised-sm",
    "--neu-raised-xs",
    "--neu-recessed",
    "--neu-recessed-sm",
    "--neu-recessed-focus",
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
    style
        .get_property_value("background-color")
        .unwrap_or_default()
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
        assert!(
            count >= 2,
            "{token} declared {count} time(s), expected both themes:\n{css}"
        );
    }

    // body uses var(--font-sans): the computed family is the token's list, not
    // the UA default.
    let window = web_sys::window().unwrap();
    let document = window.document().unwrap();
    let body = document.body().unwrap();
    let computed = window.get_computed_style(&body).unwrap().unwrap();
    let font_family = computed
        .get_property_value("font-family")
        .unwrap_or_default();
    assert!(!font_family.is_empty(), "body font-family is empty");
    assert!(
        font_family.contains("system-ui"),
        "body font-family {font_family:?} does not come from --font-sans"
    );

    // Switching the attribute flips the painted background.
    let dark_bg = computed_body_background();
    assert!(
        !dark_bg.is_empty() && dark_bg != "transparent",
        "dark bg: {dark_bg}"
    );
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

// ---------------------------------------------------------------------------
// ThemeToggle (Task 12 fix round 1, defect 3)
//
// The old Solid toggle seeded from localStorage, flipped `data-theme` on
// <html> (dark = attribute absent) plus the stored value on click, and
// swapped its moon/sun glyph and its 切换到…主题 label with the state. These
// tests pin that contract in the DOM: label/title, the html attribute, the
// storage value, and which SVG path renders.
// ---------------------------------------------------------------------------

fn mount_toggle(id: &str) -> (web_sys::Element, yew::AppHandle<ThemeToggle>) {
    let document = web_sys::window().unwrap().document().unwrap();
    let root = document.create_element("div").unwrap();
    root.set_id(id);
    document.body().unwrap().append_child(&root).unwrap();
    let handle = yew::Renderer::<ThemeToggle>::with_root(root.clone().into()).render();
    (root, handle)
}

fn toggle_button(root: &web_sys::Element) -> web_sys::Element {
    root.query_selector("button")
        .unwrap()
        .expect("theme toggle button missing")
}

fn toggle_path_d(root: &web_sys::Element) -> String {
    root.query_selector("svg path")
        .unwrap()
        .expect("theme toggle icon path missing")
        .get_attribute("d")
        .unwrap_or_default()
}

fn stored_theme() -> Option<String> {
    web_sys::window()
        .unwrap()
        .local_storage()
        .unwrap()
        .unwrap()
        .get_item("nubeshelf:theme")
        .unwrap()
}

fn set_stored_theme(value: Option<&str>) {
    let storage = web_sys::window().unwrap().local_storage().unwrap().unwrap();
    match value {
        Some(value) => storage.set_item("nubeshelf:theme", value).unwrap(),
        None => storage.remove_item("nubeshelf:theme").unwrap(),
    }
}

fn html_theme_attr() -> Option<String> {
    web_sys::window()
        .unwrap()
        .document()
        .unwrap()
        .document_element()
        .unwrap()
        .get_attribute("data-theme")
}

/// Leaves no theme residue for the suites sharing this test page.
fn clean_theme_state() {
    set_stored_theme(None);
    web_sys::window()
        .unwrap()
        .document()
        .unwrap()
        .document_element()
        .unwrap()
        .remove_attribute("data-theme")
        .unwrap();
}

async fn ticks(n: usize) {
    for _ in 0..n {
        tick().await;
    }
}

/// The dark-state glyph's path (old ThemeToggle's Moon).
const MOON_PATH_MARKER: &str = "M21 12.8";
/// The light-state glyph's path (old ThemeToggle's Sun).
const SUN_PATH_MARKER: &str = "M12 17a5";

#[wasm_bindgen_test]
async fn theme_toggle_click_flips_attribute_storage_and_label() {
    clean_theme_state();
    let (root, _handle) = mount_toggle("theme-toggle-click-root");
    ticks(20).await;

    // Dark is the default: no attribute, nothing stored, moon offered with
    // the "switch to light" label.
    let button = toggle_button(&root);
    assert_eq!(
        button.get_attribute("title").as_deref(),
        Some("切换到亮色主题"),
        "dark-state title"
    );
    assert_eq!(
        button.get_attribute("aria-label").as_deref(),
        Some("切换到亮色主题"),
        "dark-state aria-label"
    );
    assert!(
        toggle_path_d(&root).contains(MOON_PATH_MARKER),
        "dark state must render the moon glyph: {}",
        toggle_path_d(&root)
    );
    assert_eq!(
        html_theme_attr(),
        None,
        "dark means no data-theme attribute"
    );
    assert_eq!(stored_theme(), None, "dark default stores nothing");

    // Click → light: attribute and storage written, label and glyph swap.
    toggle_button(&root)
        .dyn_into::<web_sys::HtmlElement>()
        .unwrap()
        .click();
    ticks(20).await;
    let button = toggle_button(&root);
    assert_eq!(
        button.get_attribute("title").as_deref(),
        Some("切换到深色主题"),
        "light-state title"
    );
    assert_eq!(
        button.get_attribute("aria-label").as_deref(),
        Some("切换到深色主题"),
        "light-state aria-label"
    );
    assert!(
        toggle_path_d(&root).contains(SUN_PATH_MARKER),
        "light state must render the sun glyph: {}",
        toggle_path_d(&root)
    );
    assert_eq!(html_theme_attr().as_deref(), Some("light"));
    assert_eq!(stored_theme().as_deref(), Some("light"));

    // Click again → dark: attribute removed, key cleared (the default is
    // never stored), label and glyph swap back.
    toggle_button(&root)
        .dyn_into::<web_sys::HtmlElement>()
        .unwrap()
        .click();
    ticks(20).await;
    let button = toggle_button(&root);
    assert_eq!(
        button.get_attribute("title").as_deref(),
        Some("切换到亮色主题"),
        "back-to-dark title"
    );
    assert!(
        toggle_path_d(&root).contains(MOON_PATH_MARKER),
        "back-to-dark must render the moon glyph again"
    );
    assert_eq!(html_theme_attr(), None, "dark removes the attribute");
    assert_eq!(stored_theme(), None, "dark clears the stored key");

    clean_theme_state();
}

#[wasm_bindgen_test]
async fn theme_toggle_seeded_light_from_storage_renders_sun_state() {
    clean_theme_state();
    set_stored_theme(Some("light"));

    let (root, _handle) = mount_toggle("theme-toggle-seeded-root");
    ticks(20).await;

    let button = toggle_button(&root);
    assert_eq!(
        button.get_attribute("title").as_deref(),
        Some("切换到深色主题"),
        "seeded-light title"
    );
    assert_eq!(
        button.get_attribute("aria-label").as_deref(),
        Some("切换到深色主题"),
        "seeded-light aria-label"
    );
    assert!(
        toggle_path_d(&root).contains(SUN_PATH_MARKER),
        "seeded light must render the sun glyph: {}",
        toggle_path_d(&root)
    );

    clean_theme_state();
}
