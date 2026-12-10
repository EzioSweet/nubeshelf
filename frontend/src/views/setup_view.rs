//! 首次设置向导 — the only screen an uninitialised instance shows.
//!
//! A port of the old Solid `SetupView.tsx`. **Two phases**: `POST /api/setup`
//! stages the Azure and site settings beside a fresh TOTP secret and returns
//! that secret's QR; nothing is committed until a six-digit code from the QR
//! checks out via `POST /api/setup/confirm`. That ordering closes the
//! first-run exposure window: between opening the wizard and binding an
//! authenticator the instance used to be fully configured and reachable with
//! the owner's own Azure credentials.
//!
//! The form's starting values are built locally ([`default_setup_form`]),
//! not prefilled from the server: `/api/config` carries no Azure prefill,
//! and `/setup` is only reachable on an instance that has never been
//! configured, so the defaults *are* the state.
//!
//! The QR is the only copy of the code, so a page refresh calls
//! `get_setup_qr` on mount and puts it back rather than stranding the owner
//! in front of a form whose next submit would 409. 重新填写 is the other
//! escape, and it goes through `DELETE /api/setup` — the only endpoint that
//! can release the pending slot, used only when it succeeds.
//!
//! The stage transitions are pure functions ([`recover_outcome`],
//! [`submit_outcome`], [`confirm_outcome`], [`cancel_outcome`]) so the whole
//! wizard's state machine is host-testable without a DOM or a server; the
//! component below only runs the calls and applies their outcomes. Async
//! submit/confirm/cancel live here (the parent of `EnrollmentForm`), which
//! owns `busy`/`error` and hands them down.

use stylist::Style;
use stylist::css;
use wasm_bindgen::JsCast;
use yew::prelude::*;
use yew_router::prelude::*;

use crate::api::client::ApiError;
use crate::api::setup::{
    AUTH_START_PATH, SetupForm, TenantChoice, cancel_setup, confirm_setup, default_setup_form,
    get_setup_qr, post_setup, setup_payload_from_form,
};
use crate::components::enrollment_form::EnrollmentForm;
use crate::route::Route;
use crate::state::site::SiteStore;
use crate::types::{Config, Enrollment, StreamMode};

#[derive(Properties, PartialEq)]
pub struct SetupViewProps {
    /// The `/api/config` payload the shell fetched. Only `authorized` is
    /// read (for the confirmed panel); there is no prefill any more.
    pub config: Config,
    /// Re-reads `/api/config` (and the session) in the shell, so the guard
    /// sees the new state after staging and after confirming.
    pub site: SiteStore,
}

/// The wizard's internal stage: the settings form, the staged enrollment's
/// QR screen, or done (the code was accepted and the batch committed).
#[derive(Debug, Clone, PartialEq)]
pub enum SetupStage {
    Form,
    Enrollment(Enrollment),
    Confirmed,
}

/// What the mount-time QR recovery decided.
#[derive(Debug, Clone, PartialEq)]
pub struct RecoverOutcome {
    /// A pending enrollment to show, when this browser already started one.
    pub enrollment: Option<Enrollment>,
    /// Why there is nothing to show; `""` for the ordinary first visit.
    pub error: String,
}

/// The message the mount-time recovery leaves behind.
///
/// A refresh, a second tab, or a come-back-later lands here with a live
/// `nubeshelf_setup` cookie and no QR on screen. `401 unauthorized` means there
/// is nothing pending — the ordinary first visit — and leaves the form in
/// place silently; `401 enrollment_expired` means there *was* one and it
/// timed out, and says so rather than letting the owner retype everything
/// in silence.
pub fn recover_outcome(result: &Result<Enrollment, ApiError>) -> RecoverOutcome {
    match result {
        Ok(enrollment) => RecoverOutcome {
            enrollment: Some(enrollment.clone()),
            error: String::new(),
        },
        Err(error) if error.code == "enrollment_expired" => RecoverOutcome {
            enrollment: None,
            error: "上一次绑定已过期，请重新填写设置。".to_string(),
        },
        Err(_) => RecoverOutcome {
            enrollment: None,
            error: String::new(),
        },
    }
}

/// What a form submit decided.
#[derive(Debug, Clone, PartialEq)]
pub struct SubmitOutcome {
    pub stage: SetupStage,
    pub error: String,
    /// Stage-then-refresh: a successful stage re-reads the config (the
    /// parent owns the config signal and the landing guard) even though
    /// nothing has been committed yet.
    pub refresh: bool,
}

/// Applies a `POST /api/setup` answer. `recovered` is the mount-recovery
/// answer, taken only when the stage call itself answered
/// `enrollment_in_progress` (409): a record already exists for this browser,
/// so show *it* instead of a 409 the owner cannot act on. When that recovery
/// in turn reports the record expired, the expired hint replaces the 409's
/// message, exactly as the mount recovery would have said it.
pub fn submit_outcome(
    result: &Result<Enrollment, ApiError>,
    recovered: Option<&Result<Enrollment, ApiError>>,
) -> SubmitOutcome {
    match result {
        Ok(enrollment) => SubmitOutcome {
            stage: SetupStage::Enrollment(enrollment.clone()),
            error: String::new(),
            refresh: true,
        },
        Err(error) if error.code == "enrollment_in_progress" => {
            let (stage, message) = match recovered {
                Some(Ok(enrollment)) => (
                    SetupStage::Enrollment(enrollment.clone()),
                    describe_error(error, "保存失败，请重试"),
                ),
                Some(Err(recovery)) if recovery.code == "enrollment_expired" => (
                    SetupStage::Form,
                    recover_outcome(&Err(recovery.clone())).error,
                ),
                _ => (SetupStage::Form, describe_error(error, "保存失败，请重试")),
            };
            SubmitOutcome {
                stage,
                error: message,
                refresh: false,
            }
        }
        Err(error) => SubmitOutcome {
            stage: SetupStage::Form,
            error: describe_error(error, "保存失败，请重试"),
            refresh: false,
        },
    }
}

/// What a confirm decided.
#[derive(Debug, Clone, PartialEq)]
pub struct ConfirmOutcome {
    pub stage: SetupStage,
    pub error: String,
    /// A successful confirm re-reads the config so the guard re-runs and
    /// navigates on to the Microsoft sign-in or the browser.
    pub refresh: bool,
}

/// Applies a `POST /api/setup/confirm` answer to the current stage.
///
/// Success clears the enrollment and sets `Confirmed`. A failed confirm
/// keeps the QR on screen — the code was wrong, not the enrollment — except
/// for `enrollment_expired` / `unauthorized`, which say there is nothing
/// left to confirm and return to the form.
pub fn confirm_outcome(result: &Result<(), ApiError>, current: &SetupStage) -> ConfirmOutcome {
    match result {
        Ok(()) => ConfirmOutcome {
            stage: SetupStage::Confirmed,
            error: String::new(),
            refresh: true,
        },
        Err(error) if error.code == "enrollment_expired" || error.code == "unauthorized" => {
            ConfirmOutcome {
                stage: SetupStage::Form,
                error: describe_error(error, "确认失败，请重试"),
                refresh: false,
            }
        }
        Err(error) => ConfirmOutcome {
            stage: current.clone(),
            error: describe_error(error, "确认失败，请重试"),
            refresh: false,
        },
    }
}

/// What a cancel （重新填写） decided.
#[derive(Debug, Clone, PartialEq)]
pub struct CancelOutcome {
    pub stage: SetupStage,
    pub error: String,
}

/// Applies a `DELETE /api/setup` answer. Only success returns to the form:
/// if the delete fails the pending record is still there, so the QR stays on
/// screen — hiding it would leave the owner with a form whose every submit
/// answers `409 enrollment_in_progress` for no visible reason.
pub fn cancel_outcome(result: &Result<(), ApiError>, current: &SetupStage) -> CancelOutcome {
    match result {
        Ok(()) => CancelOutcome {
            stage: SetupStage::Form,
            error: String::new(),
        },
        Err(error) => CancelOutcome {
            stage: current.clone(),
            error: describe_error(error, "取消失败，请重试"),
        },
    }
}

/// The one check the form makes itself, and only because the backend makes
/// it: an empty client id cannot work. Checked here rather than with a
/// `required` attribute so the message is the backend's own Chinese copy —
/// a native validation tooltip comes out in the browser's language.
pub fn validate_client_id(form: &SetupForm) -> Result<(), String> {
    if form.client_id.trim().is_empty() {
        Err("Client ID 不能为空".to_string())
    } else {
        Ok(())
    }
}

/// The message a failed setup call should show.
///
/// Branching on `code`, never on the message. `otp_replayed` earns its own
/// words because the code was right and already spent, so retrying the same
/// one can only fail again.
pub fn describe_error(error: &ApiError, fallback: &str) -> String {
    if error.code == "otp_replayed" {
        return "这个动态码刚刚已经用过，等认证器显示下一个再试。".to_string();
    }
    if error.message.is_empty() {
        fallback.to_string()
    } else {
        error.message.clone()
    }
}

/// The tenant select's options; anything else is a tenant id and goes
/// through the custom text field.
const TENANT_OPTIONS: [(TenantChoice, &str); 3] = [
    (
        TenantChoice::Organizations,
        "organizations（工作/学校账户）",
    ),
    (TenantChoice::Consumers, "consumers（个人版 OneDrive）"),
    (TenantChoice::Custom, "自定义（直接填租户 ID）"),
];

const STREAM_MODE_OPTIONS: [(StreamMode, &str); 2] = [
    (StreamMode::Redirect, "redirect（微软直链，服务器零带宽）"),
    (StreamMode::Proxy, "proxy（经本服务器转发）"),
];

fn tenant_choice_value(choice: TenantChoice) -> &'static str {
    match choice {
        TenantChoice::Organizations => "organizations",
        TenantChoice::Consumers => "consumers",
        TenantChoice::Custom => "custom",
    }
}

fn tenant_choice_from_value(value: &str) -> TenantChoice {
    match value {
        "consumers" => TenantChoice::Consumers,
        "custom" => TenantChoice::Custom,
        _ => TenantChoice::Organizations,
    }
}

fn stream_mode_value(mode: StreamMode) -> &'static str {
    match mode {
        StreamMode::Redirect => "redirect",
        StreamMode::Proxy => "proxy",
    }
}

fn stream_mode_from_value(value: &str) -> StreamMode {
    match value {
        "proxy" => StreamMode::Proxy,
        _ => StreamMode::Redirect,
    }
}

fn origin() -> String {
    web_sys::window()
        .and_then(|window| window.location().origin().ok())
        .unwrap_or_default()
}

fn setup_view_style() -> Style {
    Style::new(css!(
        r##"
        display: flex;
        flex: 1;
        justify-content: center;
        padding: var(--space-6) var(--space-4);

        & .card {
            /* Named container for the form's own two-column rows: they
               answer to the card's width (content-box, padding already
               excluded), so the pair splits exactly when the card —
               not the viewport — can hold two readable fields. */
            container-type: inline-size;
            container-name: setup-card;
            width: 100%;
            max-width: 640px;
            padding: var(--space-5);
            border-radius: var(--radius-lg);
            background: var(--bg);
            box-shadow: var(--shadow);
        }

        & .title {
            margin: 0 0 var(--space-1);
            font-size: 1.2rem;
            font-weight: 500;
            text-wrap: balance;
        }

        & .subtitle {
            margin: 0 0 var(--space-5);
            color: var(--muted);
        }

        & .form {
            display: flex;
            flex-direction: column;
            gap: var(--space-4);
        }

        & .field {
            display: flex;
            flex-direction: column;
            gap: var(--space-2);
        }

        & .row {
            display: grid;
            grid-template-columns: 1fr;
            gap: var(--space-4);
        }

        @container setup-card (min-width: 576px) {
            & .row {
                grid-template-columns: 1fr 1fr;
            }
        }

        /* A grid item's default min-width:auto lets an input push its track
           past the card; the field opts out on its own. */
        & .row > .field {
            min-width: 0;
        }

        & .label {
            font-size: 0.9rem;
            font-weight: 500;
        }

        & .optional {
            color: var(--text-faint);
            font-weight: 400;
        }

        & .input,
        & .select {
            box-sizing: border-box;
            width: 100%;
            padding: var(--space-2) var(--space-3);
            border: 0;
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-recessed);
            color: var(--text);
            font-family: inherit;
            font-size: 0.95rem;
            transition: box-shadow 200ms ease-out;
        }

        & .input:focus,
        & .select:focus {
            box-shadow: var(--neu-recessed-focus);
            outline: none;
        }

        & .mono {
            font-family: var(--font-mono);
            font-size: 0.85rem;
        }

        & .hint {
            margin: 0;
            color: var(--muted);
            font-size: 0.8rem;
            line-height: 1.5;
        }

        & .notice {
            margin: 0;
            color: var(--muted);
            font-size: 0.85rem;
        }

        & .link {
            margin-left: var(--space-2);
            color: var(--accent);
            font-weight: 500;
            text-decoration: none;
        }

        & .link:hover {
            text-decoration: underline;
        }

        & .link-inline {
            color: var(--accent);
            font-weight: 500;
            text-decoration: none;
        }

        & .link-inline:hover {
            text-decoration: underline;
        }

        & .actions {
            display: flex;
            align-items: center;
            gap: var(--space-3);
            margin-top: var(--space-2);
        }

        & .submit,
        & .authorize {
            padding: var(--space-2) var(--space-5);
            border: 0;
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-raised-sm);
            color: var(--accent);
            font-family: inherit;
            font-size: 0.95rem;
            font-weight: 500;
            text-decoration: none;
            cursor: pointer;
            transition: box-shadow 200ms ease-out, color 200ms ease-out;
        }

        & .submit:hover:not(:disabled),
        & .authorize:hover {
            box-shadow: var(--neu-raised-xs);
            color: var(--accent-hover);
        }

        & .submit:active:not(:disabled),
        & .authorize:active {
            box-shadow: var(--neu-recessed-sm);
        }

        & .submit:focus-visible,
        & .authorize:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 2px;
        }

        & .submit:disabled {
            box-shadow: var(--neu-recessed-sm);
            color: var(--text-faint);
            cursor: not-allowed;
        }

        & .error {
            padding: var(--space-3);
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            color: var(--danger);
            font-size: 0.9rem;
        }

        & .saved {
            display: flex;
            flex-direction: column;
            gap: var(--space-3);
            margin-top: var(--space-4);
            padding: var(--space-4);
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-recessed);
        }

        & .saved-title {
            margin: 0;
            color: var(--success);
            font-weight: 500;
        }

        & .saved-text {
            margin: 0;
            color: var(--muted);
            font-size: 0.85rem;
        }
    "##
    ))
    .expect("built-in component stylesheet must parse")
}

/// Reads an input's current value out of an event target.
fn input_value(event: &InputEvent) -> Option<String> {
    event
        .target()
        .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok())
        .map(|input| input.value())
}

fn select_value(event: &Event) -> Option<String> {
    event
        .target()
        .and_then(|target| target.dyn_into::<web_sys::HtmlSelectElement>().ok())
        .map(|select| select.value())
}

#[function_component(SetupView)]
pub fn setup_view(props: &SetupViewProps) -> Html {
    let style = setup_view_style();
    let form = use_state_eq(|| default_setup_form(&origin()));
    let stage = use_state_eq(|| SetupStage::Form);
    let busy = use_state_eq(|| false);
    let error = use_state_eq(String::new);

    // Mount: pick up an enrollment this browser already started. The QR is
    // the only copy of the code, so a refresh must restore it in place of
    // the form instead of stranding the owner before a 409.
    {
        let stage = stage.clone();
        let error = error.clone();
        use_effect_with((), move |_| {
            yew::platform::spawn_local(async move {
                let outcome = recover_outcome(&get_setup_qr().await);
                if let Some(enrollment) = outcome.enrollment {
                    stage.set(SetupStage::Enrollment(enrollment));
                }
                if !outcome.error.is_empty() {
                    error.set(outcome.error);
                }
            });
            || {}
        });
    }

    // --- field handlers: one functional patch per input -------------------

    let patch_text = |apply: fn(&mut SetupForm, String)| {
        let form = form.clone();
        Callback::from(move |event: InputEvent| {
            if let Some(value) = input_value(&event) {
                let mut next = (*form).clone();
                apply(&mut next, value);
                form.set(next);
            }
        })
    };
    let on_redirect_uri = patch_text(|form, value| form.redirect_uri = value);
    let on_client_secret = patch_text(|form, value| form.client_secret = value);
    let on_site_title = patch_text(|form, value| form.site_title = value);
    let on_site_logo = patch_text(|form, value| form.site_logo = value);
    let on_root_path = patch_text(|form, value| form.root_path = value);
    let on_tenant_custom = patch_text(|form, value| form.tenant.custom = value);

    let on_client_id = {
        let form = form.clone();
        let error = error.clone();
        Callback::from(move |event: InputEvent| {
            if let Some(value) = input_value(&event) {
                // Clear the "cannot be empty" message as soon as the reason
                // for it is gone.
                let filled = !value.trim().is_empty();
                let mut next = (*form).clone();
                next.client_id = value;
                form.set(next);
                if filled && !error.is_empty() {
                    error.set(String::new());
                }
            }
        })
    };

    let on_tenant_choice = {
        let form = form.clone();
        Callback::from(move |event: Event| {
            if let Some(value) = select_value(&event) {
                let mut next = (*form).clone();
                next.tenant.choice = tenant_choice_from_value(&value);
                form.set(next);
            }
        })
    };

    let on_stream_mode = {
        let form = form.clone();
        Callback::from(move |event: Event| {
            if let Some(value) = select_value(&event) {
                let mut next = (*form).clone();
                next.stream_mode = stream_mode_from_value(&value);
                form.set(next);
            }
        })
    };

    // --- the three staged calls, stage-then-refresh -----------------------

    let on_submit_form = {
        let form = form.clone();
        let stage = stage.clone();
        let busy = busy.clone();
        let error = error.clone();
        let site = props.site.clone();
        let in_flight = *busy;
        Callback::from(move |event: SubmitEvent| {
            event.prevent_default();
            if in_flight {
                return;
            }
            if let Err(message) = validate_client_id(&form) {
                error.set(message);
                return;
            }
            let payload = setup_payload_from_form(&form);
            let stage = stage.clone();
            let busy = busy.clone();
            let error = error.clone();
            let site = site.clone();
            busy.set(true);
            error.set(String::new());
            yew::platform::spawn_local(async move {
                let result = post_setup(&payload).await;
                // A live record already exists for this browser: recover it
                // and show it instead of a 409 the owner cannot act on.
                let recovered = match &result {
                    Err(failure) if failure.code == "enrollment_in_progress" => {
                        Some(get_setup_qr().await)
                    }
                    _ => None,
                };
                let outcome = submit_outcome(&result, recovered.as_ref());
                stage.set(outcome.stage);
                error.set(outcome.error);
                if outcome.refresh {
                    site.refresh_config().await;
                }
                busy.set(false);
            });
        })
    };

    let on_confirm = {
        let stage = stage.clone();
        let busy = busy.clone();
        let error = error.clone();
        let site = props.site.clone();
        let in_flight = *busy;
        Callback::from(move |code: String| {
            if in_flight {
                return;
            }
            let current = (*stage).clone();
            let stage = stage.clone();
            let busy = busy.clone();
            let error = error.clone();
            let site = site.clone();
            busy.set(true);
            error.set(String::new());
            yew::platform::spawn_local(async move {
                let result = confirm_setup(&code).await.map(|_| ());
                let outcome = confirm_outcome(&result, &current);
                stage.set(outcome.stage);
                error.set(outcome.error);
                if outcome.refresh {
                    // The whole batch committed; re-running the guard moves
                    // the owner on to the Microsoft sign-in or the browser.
                    site.refresh_config().await;
                }
                busy.set(false);
            });
        })
    };

    let on_cancel = {
        let stage = stage.clone();
        let busy = busy.clone();
        let error = error.clone();
        let in_flight = *busy;
        Callback::from(move |_| {
            if in_flight {
                return;
            }
            let current = (*stage).clone();
            let stage = stage.clone();
            let busy = busy.clone();
            let error = error.clone();
            busy.set(true);
            error.set(String::new());
            yew::platform::spawn_local(async move {
                let result = cancel_setup().await.map(|_| ());
                let outcome = cancel_outcome(&result, &current);
                stage.set(outcome.stage);
                error.set(outcome.error);
                busy.set(false);
            });
        })
    };

    let current_form = (*form).clone();
    // `selected=` on each option, not just `value=` on the select: Yew's
    // select-level value attribute does not establish option selectedness,
    // and the browser falls back to the last option (Task 12 fix round 1,
    // defect 2). The selected option follows the same state the select's
    // value reflects.
    let tenant_options: Vec<Html> = TENANT_OPTIONS
        .iter()
        .map(|(choice, label)| {
            let selected = *choice == current_form.tenant.choice;
            html! {
                <option value={tenant_choice_value(*choice)} selected={selected}>{ *label }</option>
            }
        })
        .collect();
    let stream_options: Vec<Html> = STREAM_MODE_OPTIONS
        .iter()
        .map(|(mode, label)| {
            let selected = *mode == current_form.stream_mode;
            html! {
                <option value={stream_mode_value(*mode)} selected={selected}>{ *label }</option>
            }
        })
        .collect();

    let custom_tenant = if current_form.tenant.choice == TenantChoice::Custom {
        html! {
            <input
                id="tenantCustom"
                name="tenant_custom"
                class="input mono"
                type="text"
                placeholder="contoso.onmicrosoft.com"
                value={current_form.tenant.custom.clone()}
                oninput={on_tenant_custom}
                autocomplete="off"
                spellcheck="false"
                aria-label="租户 ID"
            />
        }
    } else {
        Html::default()
    };

    let error_block = if error.is_empty() {
        Html::default()
    } else {
        html! { <div class="error" role="alert">{ (*error).clone() }</div> }
    };

    let form_block = html! {
        <form class="form" onsubmit={on_submit_form}>
            <div class="field">
                <label class="label" for="redirectUri">{ "回调地址" }</label>
                <input
                    id="redirectUri"
                    name="redirect_uri"
                    class="input mono"
                    type="text"
                    value={current_form.redirect_uri.clone()}
                    oninput={on_redirect_uri}
                    autocomplete="off"
                    spellcheck="false"
                />
                <p class="hint">
                    {
                        "先到 Azure 应用注册登记，把下面这个地址原样填进“重定向 URI”，否则微软会拒绝授权。"
                    }
                </p>
            </div>

            <div class="row">
                <div class="field">
                    <label class="label" for="tenant">{ "tenant" }</label>
                    <select
                        id="tenant"
                        name="tenant"
                        class="select"
                        value={tenant_choice_value(current_form.tenant.choice)}
                        onchange={on_tenant_choice}
                    >
                        { tenant_options }
                    </select>
                    { custom_tenant }
                </div>

                <div class="field">
                    <label class="label" for="streamMode">{ "播放模式" }</label>
                    <select
                        id="streamMode"
                        name="stream_mode"
                        class="select"
                        value={stream_mode_value(current_form.stream_mode)}
                        onchange={on_stream_mode}
                    >
                        { stream_options }
                    </select>
                </div>
            </div>

            <div class="field">
                <label class="label" for="clientId">{ "client_id" }</label>
                <input
                    id="clientId"
                    name="client_id"
                    class="input mono"
                    type="text"
                    value={current_form.client_id.clone()}
                    oninput={on_client_id}
                    autocomplete="off"
                    spellcheck="false"
                />
            </div>

            <div class="field">
                <label class="label" for="clientSecret">{ "client_secret" }</label>
                <input
                    id="clientSecret"
                    name="client_secret"
                    class="input mono"
                    type="password"
                    value={current_form.client_secret.clone()}
                    oninput={on_client_secret}
                    autocomplete="new-password"
                    spellcheck="false"
                    placeholder="Azure 应用注册里的密钥值…"
                />
                <p class="hint">
                    { "密钥不会回显，保存后只会显示“已保存”。留空表示保持已保存的那个。" }
                </p>
            </div>

            <div class="row">
                <div class="field">
                    <label class="label" for="siteTitle">{ "站点标题" }</label>
                    <input
                        id="siteTitle"
                        name="site_title"
                        class="input"
                        type="text"
                        value={current_form.site_title.clone()}
                        oninput={on_site_title}
                        autocomplete="off"
                    />
                </div>

                <div class="field">
                    <label class="label" for="siteLogo">
                        { "站点 Logo" }<span class="optional">{ "（可选）" }</span>
                    </label>
                    <input
                        id="siteLogo"
                        name="site_logo"
                        class="input"
                        type="text"
                        value={current_form.site_logo.clone()}
                        oninput={on_site_logo}
                        autocomplete="off"
                        spellcheck="false"
                        placeholder="一个 emoji，或图片地址…"
                    />
                </div>
            </div>

            <div class="field">
                <label class="label" for="rootPath">{ "根文件夹" }</label>
                <input
                    id="rootPath"
                    name="root_path"
                    class="input mono"
                    type="text"
                    value={current_form.root_path.clone()}
                    oninput={on_root_path}
                    placeholder="/（整个 OneDrive 根目录）"
                    autocomplete="off"
                    spellcheck="false"
                />
                <p class="hint">{ "OneDrive 中要作为根目录的文件夹路径，如 /Photos。留空或填 / 表示整个网盘；必须是已存在的文件夹，填错将无法浏览，之后可在管理页修改。" }</p>
            </div>

            // Setup stages publicAccess = true unconditionally, so the
            // owner learns that here rather than from a stranger browsing.
            <p class="notice">
                { "初始化后站点默认公开可读。绑定完成后到" }
                <Link<Route> to={Route::Admin} classes="link-inline">{ "管理页" }</Link<Route>>
                { "可以关闭公开访问，只允许管理员登录后浏览。" }
            </p>

            { error_block }

            <div class="actions">
                <button class="submit" type="submit" disabled={*busy}>
                    { if *busy { "保存中…" } else { "保存并绑定认证器" } }
                </button>
            </div>
        </form>
    };

    let (subtitle, body) = match &*stage {
        SetupStage::Form => (
            "填写 Azure 应用注册的凭据，保存后绑定管理员认证器。",
            form_block,
        ),
        SetupStage::Enrollment(enrollment) => (
            "最后一步：绑定管理员认证器。",
            html! {
                <EnrollmentForm
                    enrollment={enrollment.clone()}
                    busy={*busy}
                    error={(*error).clone()}
                    on_confirm={on_confirm.clone()}
                    on_cancel={Some(on_cancel.clone())}
                />
            },
        ),
        // Reached only when the guard has not moved the owner on: the
        // enrollment committed, so the wizard is closed — but there is
        // still no refresh token, and only a browser round trip to
        // Microsoft can produce one.
        SetupStage::Confirmed => (
            "填写 Azure 应用注册的凭据，保存后绑定管理员认证器。",
            if props.config.authorized {
                Html::default()
            } else {
                html! {
                    <div class="saved">
                        <p class="saved-title">{ "设置已保存，管理员认证器已绑定" }</p>
                        <p class="saved-text">{ "下一步：用微软账号授权，读取你的 OneDrive 文件。" }</p>
                        <div>
                            <a class="authorize" href={AUTH_START_PATH}>{ "登录 Microsoft" }</a>
                        </div>
                    </div>
                }
            },
        ),
    };

    html! {
        <main id="main-content" class={style.get_class_name().to_string()}>
            <div class="card">
                <h1 class="title">{ "初始化 —— 连接到你的 OneDrive" }</h1>
                <p class="subtitle">{ subtitle }</p>
                { body }
            </div>
        </main>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::setup::default_setup_form;

    fn enrollment(qr: &str) -> Enrollment {
        Enrollment {
            qr_data_url: qr.to_string(),
            expires_at: 1_893_456_000,
        }
    }

    fn api_error(code: &str, message: &str, status: u16) -> ApiError {
        ApiError {
            code: code.to_string(),
            message: message.to_string(),
            status,
        }
    }

    fn form_with_client_id(client_id: &str) -> SetupForm {
        let mut form = default_setup_form("https://drive.example.com");
        form.client_id = client_id.to_string();
        form
    }

    #[test]
    fn setup_rows_split_by_the_card_container() {
        let css = setup_view_style().get_style_str().to_string();
        assert!(
            css.contains("container-name: setup-card") && css.contains("@container setup-card"),
            "setup-card container query missing:\n{css}"
        );
        assert!(
            !css.contains("@media (min-width:"),
            "viewport breakpoint must be gone:\n{css}"
        );
    }

    #[test]
    fn default_form_uses_origin_redirect_and_documented_defaults() {
        let form = default_setup_form("https://drive.example.com/");
        assert_eq!(
            form.redirect_uri,
            "https://drive.example.com/api/auth/callback"
        );
        assert_eq!(form.tenant.choice, TenantChoice::Organizations);
        assert_eq!(form.tenant.custom, "");
        assert_eq!(form.client_id, "");
        assert_eq!(form.client_secret, "");
        assert_eq!(form.site_title, "我的网盘");
        assert_eq!(form.site_logo, "");
        assert_eq!(form.root_path, "/");
        assert_eq!(form.stream_mode, StreamMode::Redirect);
        assert_eq!(default_setup_form("").redirect_uri, "/api/auth/callback");
    }

    #[test]
    fn empty_client_id_is_rejected_before_submit() {
        for blank in ["", "   ", "\t"] {
            assert_eq!(
                validate_client_id(&form_with_client_id(blank)),
                Err("Client ID 不能为空".to_string()),
                "blank={blank:?}"
            );
        }
        assert_eq!(validate_client_id(&form_with_client_id(" cid ")), Ok(()));
    }

    #[test]
    fn mount_recovery_returns_pending_qr_without_error() {
        let outcome = recover_outcome(&Ok(enrollment("data:pending")));
        assert_eq!(outcome.enrollment, Some(enrollment("data:pending")));
        assert_eq!(outcome.error, "");
    }

    #[test]
    fn mount_recovery_expired_shows_retell_hint() {
        let expired = api_error("enrollment_expired", "绑定已过期，请重新开始", 401);
        let outcome = recover_outcome(&Err(expired));
        assert_eq!(outcome.enrollment, None);
        assert_eq!(outcome.error, "上一次绑定已过期，请重新填写设置。");
    }

    #[test]
    fn mount_recovery_unauthorized_is_the_ordinary_first_visit() {
        let outcome = recover_outcome(&Err(api_error("unauthorized", "未登录", 401)));
        assert_eq!(outcome.enrollment, None);
        assert_eq!(outcome.error, "");
    }

    #[test]
    fn submit_success_stages_enrollment_then_requests_refresh() {
        let outcome = submit_outcome(&Ok(enrollment("data:new")), None);
        assert_eq!(
            outcome.stage,
            SetupStage::Enrollment(enrollment("data:new"))
        );
        assert_eq!(outcome.error, "");
        assert!(outcome.refresh, "submit must refresh after staging");
    }

    #[test]
    fn submit_409_recovers_the_existing_qr() {
        let conflict = api_error("enrollment_in_progress", "已有绑定进行中", 409);
        let recovered = Ok(enrollment("data:existing"));
        let outcome = submit_outcome(&Err(conflict), Some(&recovered));
        assert_eq!(
            outcome.stage,
            SetupStage::Enrollment(enrollment("data:existing"))
        );
        assert_eq!(outcome.error, "已有绑定进行中");
        assert!(!outcome.refresh);
    }

    #[test]
    fn submit_409_whose_recovery_expired_shows_the_expired_hint() {
        let conflict = api_error("enrollment_in_progress", "已有绑定进行中", 409);
        let recovered = Err(api_error(
            "enrollment_expired",
            "绑定已过期，请重新开始",
            401,
        ));
        let outcome = submit_outcome(&Err(conflict), Some(&recovered));
        assert_eq!(outcome.stage, SetupStage::Form);
        assert_eq!(outcome.error, "上一次绑定已过期，请重新填写设置。");
        assert!(!outcome.refresh);
    }

    #[test]
    fn submit_other_error_stays_on_the_form() {
        let failure = api_error("bad_request", "tenant 不合法", 400);
        let outcome = submit_outcome(&Err(failure), None);
        assert_eq!(outcome.stage, SetupStage::Form);
        assert_eq!(outcome.error, "tenant 不合法");
        assert!(!outcome.refresh);
    }

    #[test]
    fn confirm_success_clears_enrollment_and_requests_refresh() {
        let current = SetupStage::Enrollment(enrollment("data:x"));
        let outcome = confirm_outcome(&Ok(()), &current);
        assert_eq!(outcome.stage, SetupStage::Confirmed);
        assert_eq!(outcome.error, "");
        assert!(outcome.refresh, "confirm success must refresh the guard");
    }

    #[test]
    fn confirm_replayed_keeps_qr_with_the_replayed_message() {
        let current = SetupStage::Enrollment(enrollment("data:x"));
        let replayed = api_error("otp_replayed", "动态码错误", 401);
        let outcome = confirm_outcome(&Err(replayed), &current);
        assert_eq!(outcome.stage, current);
        assert_eq!(
            outcome.error,
            "这个动态码刚刚已经用过，等认证器显示下一个再试。"
        );
        assert!(!outcome.refresh);
    }

    #[test]
    fn confirm_expired_or_unauthorized_returns_to_the_form() {
        let current = SetupStage::Enrollment(enrollment("data:x"));
        for code in ["enrollment_expired", "unauthorized"] {
            let outcome = confirm_outcome(&Err(api_error(code, "失效", 401)), &current);
            assert_eq!(outcome.stage, SetupStage::Form, "code={code}");
            assert_eq!(outcome.error, "失效");
            assert!(!outcome.refresh);
        }
    }

    #[test]
    fn cancel_success_returns_to_the_form() {
        let current = SetupStage::Enrollment(enrollment("data:x"));
        let outcome = cancel_outcome(&Ok(()), &current);
        assert_eq!(outcome.stage, SetupStage::Form);
        assert_eq!(outcome.error, "");
    }

    #[test]
    fn cancel_failure_keeps_the_qr_on_screen() {
        let current = SetupStage::Enrollment(enrollment("data:x"));
        let failure = api_error("upstream", "网络断了", 502);
        let outcome = cancel_outcome(&Err(failure), &current);
        assert_eq!(outcome.stage, current);
        assert_eq!(outcome.error, "网络断了");
    }

    #[test]
    fn describe_error_special_cases_replayed_and_falls_back_when_empty() {
        let replayed = api_error("otp_replayed", "动态码错误", 401);
        assert_eq!(
            describe_error(&replayed, "确认失败，请重试"),
            "这个动态码刚刚已经用过，等认证器显示下一个再试。"
        );
        let silent = api_error("internal", "", 500);
        assert_eq!(
            describe_error(&silent, "保存失败，请重试"),
            "保存失败，请重试"
        );
        let spoken = api_error("bad_request", "后端原话", 400);
        assert_eq!(describe_error(&spoken, "保存失败，请重试"), "后端原话");
    }
}
