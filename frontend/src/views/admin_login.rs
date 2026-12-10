//! 管理员登录 — the three ways a person becomes the admin, as one page.
//!
//! A port of the old Solid `AdminLogin.tsx`. There is one credential the
//! product checks on its own: a six-digit TOTP code. The other two doors
//! exist because that credential can be *unavailable*:
//!
//! - **迁移** — a legacy install whose only credential is the old site
//!   password. `POST /api/admin/migrate` proves ownership with it and
//!   stages a TOTP enrollment.
//! - **恢复** — an instance configured with no legacy password whose
//!   authenticator is lost. The only route in is a one-time token from
//!   `nubeshelf admin recovery` on the host, redeemed with
//!   `POST /api/admin/recover`.
//! - **登录** — the ordinary case: six digits, a seven-day session.
//!
//! The two proofs end in the same place — an `Enrollment` — so they share
//! the `EnrollmentForm` and the confirm call. On mount the page recovers
//! a pending enrollment this browser already staged (the `nubeshelf_enroll`
//! cookie), so a reload does not strand the owner in front of a start
//! form whose next submit would only 409.
//!
//! The stage transitions are pure functions ([`login_outcome`],
//! [`start_outcome`], [`confirm_outcome`], [`recover_pending_outcome`])
//! so the state machine is host-testable; the component only runs the
//! calls and applies their outcomes. All four actions — login, migrate,
//! recover, confirm — share one `busy` flag and one `error` slot.

use stylist::Style;
use stylist::css;
use wasm_bindgen::JsCast;
use yew::prelude::*;
use yew_router::prelude::*;

use crate::api::admin::{
    confirm_admin_enrollment, get_admin_enrollment, keeps_qr_on_failure, migrate_legacy,
    post_admin_login, recover_admin,
};
use crate::api::client::{ApiError, OkResponse};
use crate::components::enrollment_form::EnrollmentForm;
use crate::lib::totp_code::{is_six_digits, normalize_code};
use crate::route::Route;
use crate::state::site::SiteStore;
use crate::types::{Config, Enrollment};

use super::admin_view::LoginMode;

#[derive(Properties, PartialEq)]
pub struct AdminLoginProps {
    /// Which door this caller needs. See `AdminView`; `/admin/recover`
    /// forces `LoginMode::Recover`.
    pub mode: LoginMode,
    /// `/api/config.migrationRequired` — whether the old site password is
    /// still the only credential.
    pub migration_required: bool,
    /// The `/api/config` payload, so the page can name the site it guards.
    pub config: Config,
    /// Re-reads `/api/config` + `/api/me` after a successful login or
    /// enrollment, so the shell's guard sees the fresh session state.
    pub site: SiteStore,
}

/// The message a failed admin call should show.
///
/// Branching on `code`, never on the message: the codes are the backend's
/// contract and its prose may be reworded. The one distinction that earns
/// its own arm is `otp_replayed` — the code was *correct* and its
/// 30-second step was already spent, so telling the user it is wrong
/// sends a confident person back to retype a number that is right.
/// `rate_limited` likewise is not a credential problem at all. Everything
/// else carries a Chinese message from the backend that is already more
/// specific than anything this page could add, so it is shown as-is.
pub fn describe_error(error: &ApiError, fallback: &str) -> String {
    if error.code == "otp_replayed" {
        return "这个动态码刚刚已经用过，等认证器显示下一个再试。".to_string();
    }
    if error.code == "rate_limited" {
        return if error.message.is_empty() {
            "尝试次数过多，请稍后再试。".to_string()
        } else {
            error.message.clone()
        };
    }
    if error.message.is_empty() {
        fallback.to_string()
    } else {
        error.message.clone()
    }
}

/// Six digits, checked here so a five-digit typo does not spend one of
/// the allowed attempts. The rule is `lib::totp_code`'s, not a copy of
/// it — the input handler already normalized full-width digits.
pub fn validate_login_code(code: &str) -> Result<(), String> {
    if is_six_digits(code) {
        Ok(())
    } else {
        Err("请输入 6 位动态码。".to_string())
    }
}

/// The migration door's one local check: an empty password cannot be the
/// proof, and saying so costs no round trip.
pub fn validate_migrate_password(password: &str) -> Result<(), String> {
    if password.is_empty() {
        Err("请输入原来的旧口令。".to_string())
    } else {
        Ok(())
    }
}

/// The recovery door's local check, for the same reason.
pub fn validate_recover_token(token: &str) -> Result<(), String> {
    if token.is_empty() {
        Err("请粘贴本机命令输出的一次性恢复令牌。".to_string())
    } else {
        Ok(())
    }
}

/// What the mount-time recovery decided: an enrollment to resume, or
/// nothing. Every failure is silent — `401 unauthorized` means no cookie
/// or no record, `401 enrollment_expired` means there was one and it timed
/// out; neither is worth a message here, because the owner has not told
/// us what they were doing yet and the start screens below are correct.
pub fn recover_pending_outcome(result: &Result<Enrollment, ApiError>) -> Option<Enrollment> {
    match result {
        Ok(enrollment) => Some(enrollment.clone()),
        Err(_) => None,
    }
}

/// What a migrate/recover start decided.
#[derive(Debug, Clone, PartialEq)]
pub struct StartOutcome {
    pub enrollment: Option<Enrollment>,
    pub error: String,
    /// The proof is spent exactly when the stage succeeded; keeping it in
    /// a signal would leave it in memory for no reason.
    pub clear_secret: bool,
}

/// Applies a `migrate_legacy` / `recover_admin` answer. Both doors end in
/// the same place — a staged enrollment — so they share this shape and
/// differ only in the fallback line.
pub fn start_outcome(result: &Result<Enrollment, ApiError>, fallback: &str) -> StartOutcome {
    match result {
        Ok(enrollment) => StartOutcome {
            enrollment: Some(enrollment.clone()),
            error: String::new(),
            clear_secret: true,
        },
        Err(error) => StartOutcome {
            enrollment: None,
            error: describe_error(error, fallback),
            clear_secret: false,
        },
    }
}

/// What a TOTP login decided.
#[derive(Debug, Clone, PartialEq)]
pub struct LoginOutcome {
    pub error: String,
    /// A successful login re-reads the config so the guard re-runs on the
    /// fresh session before it decides the next screen.
    pub refresh: bool,
}

/// Applies a `post_admin_login` answer.
pub fn login_outcome(result: &Result<OkResponse, ApiError>) -> LoginOutcome {
    match result {
        Ok(_) => LoginOutcome {
            error: String::new(),
            refresh: true,
        },
        Err(error) => LoginOutcome {
            error: describe_error(error, "登录失败，请重试"),
            refresh: false,
        },
    }
}

/// What an enrollment confirm decided.
#[derive(Debug, Clone, PartialEq)]
pub struct ConfirmOutcome {
    /// The enrollment still on screen: `Some(current)` after an ordinary
    /// failure, `None` after success or expiry.
    pub enrollment: Option<Enrollment>,
    pub error: String,
    /// A successful confirm re-reads the config (the new session version
    /// is what the guard must see).
    pub refresh: bool,
}

/// Applies a `confirm_admin_enrollment` answer to the staged enrollment.
///
/// A failed confirm keeps the QR on screen: the code was wrong, not the
/// enrollment — except for an expired one, which no confirm can rescue
/// and whose page therefore returns to a start screen. `keeps_qr_on_failure`
/// owns that rule, shared with the settings page's reset so the two
/// cannot drift.
pub fn confirm_outcome(
    result: &Result<OkResponse, ApiError>,
    current: &Enrollment,
) -> ConfirmOutcome {
    match result {
        Ok(_) => ConfirmOutcome {
            enrollment: None,
            error: String::new(),
            refresh: true,
        },
        Err(error) => ConfirmOutcome {
            enrollment: if keeps_qr_on_failure(&error.code) {
                Some(current.clone())
            } else {
                None
            },
            error: describe_error(error, "确认失败，请重试"),
            refresh: false,
        },
    }
}

fn admin_login_style() -> Style {
    Style::new(css!(
        r##"
        display: flex;
        width: 100%;
        max-width: 640px;
        flex-direction: column;
        gap: var(--space-4);
        padding: var(--space-5);
        border-radius: var(--radius-lg);
        background: var(--bg);
        box-shadow: var(--shadow);
        align-self: center;

        & .title {
            margin: 0;
            font-size: 1.15rem;
            font-weight: 500;
            text-wrap: balance;
        }

        & .hint {
            margin: 0;
            color: var(--muted);
            font-size: 0.9rem;
            line-height: 1.6;
        }

        & .form {
            display: flex;
            flex-direction: column;
            gap: var(--space-3);
        }

        & .label {
            font-size: 0.9rem;
            font-weight: 500;
        }

        & .input {
            box-sizing: border-box;
            width: 100%;
            padding: var(--space-2) var(--space-3);
            border: 0;
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-recessed);
            color: var(--text);
            font-family: var(--font-mono);
            font-size: 1rem;
            transition: box-shadow 200ms ease-out;
        }

        & .input:focus {
            box-shadow: var(--neu-recessed-focus);
            outline: none;
        }

        & .submit {
            align-self: flex-start;
            padding: var(--space-2) var(--space-5);
            border: 0;
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-raised-sm);
            color: var(--accent);
            font-family: inherit;
            font-size: 0.95rem;
            font-weight: 500;
            cursor: pointer;
            transition: box-shadow 200ms ease-out, color 200ms ease-out;
        }

        & .submit:hover:not(:disabled) {
            box-shadow: var(--neu-raised-xs);
            color: var(--accent-hover);
        }

        & .submit:active:not(:disabled) {
            box-shadow: var(--neu-recessed-sm);
        }

        & .submit:focus-visible {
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

        & .notice {
            margin: 0;
            color: var(--muted);
            font-size: 0.85rem;
            line-height: 1.6;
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

        & .link:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 2px;
        }

        & .code {
            padding: 0 var(--space-1);
            border-radius: var(--radius-sm);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            font-family: var(--font-mono);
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

#[function_component(AdminLogin)]
pub fn admin_login(props: &AdminLoginProps) -> Html {
    let style = admin_login_style();
    let code = use_state_eq(String::new);
    let password = use_state_eq(String::new);
    let token = use_state_eq(String::new);
    let busy = use_state_eq(|| false);
    let error = use_state_eq(String::new);
    let enrollment = use_state_eq(|| None::<Enrollment>);
    let first_input_ref = use_node_ref();

    // Mount: pick up an enrollment this browser already staged, so a
    // reload resumes at the QR instead of a start form. A late answer
    // clears the error slot together with landing the enrollment, and
    // never overwrites a state the owner has since left.
    {
        let enrollment = enrollment.clone();
        let error = error.clone();
        use_effect_with((), move |_| {
            yew::platform::spawn_local(async move {
                if let Some(pending) = recover_pending_outcome(&get_admin_enrollment().await) {
                    enrollment.set(Some(pending));
                    error.set(String::new());
                }
            });
            || {}
        });
    }

    // The old component's `autofocus`, done with a ref: the browser
    // honours the attribute only during the initial parse, and whichever
    // door renders may mount after the page itself. Fine pointers only:
    // on a touch device the mount-time focus raises the soft keyboard
    // over the very instructions the visitor has yet to read, so the
    // primary field waits for a deliberate tap there (the Web Interface
    // Guidelines' autofocus rule). The lock modal keeps its focus — a
    // password box with nothing behind it is the exception that proves
    // the carve-out.
    {
        let first_input_ref = first_input_ref.clone();
        use_effect_with((), move |_| {
            let fine_pointer = web_sys::window()
                .and_then(|window| window.match_media("(pointer: fine)").ok().flatten())
                .map(|query| query.matches())
                .unwrap_or(false);
            if fine_pointer {
                if let Some(el) = first_input_ref.cast::<web_sys::HtmlInputElement>() {
                    let _ = el.focus();
                }
            }
            || {}
        });
    }

    let on_code_input = {
        let code = code.clone();
        Callback::from(move |event: InputEvent| {
            if let Some(value) = input_value(&event) {
                code.set(normalize_code(&value));
            }
        })
    };
    let on_password_input = {
        let password = password.clone();
        Callback::from(move |event: InputEvent| {
            if let Some(value) = input_value(&event) {
                password.set(value);
            }
        })
    };
    let on_token_input = {
        let token = token.clone();
        Callback::from(move |event: InputEvent| {
            if let Some(value) = input_value(&event) {
                token.set(value);
            }
        })
    };

    // --- the three doors + confirm: one busy flag, one error slot -------

    let on_login = {
        let code = code.clone();
        let busy = busy.clone();
        let error = error.clone();
        let site = props.site.clone();
        let in_flight = *busy;
        Callback::from(move |event: SubmitEvent| {
            event.prevent_default();
            if in_flight {
                return;
            }
            if let Err(message) = validate_login_code(&code) {
                error.set(message);
                return;
            }
            let typed = (*code).clone();
            let busy = busy.clone();
            let error = error.clone();
            let site = site.clone();
            busy.set(true);
            error.set(String::new());
            yew::platform::spawn_local(async move {
                let outcome = login_outcome(&post_admin_login(&typed).await);
                error.set(outcome.error.clone());
                if outcome.refresh {
                    // The cookie is set; the guard needs the fresh
                    // session state before it decides the next screen.
                    site.refresh_config().await;
                }
                busy.set(false);
            });
        })
    };

    let on_migrate = {
        let password = password.clone();
        let busy = busy.clone();
        let error = error.clone();
        let enrollment = enrollment.clone();
        let in_flight = *busy;
        Callback::from(move |event: SubmitEvent| {
            event.prevent_default();
            if in_flight {
                return;
            }
            if let Err(message) = validate_migrate_password(&password) {
                error.set(message);
                return;
            }
            let typed = (*password).clone();
            let busy = busy.clone();
            let error = error.clone();
            let enrollment = enrollment.clone();
            let password = password.clone();
            busy.set(true);
            error.set(String::new());
            yew::platform::spawn_local(async move {
                let outcome = start_outcome(&migrate_legacy(&typed).await, "迁移失败，请重试");
                if let Some(staged) = outcome.enrollment.clone() {
                    enrollment.set(Some(staged));
                }
                if outcome.clear_secret {
                    password.set(String::new());
                }
                error.set(outcome.error);
                busy.set(false);
            });
        })
    };

    let on_recover = {
        let token = token.clone();
        let busy = busy.clone();
        let error = error.clone();
        let enrollment = enrollment.clone();
        let in_flight = *busy;
        Callback::from(move |event: SubmitEvent| {
            event.prevent_default();
            if in_flight {
                return;
            }
            if let Err(message) = validate_recover_token(&token) {
                error.set(message);
                return;
            }
            let typed = (*token).clone();
            let busy = busy.clone();
            let error = error.clone();
            let enrollment = enrollment.clone();
            let token = token.clone();
            busy.set(true);
            error.set(String::new());
            yew::platform::spawn_local(async move {
                let outcome = start_outcome(&recover_admin(&typed).await, "恢复失败，请重试");
                if let Some(staged) = outcome.enrollment.clone() {
                    enrollment.set(Some(staged));
                }
                if outcome.clear_secret {
                    token.set(String::new());
                }
                error.set(outcome.error);
                busy.set(false);
            });
        })
    };

    let on_confirm = {
        let enrollment = enrollment.clone();
        let busy = busy.clone();
        let error = error.clone();
        let site = props.site.clone();
        let in_flight = *busy;
        let current = (*enrollment).clone();
        Callback::from(move |typed: String| {
            if in_flight {
                return;
            }
            let Some(current) = current.clone() else {
                return;
            };
            let enrollment = enrollment.clone();
            let busy = busy.clone();
            let error = error.clone();
            let site = site.clone();
            busy.set(true);
            error.set(String::new());
            yew::platform::spawn_local(async move {
                let outcome = confirm_outcome(&confirm_admin_enrollment(&typed).await, &current);
                enrollment.set(outcome.enrollment.clone());
                error.set(outcome.error.clone());
                if outcome.refresh {
                    site.refresh_config().await;
                }
                busy.set(false);
            });
        })
    };

    // Abandons the staged enrollment and goes back to the matching start
    // screen. A migration or recovery record has no cancel endpoint, so
    // the local record simply stops being shown and expires on its own.
    let on_cancel = {
        let enrollment = enrollment.clone();
        let error = error.clone();
        Callback::from(move |_| {
            enrollment.set(None);
            error.set(String::new());
        })
    };

    let error_block = if error.is_empty() {
        Html::default()
    } else {
        html! { <div class="error" role="alert">{ (*error).clone() }</div> }
    };

    let body = if let Some(pending) = (*enrollment).clone() {
        html! {
            <EnrollmentForm
                enrollment={pending}
                busy={*busy}
                error={(*error).clone()}
                on_confirm={on_confirm}
                on_cancel={Some(on_cancel)}
            />
        }
    } else {
        // The migration door comes first when it is the only one: an
        // instance that still has a legacy password has no authenticator
        // to type a code from.
        let migrate_block = if props.mode == LoginMode::Migrate && props.migration_required {
            html! {
                <form class="form" onsubmit={on_migrate}>
                    <p class="hint">
                        {
                            "这个实例还在用旧版的访问口令。输入原口令即可完成迁移：系统会引导你绑定管理员认证器，之后口令不再使用。"
                        }
                    </p>
                    <label class="label" for="legacy-password">{ "原口令" }</label>
                    <input
                        ref={first_input_ref.clone()}
                        id="legacy-password"
                        name="legacy_password"
                        class="input"
                        type="password"
                        value={(*password).clone()}
                        oninput={on_password_input.clone()}
                        autocomplete="current-password"
                    />
                    { error_block.clone() }
                    <button class="submit" type="submit" disabled={*busy}>
                        { if *busy { "验证中…" } else { "验证并开始绑定" } }
                    </button>
                    <p class="notice">
                        { "口令忘记或未设置？只能在本机运行 " }
                        <code class="code">{ "nubeshelf admin recovery" }</code>
                        { "，用打印出来的令牌重置认证器。" }
                        <Link<Route> to={Route::AdminRecover} classes="link">{ "使用恢复令牌" }</Link<Route>>
                    </p>
                </form>
            }
        } else {
            Html::default()
        };

        let recover_block = if props.mode == LoginMode::Recover {
            html! {
                <form class="form" onsubmit={on_recover}>
                    <p class="hint">
                        { "在本机停止服务后运行 " }
                        <code class="code">{ "nubeshelf admin recovery" }</code>
                        { "，把输出的一次性令牌粘贴到下面。令牌 15 分钟内有效，且只能使用一次。" }
                    </p>
                    <label class="label" for="recovery-token">{ "一次性恢复令牌" }</label>
                    <input
                        ref={first_input_ref.clone()}
                        id="recovery-token"
                        name="recovery_token"
                        class="input"
                        type="text"
                        value={(*token).clone()}
                        oninput={on_token_input.clone()}
                        autocomplete="off"
                        spellcheck="false"
                    />
                    { error_block.clone() }
                    <button class="submit" type="submit" disabled={*busy}>
                        { if *busy { "验证中…" } else { "兑换令牌并开始绑定" } }
                    </button>
                    <p class="notice">
                        { "恢复完成后当前认证器被替换，其它设备上的管理员会话立即失效。" }
                        <Link<Route> to={Route::Admin} classes="link">{ "返回管理员登录" }</Link<Route>>
                    </p>
                </form>
            }
        } else {
            Html::default()
        };

        let login_block = if props.mode == LoginMode::Login {
            html! {
                <>
                    // A virgin instance reaches this page — the guard
                    // never bounces `/admin` — and there is no
                    // authenticator to check a code against yet. `/setup`
                    // is the only screen that can fix that, so the way
                    // out is stated before a code that cannot work.
                    if props.config.setup_required {
                        <p class="notice">
                            { "这个实例还没有初始化，没有可以验证的动态码。" }
                            <Link<Route> to={Route::Setup} classes="link">{ "前往初始化" }</Link<Route>>
                        </p>
                    }
                    <form class="form" onsubmit={on_login}>
                        <p class="hint">{ "输入认证器 App 上显示的 6 位动态码。" }</p>
                        <label class="label" for="admin-code">{ "动态码" }</label>
                        <input
                            ref={first_input_ref.clone()}
                            id="admin-code"
                            name="totp_code"
                            class="input"
                            type="text"
                            value={(*code).clone()}
                            oninput={on_code_input.clone()}
                            inputmode="numeric"
                            pattern="[0-9]{6}"
                            maxlength="6"
                            autocomplete="one-time-code"
                            spellcheck="false"
                        />
                        { error_block.clone() }
                        <button class="submit" type="submit" disabled={*busy}>
                            { if *busy { "登录中…" } else { "登录" } }
                        </button>
                        <p class="notice">
                            { "认证器丢失？" }
                            <Link<Route> to={Route::AdminRecover} classes="link">{ "用本机恢复令牌" }</Link<Route>>
                        </p>
                    </form>
                </>
            }
        } else {
            Html::default()
        };

        html! { <>{ migrate_block }{ recover_block }{ login_block }</> }
    };

    let title = if props.config.site_title.is_empty() {
        "我的网盘"
    } else {
        props.config.site_title.as_str()
    };

    html! {
        <div class={style.get_class_name().to_string()}>
            <h1 class="title">{ title }</h1>
            { body }
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::client::ApiError;
    use crate::types::Enrollment;

    fn api_error(code: &str, message: &str, status: u16) -> ApiError {
        ApiError {
            code: code.to_string(),
            message: message.to_string(),
            status,
        }
    }

    fn enrollment(qr: &str) -> Enrollment {
        Enrollment {
            qr_data_url: qr.to_string(),
            expires_at: 1_893_456_000,
        }
    }

    fn ok() -> Result<crate::api::client::OkResponse, ApiError> {
        Ok(crate::api::client::OkResponse { ok: true })
    }

    #[test]
    fn describe_error_gives_replayed_and_rate_limited_their_own_copy() {
        // `otp_replayed`: the code was correct and already spent — never
        // reported as a wrong code, whatever the backend message says.
        let replayed = api_error("otp_replayed", "动态码错误", 401);
        assert_eq!(
            describe_error(&replayed, "登录失败，请重试"),
            "这个动态码刚刚已经用过，等认证器显示下一个再试。"
        );
        // `rate_limited` with no backend prose gets the wait advice; with
        // prose, the prose wins.
        let throttled = api_error("rate_limited", "", 429);
        assert_eq!(
            describe_error(&throttled, "登录失败，请重试"),
            "尝试次数过多，请稍后再试。"
        );
        let throttled_spoken = api_error("rate_limited", "再等一会儿", 429);
        assert_eq!(
            describe_error(&throttled_spoken, "登录失败，请重试"),
            "再等一会儿"
        );
        // Everything else carries the backend's own Chinese message; only an
        // empty one falls back to the caller's line.
        let spoken = api_error("unauthorized", "动态码不正确", 401);
        assert_eq!(describe_error(&spoken, "登录失败，请重试"), "动态码不正确");
        let silent = api_error("internal", "", 500);
        assert_eq!(
            describe_error(&silent, "登录失败，请重试"),
            "登录失败，请重试"
        );
    }

    #[test]
    fn local_validation_matches_each_doors_empty_message() {
        assert_eq!(validate_login_code("123456"), Ok(()));
        assert_eq!(
            validate_login_code("12345"),
            Err("请输入 6 位动态码。".to_string())
        );
        assert_eq!(
            validate_login_code(""),
            Err("请输入 6 位动态码。".to_string())
        );
        assert_eq!(validate_migrate_password("old-pw"), Ok(()));
        assert_eq!(
            validate_migrate_password(""),
            Err("请输入原来的旧口令。".to_string())
        );
        // A padded password is still a password (opaque bytes, never trimmed).
        assert_eq!(validate_migrate_password(" pw "), Ok(()));
        assert_eq!(validate_recover_token("token"), Ok(()));
        assert_eq!(
            validate_recover_token(""),
            Err("请粘贴本机命令输出的一次性恢复令牌。".to_string())
        );
    }

    #[test]
    fn mount_recovery_resumes_a_pending_enrollment_and_ignores_the_rest() {
        let resumed = recover_pending_outcome(&Ok(enrollment("data:pending")));
        assert_eq!(resumed, Some(enrollment("data:pending")));
        // `401 unauthorized` (nothing staged) and `401 enrollment_expired`
        // (it timed out) are both the ordinary first visit on this page:
        // silent either way, the three start screens are the state.
        for code in ["unauthorized", "enrollment_expired"] {
            let outcome = recover_pending_outcome(&Err(api_error(code, "没有待完成的绑定", 401)));
            assert_eq!(outcome, None, "code={code}");
        }
    }

    #[test]
    fn start_outcome_stages_the_qr_and_spends_the_secret_only_on_success() {
        let migrated = start_outcome(&Ok(enrollment("data:m")), "迁移失败，请重试");
        assert_eq!(migrated.enrollment, Some(enrollment("data:m")));
        assert_eq!(migrated.error, "");
        assert!(migrated.clear_secret, "the spent password must be cleared");

        let recovered = start_outcome(&Ok(enrollment("data:r")), "恢复失败，请重试");
        assert_eq!(recovered.enrollment, Some(enrollment("data:r")));
        assert!(recovered.clear_secret, "the spent token must be cleared");

        // A failed proof keeps what was typed so it can be fixed and retried.
        let failed = start_outcome(
            &Err(api_error("unauthorized", "口令不正确", 401)),
            "迁移失败，请重试",
        );
        assert_eq!(failed.enrollment, None);
        assert_eq!(failed.error, "口令不正确");
        assert!(!failed.clear_secret);

        let silent = start_outcome(&Err(api_error("internal", "", 500)), "恢复失败，请重试");
        assert_eq!(silent.error, "恢复失败，请重试");
        assert!(!silent.clear_secret);
    }

    #[test]
    fn login_outcome_refreshes_only_after_a_successful_login() {
        let good = login_outcome(&ok());
        assert_eq!(good.error, "");
        assert!(good.refresh, "a good login must re-read the guard state");

        let replayed = login_outcome(&Err(api_error("otp_replayed", "动态码错误", 401)));
        assert_eq!(
            replayed.error,
            "这个动态码刚刚已经用过，等认证器显示下一个再试。"
        );
        assert!(!replayed.refresh);

        let throttled = login_outcome(&Err(api_error("rate_limited", "", 429)));
        assert_eq!(throttled.error, "尝试次数过多，请稍后再试。");
        assert!(!throttled.refresh);
    }

    #[test]
    fn confirm_keeps_the_qr_except_when_the_record_is_gone() {
        let current = enrollment("data:qr");
        // Success clears the QR and refreshes the guard.
        let done = confirm_outcome(&ok(), &current);
        assert_eq!(done.enrollment, None);
        assert_eq!(done.error, "");
        assert!(done.refresh);

        // An ordinary failure (wrong code) keeps the QR on screen: the code
        // was wrong, not the enrollment.
        let wrong = confirm_outcome(
            &Err(api_error("unauthorized", "动态码不正确", 401)),
            &current,
        );
        assert_eq!(wrong.enrollment, Some(current.clone()));
        assert_eq!(wrong.error, "动态码不正确");
        assert!(!wrong.refresh);

        // A replayed code likewise keeps the QR, with its own copy.
        let replayed =
            confirm_outcome(&Err(api_error("otp_replayed", "动态码错误", 401)), &current);
        assert_eq!(replayed.enrollment, Some(current.clone()));
        assert_eq!(
            replayed.error,
            "这个动态码刚刚已经用过，等认证器显示下一个再试。"
        );

        // Expired is the one answer that may throw the QR away: no confirm
        // can rescue it, so the page returns to a start screen.
        let expired = confirm_outcome(
            &Err(api_error("enrollment_expired", "绑定已过期", 401)),
            &current,
        );
        assert_eq!(expired.enrollment, None);
        assert_eq!(expired.error, "绑定已过期");
        assert!(!expired.refresh);
    }
}
