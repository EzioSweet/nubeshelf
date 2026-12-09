#![cfg(target_arch = "wasm32")]

use wasm_bindgen_test::wasm_bindgen_test;

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use wasm_bindgen::JsCast;

use yew::prelude::*;
use yew_router::prelude::*;

use nubeshelf_frontend::api::AUTH_START_PATH;
use nubeshelf_frontend::components::enrollment_form::{EnrollmentForm, EnrollmentFormProps};
use nubeshelf_frontend::state::site::use_site_store;
use nubeshelf_frontend::state::SiteStore;
use nubeshelf_frontend::types::{Config, Enrollment};
use nubeshelf_frontend::views::authorize_view::AuthorizeView;
use nubeshelf_frontend::views::setup_view::SetupView;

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

fn click(el: &web_sys::Element) {
    el.clone()
        .dyn_into::<web_sys::HtmlElement>()
        .unwrap()
        .click();
}

fn button_by_text(root: &web_sys::Element, text: &str) -> web_sys::HtmlButtonElement {
    let buttons = root.query_selector_all("button").unwrap();
    for i in 0..buttons.length() {
        let el: web_sys::Element = buttons.item(i).unwrap().dyn_into().unwrap();
        if el.text_content().unwrap_or_default().contains(text) {
            return el.dyn_into().unwrap();
        }
    }
    panic!(
        "no button containing {text:?} in: {}",
        root.text_content().unwrap_or_default()
    );
}

fn link_by_text(root: &web_sys::Element, text: &str) -> web_sys::Element {
    let links = root.query_selector_all("a").unwrap();
    for i in 0..links.length() {
        let el: web_sys::Element = links.item(i).unwrap().dyn_into().unwrap();
        if el.text_content().unwrap_or_default().contains(text) {
            return el;
        }
    }
    panic!(
        "no link containing {text:?} in: {}",
        root.text_content().unwrap_or_default()
    );
}

fn code_input(root: &web_sys::Element) -> web_sys::HtmlInputElement {
    root.query_selector("#enrollment-code")
        .unwrap()
        .expect("enrollment code input missing")
        .dyn_into()
        .unwrap()
}

fn type_into(input: &web_sys::HtmlInputElement, value: &str) {
    input.set_value(value);
    input
        .dispatch_event(&web_sys::Event::new("input").unwrap())
        .unwrap();
}

fn sample_enrollment() -> Enrollment {
    Enrollment {
        qr_data_url: "data:image/png;base64,QRDATA".to_string(),
        // 2030-01-01T00:00:00Z — a fixed instant that must never appear.
        expires_at: 1_893_456_000,
    }
}

#[wasm_bindgen_test]
async fn enrollment_form_normalizes_fullwidth_gates_submit_and_clears_after_confirm() {
    let confirmed: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let record = confirmed.clone();
    let on_confirm = Callback::from(move |code: String| {
        record.borrow_mut().push(code);
    });
    let root = root_with_id("setup-enrollment-normalize-root");
    let _handle = yew::Renderer::<EnrollmentForm>::with_root_and_props(
        root.clone().into(),
        EnrollmentFormProps {
            enrollment: sample_enrollment(),
            busy: false,
            error: String::new(),
            on_confirm,
            on_cancel: None,
        },
    )
    .render();
    ticks(10).await;

    let text = root.text_content().unwrap_or_default();
    assert!(text.contains("绑定管理员认证器"), "title missing: {text}");
    assert!(
        text.contains("过期后需要重新开始"),
        "expiry hint missing: {text}"
    );
    // The expiry instant itself is NOT enrollment data for the DOM: the old
    // UI's only expiry affordance is the relative hint above. Neither the
    // formatted date nor the raw unix seconds may appear anywhere.
    assert!(
        !text.contains("2030-01-01") && !root.inner_html().contains("1893456000"),
        "expiry instant must not reach the DOM: {text}"
    );
    assert!(
        !text.to_lowercase().contains("otpauth"),
        "DOM must never name the provisioning URI: {text}"
    );
    assert!(
        !root.inner_html().to_lowercase().contains("secret"),
        "DOM must never carry a secret field: {}",
        root.inner_html()
    );

    // The QR reaches the DOM only as the <img> data URL — never as a link,
    // attribute or copyable text. That img src is the sole representation
    // of enrollment data on the page.
    let img = root
        .query_selector("img")
        .unwrap()
        .expect("QR image missing");
    assert_eq!(
        img.get_attribute("src").as_deref(),
        Some("data:image/png;base64,QRDATA")
    );
    assert!(
        img.get_attribute("alt")
            .unwrap_or_default()
            .contains("二维码"),
        "QR alt text missing"
    );
    assert!(
        root.query_selector_all("a").unwrap().length() == 0,
        "enrollment QR must not be wrapped in a link"
    );
    assert!(
        !text.contains("QRDATA"),
        "QR data URL must appear only as the img src, not as text: {text}"
    );

    // No cancel callback was supplied, so no cancel button may be offered.
    let buttons = root.query_selector_all("button").unwrap();
    assert_eq!(buttons.length(), 1, "only the submit button may render");

    // Five (full-width) digits: normalized, but still too short to submit.
    let input = code_input(&root);
    type_into(&input, "１２３４５");
    ticks(10).await;
    assert_eq!(input.value(), "12345", "full-width digits must normalize");
    let submit = button_by_text(&root, "确认并完成绑定");
    assert!(
        submit.disabled(),
        "submit must stay disabled before six digits"
    );

    // The sixth full-width digit enables submit and confirms normalized.
    type_into(&input, "１２３４５６");
    ticks(10).await;
    assert_eq!(input.value(), "123456");
    let submit = button_by_text(&root, "确认并完成绑定");
    assert!(!submit.disabled(), "six digits must enable submit");

    click(submit.as_ref());
    ticks(10).await;
    assert_eq!(
        *confirmed.borrow(),
        vec!["123456".to_string()],
        "confirm must receive the normalized ASCII code"
    );
    // The spent code is cleared on the way out, so it cannot be replayed by
    // an accidental second submit of the same field value.
    assert_eq!(
        code_input(&root).value(),
        "",
        "input must clear after confirm"
    );
    assert!(
        button_by_text(&root, "确认并完成绑定").disabled(),
        "submit must disable again once the field is cleared"
    );
}

#[wasm_bindgen_test]
async fn enrollment_form_busy_blocks_confirm_and_cancel() {
    let confirmed: Rc<Cell<usize>> = Rc::new(Cell::new(0));
    let cancelled: Rc<Cell<usize>> = Rc::new(Cell::new(0));
    let (c1, x1) = (confirmed.clone(), cancelled.clone());
    let on_confirm = Callback::from(move |_code: String| c1.set(c1.get() + 1));
    let on_cancel = Callback::from(move |_| x1.set(x1.get() + 1));
    let root = root_with_id("setup-enrollment-busy-root");
    let _handle = yew::Renderer::<EnrollmentForm>::with_root_and_props(
        root.clone().into(),
        EnrollmentFormProps {
            enrollment: sample_enrollment(),
            busy: true,
            error: "确认失败，请重试".to_string(),
            on_confirm,
            on_cancel: Some(on_cancel),
        },
    )
    .render();
    ticks(10).await;

    let text = root.text_content().unwrap_or_default();
    assert!(text.contains("确认失败，请重试"), "error missing: {text}");
    assert!(
        root.query_selector("[role=\"alert\"]").unwrap().is_some(),
        "error must carry role=alert"
    );

    let input = code_input(&root);
    type_into(&input, "123456");
    ticks(10).await;

    let submit = button_by_text(&root, "确认中");
    assert!(submit.disabled(), "busy must disable the submit button");
    click(submit.as_ref());
    ticks(10).await;
    assert_eq!(confirmed.get(), 0, "busy must block a second confirm");

    // Cancel is offered because the caller supplied one — but busy blocks it
    // too, so a click while a confirm is in flight spends nothing.
    let cancel = button_by_text(&root, "取消");
    assert!(cancel.disabled(), "busy must disable the cancel button");
    click(cancel.as_ref());
    ticks(10).await;
    assert_eq!(cancelled.get(), 0, "busy must block cancel clicks");
}

#[wasm_bindgen_test]
async fn enrollment_form_cancel_emits_when_idle() {
    let cancelled: Rc<Cell<usize>> = Rc::new(Cell::new(0));
    let slot = cancelled.clone();
    let on_cancel = Callback::from(move |_| slot.set(slot.get() + 1));
    let root = root_with_id("setup-enrollment-cancel-root");
    let _handle = yew::Renderer::<EnrollmentForm>::with_root_and_props(
        root.clone().into(),
        EnrollmentFormProps {
            enrollment: sample_enrollment(),
            busy: false,
            error: String::new(),
            on_confirm: Callback::from(|_code: String| {}),
            on_cancel: Some(on_cancel),
        },
    )
    .render();
    ticks(10).await;

    let cancel = button_by_text(&root, "取消");
    assert!(!cancel.disabled());
    click(cancel.as_ref());
    ticks(10).await;
    assert_eq!(cancelled.get(), 1, "idle cancel must emit exactly once");
}

#[derive(Properties, PartialEq)]
struct AuthorizeHarnessProps {
    site_title: String,
    admin_authenticated: bool,
}

#[function_component(AuthorizeHarness)]
fn authorize_harness(props: &AuthorizeHarnessProps) -> Html {
    html! {
        <BrowserRouter>
            <AuthorizeView
                site_title={props.site_title.clone()}
                admin_authenticated={props.admin_authenticated}
            />
        </BrowserRouter>
    }
}

#[wasm_bindgen_test]
async fn authorize_view_for_admin_offers_microsoft_sign_in() {
    let root = root_with_id("setup-authorize-admin-root");
    let _handle = yew::Renderer::<AuthorizeHarness>::with_root_and_props(
        root.clone().into(),
        AuthorizeHarnessProps {
            site_title: "相册网盘".to_string(),
            admin_authenticated: true,
        },
    )
    .render();
    ticks(10).await;

    let text = root.text_content().unwrap_or_default();
    assert!(text.contains("还差最后一步"), "title missing: {text}");
    assert!(
        text.contains("相册网盘") && text.contains("还没有连接 OneDrive"),
        "site title line missing: {text}"
    );
    assert!(
        text.contains("用微软账号授权后即可查看文件"),
        "admin guidance missing: {text}"
    );
    assert!(
        text.contains("填错了") && text.contains("到管理页修改后重新授权"),
        "wrong-credentials guidance missing: {text}"
    );
    assert!(
        !text.contains("管理员尚未连接"),
        "visitor copy must not show to the admin: {text}"
    );

    let sign_in = link_by_text(&root, "登录 Microsoft");
    assert_eq!(
        sign_in.get_attribute("href").as_deref(),
        Some(AUTH_START_PATH),
        "admin sign-in must hand the browser to the auth start path"
    );
    let manage = link_by_text(&root, "前往管理页");
    assert_eq!(manage.get_attribute("href").as_deref(), Some("/admin"));
}

#[wasm_bindgen_test]
async fn authorize_view_for_visitor_explains_admin_must_connect() {
    let root = root_with_id("setup-authorize-visitor-root");
    let _handle = yew::Renderer::<AuthorizeHarness>::with_root_and_props(
        root.clone().into(),
        AuthorizeHarnessProps {
            site_title: String::new(),
            admin_authenticated: false,
        },
    )
    .render();
    ticks(10).await;

    let text = root.text_content().unwrap_or_default();
    assert!(text.contains("还差最后一步"), "title missing: {text}");
    assert!(
        text.contains("我的网盘") && text.contains("还没有连接 OneDrive"),
        "empty title must fall back to 我的网盘: {text}"
    );
    assert!(
        text.contains(
            "管理员尚未连接 OneDrive，所以暂时没有文件可以浏览。连接需要管理员本人用微软账号授权。"
        ),
        "visitor explanation missing: {text}"
    );
    assert!(
        !text.contains("登录 Microsoft"),
        "a visitor must never be offered the admin-only sign-in: {text}"
    );

    let login = link_by_text(&root, "前往管理员登录");
    assert_eq!(login.get_attribute("href").as_deref(), Some("/admin"));
}

#[derive(Properties, PartialEq)]
struct SetupHarnessProps {
    config: Config,
}

#[function_component(SetupHarness)]
fn setup_harness(props: &SetupHarnessProps) -> Html {
    let site: SiteStore = use_site_store();
    html! {
        <BrowserRouter>
            <SetupView config={props.config.clone()} {site} />
        </BrowserRouter>
    }
}

fn setup_required_config() -> Config {
    Config {
        site_title: "我的网盘".to_string(),
        site_logo: String::new(),
        public_access: true,
        admin_configured: false,
        setup_required: true,
        migration_required: false,
        authorized: false,
    }
}

#[wasm_bindgen_test]
async fn setup_view_form_defaults_and_empty_client_id_rejection() {
    let root = root_with_id("setup-view-root");
    let _handle = yew::Renderer::<SetupHarness>::with_root_and_props(
        root.clone().into(),
        SetupHarnessProps {
            config: setup_required_config(),
        },
    )
    .render();

    // The mount-time QR recovery fetch fails against the test server; the
    // form must still render (a non-expired failure changes nothing).
    let mut form_ready = false;
    for _ in 0..50 {
        ticks(5).await;
        if root.query_selector("#redirectUri").unwrap().is_some() {
            form_ready = true;
            break;
        }
    }
    assert!(form_ready, "setup form never rendered");
    ticks(10).await;

    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("初始化 —— 连接到你的 OneDrive"),
        "wizard title missing: {text}"
    );
    assert!(
        text.contains("填写 Azure 应用注册的凭据，保存后绑定管理员认证器。"),
        "form subtitle missing: {text}"
    );
    assert!(text.contains("回调地址"), "redirect field missing: {text}");
    assert!(
        text.contains("organizations（工作/学校账户）"),
        "tenant preset missing: {text}"
    );
    assert!(
        text.contains("redirect（微软直链，服务器零带宽）"),
        "stream mode preset missing: {text}"
    );

    // The redirect default is this origin plus the callback path.
    let redirect: web_sys::HtmlInputElement = root
        .query_selector("#redirectUri")
        .unwrap()
        .expect("redirect input missing")
        .dyn_into()
        .unwrap();
    assert!(
        redirect.value().ends_with("/api/auth/callback"),
        "redirect default must end with the callback path: {}",
        redirect.value()
    );

    // Empty client id is refused locally with the backend's own copy, before
    // any request is staged.
    let submit = button_by_text(&root, "保存并绑定认证器");
    click(submit.as_ref());
    ticks(10).await;
    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("Client ID 不能为空"),
        "empty client id rejection missing: {text}"
    );
}

fn select_by_id(root: &web_sys::Element, id: &str) -> web_sys::HtmlSelectElement {
    root.query_selector(&format!("#{id}"))
        .unwrap()
        .unwrap_or_else(|| panic!("select #{id} missing"))
        .dyn_into()
        .unwrap()
}

#[wasm_bindgen_test]
async fn setup_view_selects_display_their_state_defaults() {
    let root = root_with_id("setup-view-selects-root");
    let _handle = yew::Renderer::<SetupHarness>::with_root_and_props(
        root.clone().into(),
        SetupHarnessProps {
            config: setup_required_config(),
        },
    )
    .render();

    let mut form_ready = false;
    for _ in 0..50 {
        ticks(5).await;
        if root.query_selector("#redirectUri").unwrap().is_some() {
            form_ready = true;
            break;
        }
    }
    assert!(form_ready, "setup form never rendered");
    ticks(10).await;

    // Default state: tenant = organizations (first option), stream mode =
    // redirect (first option). Yew's `value=` attribute on <select> does
    // not establish option selectedness; without `selected=` on the
    // options the browser auto-selects the LAST option, so the wizard
    // would display custom/proxy while the state (and the eventual
    // payload) say organizations/redirect (Task 12 fix round 1, defect 2).
    // Assert DOM selectedness immediately after mount, no interaction.
    let tenant = select_by_id(&root, "tenant");
    assert_eq!(
        tenant.value(),
        "organizations",
        "tenant select must display its state value after mount"
    );
    assert_eq!(tenant.selected_index(), 0, "organizations must be selected");

    let stream = select_by_id(&root, "streamMode");
    assert_eq!(
        stream.value(),
        "redirect",
        "streamMode select must display its state value after mount"
    );
    assert_eq!(stream.selected_index(), 0, "redirect must be selected");
}
