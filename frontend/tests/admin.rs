#![cfg(target_arch = "wasm32")]

use wasm_bindgen_test::wasm_bindgen_test;

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

use wasm_bindgen::{JsCast, JsValue};

use yew::prelude::*;
use yew_router::prelude::*;

use nubeshelf_frontend::state::site::use_site_store;
use nubeshelf_frontend::state::SiteStore;
use nubeshelf_frontend::types::Config;
use nubeshelf_frontend::views::admin_view::{login_mode, AdminView, LoginMode};

/// Yields one macrotask turn (a 0 ms timer), letting Yew's scheduled
/// render, promise continuations and timers all run. A microtask-only
/// yield starves the timer queue: repeatedly re-queuing the test task
/// as a microtask never lets the browser take the macrotask turns the
/// fetch continuations are scheduled on.
async fn tick() {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::task::Waker;

    let fired = Rc::new(Cell::new(false));
    let waker_slot: Rc<RefCell<Option<Waker>>> = Rc::new(RefCell::new(None));
    let fired2 = fired.clone();
    let waker_slot2 = waker_slot.clone();
    let closure = wasm_bindgen::closure::Closure::wrap(Box::new(move || {
        fired2.set(true);
        if let Some(waker) = waker_slot2.borrow_mut().take() {
            waker.wake();
        }
    }) as Box<dyn FnMut()>);
    let func: &js_sys::Function = closure.as_ref().unchecked_ref();
    web_sys::window()
        .unwrap()
        .set_timeout_with_callback_and_timeout_and_arguments_0(func, 0)
        .unwrap();
    // The timer holds the only reference that matters; leaking the
    // closure for the process's life is fine in a test page.
    closure.forget();
    futures_util::future::poll_fn(move |cx| {
        if fired.get() {
            std::task::Poll::Ready(())
        } else {
            *waker_slot.borrow_mut() = Some(cx.waker().clone());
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

fn input_by_id(root: &web_sys::Element, id: &str) -> web_sys::HtmlInputElement {
    root.query_selector(&format!("#{id}"))
        .unwrap()
        .unwrap_or_else(|| panic!("input #{id} missing"))
        .dyn_into()
        .unwrap()
}

fn type_into(input: &web_sys::HtmlInputElement, value: &str) {
    input.set_value(value);
    input
        .dispatch_event(&web_sys::Event::new("input").unwrap())
        .unwrap();
}

fn set_checked(input: &web_sys::HtmlInputElement, checked: bool) {
    input.set_checked(checked);
    input
        .dispatch_event(&web_sys::Event::new("change").unwrap())
        .unwrap();
}

/// Polls until `selector` matches something under `root` (the mount fetches
/// settle over several microtask/animate turns), then gives it a few more
/// turns to paint the final state.
async fn wait_for(root: &web_sys::Element, selector: &str) -> bool {
    for _ in 0..100 {
        if root.query_selector(selector).unwrap().is_some() {
            ticks(10).await;
            return true;
        }
        ticks(5).await;
    }
    false
}

// ---------------------------------------------------------------------------
// The fetch stub
//
// The admin pages fetch on mount (the pending enrollment, the settings), so
// a fixture-driven render needs the network it can see. The stub replaces
// `window.fetch` with a plain JS function (built through the `Function`
// constructor, so no typed-Promise juggling on the Rust side) that records
// every `METHOD url` into `window.__adminCalls` and answers by scenario:
//
// - `none`        — everything 401 `unauthorized` (the ordinary first visit);
// - `pending`     — `GET /api/admin/enrollment` answers a QR enrollment;
// - `settings`    — settings / otp-start / confirm / config / me fixtures;
// - `slow-login`  — `POST /api/login` stays pending until the test releases
//                   it through `window.__adminReleaseLogin()`.
//
// Real endpoint *ordering* against a live backend remains Task 12's job (the
// brief says so); here the call log only pins which calls a flow makes.
// ---------------------------------------------------------------------------

const FETCH_STUB_BODY: &str = r#"
const url = typeof input === 'string' ? input : input.url;
const method = typeof input === 'string' ? 'GET' : (input.method || 'GET');
window.__adminCalls.push(method + ' ' + url);
const sc = window.__adminScenario || 'none';
function resp(status, body) {
  return new Response(JSON.stringify(body), { status: status, headers: { 'Content-Type': 'application/json' } });
}
function err(code, message) { return { error: { code: code, message: message } }; }
const SETTINGS = { siteTitle: '我的网盘', siteLogo: '', rootPath: '', publicAccess: true, streamMode: 'redirect', tenant: 'organizations', clientId: 'client-id', hasClientSecret: true, redirectUri: '', protectedFolders: [], hasFolderPassword: false };
const CONFIG = { siteTitle: '我的网盘', siteLogo: '', publicAccess: true, adminConfigured: true, setupRequired: false, migrationRequired: false, authorized: false };
function enroll(qr) { return { qrDataUrl: 'data:image/png;base64,' + qr, expiresAt: 1893456000 }; }
if (sc === 'slow-login' && url.indexOf('/api/login') !== -1) {
  return new Promise(function (resolve) {
    window.__adminReleaseLogin = function () { resolve(resp(200, { ok: true })); };
  });
}
if (url.indexOf('/api/admin/enrollment/confirm') !== -1) {
  return Promise.resolve(sc === 'settings' ? resp(200, { ok: true }) : resp(401, err('unauthorized', '未登录')));
}
if (sc === 'pending' && url.indexOf('/api/admin/enrollment') !== -1) {
  return Promise.resolve(resp(200, enroll('PENDINGQR')));
}
if (sc === 'settings') {
  if (url.indexOf('/api/settings') !== -1) return Promise.resolve(resp(200, SETTINGS));
  if (url.indexOf('/api/admin/otp/start') !== -1) return Promise.resolve(resp(200, enroll('RESETQR')));
  if (url.indexOf('/api/config') !== -1) return Promise.resolve(resp(200, CONFIG));
  if (url.indexOf('/api/me') !== -1) return Promise.resolve(resp(200, { adminAuthenticated: true, canRead: true }));
}
return Promise.resolve(resp(401, err('unauthorized', '未登录')));
"#;

fn install_fetch_stub(scenario: &str) {
    let window = web_sys::window().unwrap();
    let global = js_sys::global();
    let function_ctor = js_sys::Reflect::get(&global, &JsValue::from("Function")).unwrap();
    let function_ctor: js_sys::Function = function_ctor.dyn_into().unwrap();
    let args = js_sys::Array::new();
    args.push(&JsValue::from("input"));
    args.push(&JsValue::from(FETCH_STUB_BODY));
    let fetch_fn = js_sys::Reflect::construct(&function_ctor, &args).unwrap();
    js_sys::Reflect::set(
        &global,
        &JsValue::from("__adminCalls"),
        &js_sys::Array::new(),
    )
    .unwrap();
    js_sys::Reflect::set(
        &global,
        &JsValue::from("__adminScenario"),
        &JsValue::from(scenario),
    )
    .unwrap();
    // The stub reads its scenario/calls off `window`; `js_sys::global()` is
    // the window in a browser realm, so one set of props serves both.
    js_sys::Reflect::set(window.unchecked_ref(), &JsValue::from("fetch"), &fetch_fn).unwrap();
}

fn stub_calls() -> Vec<String> {
    let global = js_sys::global();
    let calls = js_sys::Reflect::get(&global, &JsValue::from("__adminCalls"))
        .unwrap()
        .dyn_into::<js_sys::Array>()
        .unwrap();
    let mut out = Vec::new();
    for i in 0..calls.length() {
        out.push(
            calls
                .get(i)
                .as_string()
                .unwrap_or_else(|| "<non-string>".to_string()),
        );
    }
    out
}

fn release_slow_login() {
    let global = js_sys::global();
    let release = js_sys::Reflect::get(&global, &JsValue::from("__adminReleaseLogin")).unwrap();
    let func = release.dyn_into::<js_sys::Function>().unwrap();
    func.call0(&JsValue::NULL).unwrap();
}

// ---------------------------------------------------------------------------
// Fixtures + harness
// ---------------------------------------------------------------------------

fn config(migration_required: bool, setup_required: bool) -> Config {
    Config {
        site_title: "我的网盘".to_string(),
        site_logo: String::new(),
        public_access: true,
        admin_configured: !setup_required,
        setup_required,
        migration_required,
        authorized: false,
    }
}

#[derive(Properties, PartialEq)]
struct AdminHarnessProps {
    config: Config,
    admin_authenticated: bool,
    recover: bool,
}

#[function_component(AdminHarness)]
fn admin_harness(props: &AdminHarnessProps) -> Html {
    let site: SiteStore = use_site_store();
    html! {
        <BrowserRouter>
            <AdminView
                config={props.config.clone()}
                admin_authenticated={props.admin_authenticated}
                {site}
                recover={props.recover}
            />
        </BrowserRouter>
    }
}

fn render_admin(root: &web_sys::Element, props: AdminHarnessProps) -> yew::Renderer<AdminHarness> {
    yew::Renderer::<AdminHarness>::with_root_and_props(root.clone().into(), props)
}

async fn render_login_form(root_id: &str, cfg: Config, recover: bool) -> web_sys::Element {
    let root = root_with_id(root_id);
    let _handle = render_admin(
        &root,
        AdminHarnessProps {
            config: cfg,
            admin_authenticated: false,
            recover,
        },
    )
    .render();
    ticks(10).await;
    root
}

/// The pending-enrollment QR is the sole `<img>` AdminLogin renders, and its
/// data URL must appear nowhere as text (the setup task's rule, reused).
fn qr_img(root: &web_sys::Element) -> Option<web_sys::Element> {
    root.query_selector("img").unwrap()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[wasm_bindgen_test]
fn login_mode_precedence_is_recover_then_migration_then_login() {
    // The pure rule the three doors render from (brief Step 1, host-side).
    assert_eq!(login_mode(true, true, false), LoginMode::Recover);
    assert_eq!(login_mode(true, false, false), LoginMode::Recover);
    assert_eq!(login_mode(true, true, true), LoginMode::Recover);
    assert_eq!(login_mode(false, true, false), LoginMode::Migrate);
    assert_eq!(login_mode(false, true, true), LoginMode::Login);
    assert_eq!(login_mode(false, false, false), LoginMode::Login);
    assert_eq!(login_mode(false, false, true), LoginMode::Login);
}

#[wasm_bindgen_test]
async fn admin_login_mode_renders_code_form_and_rejects_short_code_locally() {
    install_fetch_stub("none");
    let root = render_login_form("admin-login-root", config(false, false), false).await;

    let text = root.text_content().unwrap_or_default();
    assert!(text.contains("我的网盘"), "site title missing: {text}");
    assert!(
        text.contains("输入认证器 App 上显示的 6 位动态码。"),
        "login hint missing: {text}"
    );
    let recover_link = link_by_text(&root, "用本机恢复令牌");
    assert_eq!(
        recover_link.get_attribute("href").as_deref(),
        Some("/admin/recover")
    );

    // An empty/short code is refused on the form, before any request spends
    // one of the caller's allowed attempts.
    let submit = button_by_text(&root, "登录");
    click(submit.as_ref());
    ticks(10).await;
    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("请输入 6 位动态码。"),
        "short-code rejection missing: {text}"
    );
    assert!(
        stub_calls().iter().all(|call| !call.contains("/api/login")),
        "a refused code must not reach the network: {:?}",
        stub_calls()
    );
}

#[wasm_bindgen_test]
async fn admin_migrate_mode_renders_legacy_password_form() {
    install_fetch_stub("none");
    let root = render_login_form("admin-migrate-root", config(true, false), false).await;

    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("这个实例还在用旧版的访问口令。"),
        "migrate hint missing: {text}"
    );
    assert!(
        text.contains("系统会引导你绑定管理员认证器"),
        "migrate consequence missing: {text}"
    );
    assert!(text.contains("原口令"), "password label missing: {text}");
    assert!(
        root.query_selector("#legacy-password").unwrap().is_some(),
        "legacy password input missing: {text}"
    );
    assert!(
        root.query_selector("#admin-code").unwrap().is_none(),
        "the code door must not render while migration is the only credential: {text}"
    );
    let recover_link = link_by_text(&root, "使用恢复令牌");
    assert_eq!(
        recover_link.get_attribute("href").as_deref(),
        Some("/admin/recover")
    );

    let submit = button_by_text(&root, "验证并开始绑定");
    click(submit.as_ref());
    ticks(10).await;
    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("请输入原来的旧口令。"),
        "empty-password rejection missing: {text}"
    );
}

#[wasm_bindgen_test]
async fn admin_recover_mode_renders_token_form_and_wins_over_migration() {
    install_fetch_stub("none");
    // `/admin/recover` forces the recovery door even on a legacy instance.
    let root = render_login_form("admin-recover-root", config(true, false), true).await;

    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("把输出的一次性令牌粘贴到下面。"),
        "recover hint missing: {text}"
    );
    assert!(
        text.contains("令牌 15 分钟内有效，且只能使用一次。"),
        "token lifetime missing: {text}"
    );
    assert!(
        text.contains("一次性恢复令牌"),
        "token label missing: {text}"
    );
    assert!(
        root.query_selector("#recovery-token").unwrap().is_some(),
        "recovery token input missing: {text}"
    );
    assert!(
        root.query_selector("#legacy-password").unwrap().is_none(),
        "recover must win over migrate: {text}"
    );
    let back = link_by_text(&root, "返回管理员登录");
    assert_eq!(back.get_attribute("href").as_deref(), Some("/admin"));

    let submit = button_by_text(&root, "兑换令牌并开始绑定");
    click(submit.as_ref());
    ticks(10).await;
    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("请粘贴本机命令输出的一次性恢复令牌。"),
        "empty-token rejection missing: {text}"
    );
}

#[wasm_bindgen_test]
async fn admin_login_setup_required_notice_points_at_the_wizard() {
    install_fetch_stub("none");
    let root = render_login_form("admin-setup-note-root", config(false, true), false).await;

    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("这个实例还没有初始化，没有可以验证的动态码。"),
        "uninitialised notice missing: {text}"
    );
    let setup_link = link_by_text(&root, "前往初始化");
    assert_eq!(setup_link.get_attribute("href").as_deref(), Some("/setup"));
}

#[wasm_bindgen_test]
async fn admin_login_mount_recovers_pending_enrollment_and_cancel_returns() {
    install_fetch_stub("pending");
    let root = root_with_id("admin-pending-root");
    let _handle = render_admin(
        &root,
        AdminHarnessProps {
            config: config(false, false),
            admin_authenticated: false,
            recover: false,
        },
    )
    .render();

    assert!(
        wait_for(&root, "img").await,
        "pending enrollment QR never rendered: {} calls={:?}",
        root.text_content().unwrap_or_default(),
        stub_calls()
    );
    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("绑定管理员认证器"),
        "QR title missing: {text}"
    );
    let img = qr_img(&root).expect("QR image missing");
    assert_eq!(
        img.get_attribute("src").as_deref(),
        Some("data:image/png;base64,PENDINGQR"),
        "the recovered pending QR must be the one the server re-issued"
    );
    assert!(
        !text.contains("PENDINGQR"),
        "the QR data URL must appear only as the img src: {text}"
    );
    // AdminLogin hands EnrollmentForm a cancel (unlike the settings reset).
    let cancel = button_by_text(&root, "取消");
    click(cancel.as_ref());
    ticks(10).await;
    assert!(
        root.query_selector("#admin-code").unwrap().is_some(),
        "cancel must return to the login door: {}",
        root.text_content().unwrap_or_default()
    );
}

#[wasm_bindgen_test]
async fn admin_login_busy_disables_submit_until_the_request_lands() {
    install_fetch_stub("slow-login");
    let root = render_login_form("admin-busy-root", config(false, false), false).await;

    let input = input_by_id(&root, "admin-code");
    type_into(&input, "123456");
    ticks(10).await;

    let submit = button_by_text(&root, "登录");
    click(submit.as_ref());
    ticks(10).await;

    let busy_submit = button_by_text(&root, "登录中…");
    assert!(
        busy_submit.disabled(),
        "the shared busy flag must disable the submit while the login is in flight"
    );
    // A second click lands on a disabled button: still exactly one request.
    click(busy_submit.as_ref());
    ticks(10).await;
    let login_calls = stub_calls()
        .iter()
        .filter(|call| call.contains("POST") && call.contains("/api/login"))
        .count();
    assert_eq!(
        login_calls,
        1,
        "busy must block a duplicate login: {:?}",
        stub_calls()
    );

    release_slow_login();
    ticks(20).await;
}

#[wasm_bindgen_test]
async fn admin_settings_branch_loads_form_and_gates_credential_save() {
    install_fetch_stub("settings");
    let root = root_with_id("admin-settings-root");
    let _handle = render_admin(
        &root,
        AdminHarnessProps {
            config: config(false, false),
            admin_authenticated: true,
            recover: false,
        },
    )
    .render();

    assert!(
        wait_for(&root, "#clientId").await,
        "settings form never loaded: {}",
        root.text_content().unwrap_or_default()
    );
    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("管理员设置"),
        "settings title missing: {text}"
    );
    assert!(
        text.contains("还没有连接 OneDrive，设置保存后需要授权一次才能浏览文件。"),
        "unconnected notice missing (authorized=false fixture): {text}"
    );
    let authorize = link_by_text(&root, "前往授权");
    assert_eq!(
        authorize.get_attribute("href").as_deref(),
        Some("/authorize")
    );
    // The connection row names the re-authorization door.
    let reauth = link_by_text(&root, "重新授权");
    assert_eq!(
        reauth.get_attribute("href").as_deref(),
        Some("/api/auth/start"),
        "重新授权 must hand the browser to the auth start path"
    );
    assert!(text.contains("● 未连接"), "status row missing: {text}");
    assert!(
        text.contains("全部留空表示保持不变。"),
        "Azure keep-if-blank hint missing: {text}"
    );
    assert!(
        text.contains("密钥不会回显；留空表示保持已保存的那个，填入新值则替换。"),
        "secret hint missing: {text}"
    );

    // Prefilled from the fixture view; the secret itself stays blank.
    assert_eq!(input_by_id(&root, "clientId").value(), "client-id");
    let secret = input_by_id(&root, "clientSecret");
    assert_eq!(
        secret.value(),
        "",
        "the stored secret must never be prefilled"
    );
    assert_eq!(
        secret.placeholder(),
        "留空保持不变",
        "a stored secret must advertise keep-if-blank"
    );

    // Editing a credential surfaces the confirmation checkbox naming it…
    let client_id = input_by_id(&root, "clientId");
    type_into(&client_id, "other-id");
    ticks(10).await;
    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains(
            "我确认：本次保存将修改 client_id，已保存的微软授权会被清除，之后需要重新登录。"
        ),
        "credential confirmation copy missing: {text}"
    );

    // …and saving without the tick is refused locally, before any PUT.
    let save = button_by_text(&root, "保存设置");
    click(save.as_ref());
    ticks(10).await;
    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("本次保存会修改 Azure 凭据并清除已保存的授权，需要重新登录 Microsoft。请勾选下方确认框。"),
        "unticked credential save must be refused: {text}"
    );
    assert!(
        stub_calls().iter().all(|call| !call.starts_with("PUT")),
        "an unticked credential save must not reach the network: {:?}",
        stub_calls()
    );

    // Ticking the box lets the same save through; the fixture answers PUT
    // with the (unchanged) view, and the drop-token flag the save computed
    // before the write raises the re-authentication notice.
    let confirm = input_by_id(&root, "confirmReauth");
    set_checked(&confirm, true);
    ticks(10).await;
    let save = button_by_text(&root, "保存设置");
    click(save.as_ref());
    ticks(30).await;
    let text = root.text_content().unwrap_or_default();
    assert!(
        stub_calls()
            .iter()
            .any(|call| call.starts_with("PUT") && call.contains("/api/settings")),
        "a ticked credential save must PUT: {:?}",
        stub_calls()
    );
    assert!(
        text.contains("凭据已变更，必须重新授权"),
        "the post-save reauth notice missing: {text}"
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
async fn admin_settings_selects_display_saved_values() {
    install_fetch_stub("settings");
    let root = root_with_id("admin-settings-selects-root");
    let _handle = render_admin(
        &root,
        AdminHarnessProps {
            config: config(false, false),
            admin_authenticated: true,
            recover: false,
        },
    )
    .render();

    assert!(
        wait_for(&root, "#clientId").await,
        "settings form never loaded: {}",
        root.text_content().unwrap_or_default()
    );
    ticks(10).await;

    // The fixture's saved values are the FIRST options (tenant
    // organizations, streamMode redirect). Without `selected=` on the
    // options, Yew's `value=` attribute does not establish selectedness
    // and the browser auto-selects the LAST option, so the settings page
    // would display custom/proxy for an instance saved as
    // organizations/redirect (Task 12 fix round 1, defect 2). Assert the
    // DOM selectedness right after mount, with no interaction.
    let tenant = select_by_id(&root, "tenant");
    assert_eq!(
        tenant.value(),
        "organizations",
        "tenant select must display the saved value after mount"
    );
    assert_eq!(tenant.selected_index(), 0, "organizations must be selected");

    let stream = select_by_id(&root, "streamMode");
    assert_eq!(
        stream.value(),
        "redirect",
        "streamMode select must display the saved value after mount"
    );
    assert_eq!(stream.selected_index(), 0, "redirect must be selected");
}

#[wasm_bindgen_test]
async fn admin_settings_reset_flow_reuses_enrollment_and_returns_to_start() {
    install_fetch_stub("settings");
    let root = root_with_id("admin-reset-root");
    let _handle = render_admin(
        &root,
        AdminHarnessProps {
            config: config(false, false),
            admin_authenticated: true,
            recover: false,
        },
    )
    .render();

    assert!(
        wait_for(&root, "#resetCurrentCode").await,
        "reset start form never rendered: {}",
        root.text_content().unwrap_or_default()
    );
    let text = root.text_content().unwrap_or_default();
    assert!(text.contains("重置认证器"), "reset section missing: {text}");
    assert!(
        text.contains("先输入它现在显示的 6 位动态码，再扫描新的二维码并确认。"),
        "reset hint missing: {text}"
    );

    // A short current code is refused locally (no attempt spent).
    let start = button_by_text(&root, "开始重置");
    click(start.as_ref());
    ticks(10).await;
    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("请输入当前认证器上的 6 位动态码。"),
        "short reset code must be refused: {text}"
    );

    // Prove the current authenticator: the QR stage replaces the start form.
    let current = input_by_id(&root, "resetCurrentCode");
    type_into(&current, "123456");
    ticks(10).await;
    let start = button_by_text(&root, "开始重置");
    click(start.as_ref());
    assert!(
        wait_for(&root, "img").await,
        "reset QR never rendered: {}",
        root.text_content().unwrap_or_default()
    );
    let img = qr_img(&root).expect("reset QR image missing");
    assert_eq!(
        img.get_attribute("src").as_deref(),
        Some("data:image/png;base64,RESETQR")
    );
    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("返回只是把这个区域切回输入框：待完成的重置记录仍然保留（约 15 分钟），这期间重新开始会被拒绝。"),
        "the back-button honesty hint missing: {text}"
    );
    // The reset EnrollmentForm is given no cancel: 返回上一步 is the page's
    // own button, and there must be no second, dead cancel affordance.
    let buttons = root.query_selector_all("button").unwrap();
    let mut labels = Vec::new();
    for i in 0..buttons.length() {
        let el: web_sys::Element = buttons.item(i).unwrap().dyn_into().unwrap();
        labels.push(el.text_content().unwrap_or_default());
    }
    assert!(
        labels.iter().all(|label| !label.contains("取消")),
        "a reset has no cancel endpoint, so no cancel button may render: {labels:?}"
    );

    // 返回上一步 only moves the screen back to the start form…
    let back = button_by_text(&root, "返回上一步");
    click(back.as_ref());
    ticks(10).await;
    assert!(
        root.query_selector("#resetCurrentCode").unwrap().is_some(),
        "returning must restore the start form: {}",
        root.text_content().unwrap_or_default()
    );

    // …and starting again re-stages, then confirming lands on the done panel.
    let current = input_by_id(&root, "resetCurrentCode");
    type_into(&current, "123456");
    ticks(10).await;
    let start = button_by_text(&root, "开始重置");
    click(start.as_ref());
    assert!(
        wait_for(&root, "#enrollment-code").await,
        "second QR never rendered"
    );

    let code = input_by_id(&root, "enrollment-code");
    type_into(&code, "654321");
    ticks(10).await;
    let confirm = button_by_text(&root, "确认并完成绑定");
    click(confirm.as_ref());
    for _ in 0..100 {
        let text = root.text_content().unwrap_or_default();
        if text.contains("新的认证器已生效") {
            break;
        }
        ticks(5).await;
    }
    let text = root.text_content().unwrap_or_default();
    assert!(
        text.contains("新的认证器已生效"),
        "reset completion panel missing: {text}"
    );
    assert!(
        text.contains("其它设备上的管理员会话已失效，需要用新认证器重新登录。"),
        "reset completion consequence missing: {text}"
    );

    // The fixture saw the two-stage flow in order: start (twice, across the
    // 返回上一步), then confirm, then the config refresh.
    let calls = stub_calls();
    let starts: Vec<usize> = calls
        .iter()
        .enumerate()
        .filter(|(_, call)| call.contains("/api/admin/otp/start"))
        .map(|(index, _)| index)
        .collect();
    let confirms: Vec<usize> = calls
        .iter()
        .enumerate()
        .filter(|(_, call)| call.contains("/api/admin/enrollment/confirm"))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(
        starts.len(),
        2,
        "expected start, back, start again: {calls:?}"
    );
    assert_eq!(confirms.len(), 1, "expected one confirm: {calls:?}");
    assert!(
        starts[1] < confirms[0],
        "confirm must follow the second start: {calls:?}"
    );
}
