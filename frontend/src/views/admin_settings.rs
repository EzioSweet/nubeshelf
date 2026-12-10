//! 管理员设置 — the whole settings surface, as the page at `/admin`.
//!
//! A port of the old Solid `AdminSettings.tsx` (itself the successor of
//! the deleted settings panel, with the overlay replaced by a page).
//! `GET /api/settings` is read when the page mounts; a save re-prefills
//! the form from the `PUT` answer, marks a credential change with the
//! re-authorization notice, and always awaits a shell refresh — the top
//! bar's title, the landing guard's `publicAccess` and the browser's 401
//! copy all read `/api/config`, which only the shell owns.
//!
//! Four sections, in the order an owner works through them: 站点 (the
//! connection row with 重新授权 included), 公开访问 (the switch plus both
//! of its consequences), Azure 应用凭据 (with the re-authorization
//! warning a credential change forces), and 管理员安全 (重置认证器,
//! reusing `EnrollmentForm`).
//!
//! The two things a visitor could otherwise get wrong, ported verbatim
//! from the old page:
//!
//! - **A blank text field means keep.** Both secret fields are blank on
//!   every load, and `PUT /api/settings` reads blank as "keep the stored
//!   value" — an empty `clientSecret` is never a deletion.
//! - **Four fields are credentials, and changing one logs the drive
//!   out.** `credential_changes` (computed *before* the write — after it,
//!   the new form would compare equal to the new view) decides whether
//!   the save needs the explicit confirmation tick first. Editing a
//!   credential withdraws a tick given for the previous state; the
//!   public switch is not a credential and never does.
//!
//! The stored view, the form showing it and the tenant split are ONE
//! state ([`Loaded`]): half-filled forms are unrepresentable, which is
//! what the old page's single signal bought it.
//!
//! The stage transitions are pure functions ([`save_outcome`],
//! [`reset_start_outcome`], [`reset_confirm_outcome`], [`guarded_payload`])
//! so the rules are host-testable; the component only runs the calls.

use stylist::Style;
use stylist::css;
use wasm_bindgen::JsCast;
use yew::prelude::*;
use yew_router::prelude::*;

use crate::api::admin::{confirm_admin_enrollment, keeps_qr_on_failure, start_otp_reset};
use crate::api::client::{ApiError, OkResponse};
use crate::api::settings::{
    CredentialField, SettingsForm, SettingsPayload, build_settings_payload, credential_changes,
    get_settings, is_blank, is_known_mode, put_settings, settings_form_from_view,
};
use crate::api::setup::{
    AUTH_START_PATH, TenantChoice, TenantField, default_redirect_uri, join_tenant, split_tenant,
};
use crate::components::enrollment_form::EnrollmentForm;
use crate::lib::totp_code::{is_six_digits, normalize_code};
use crate::route::Route;
use crate::state::site::SiteStore;
use crate::types::{Enrollment, SettingsView};

#[derive(Properties, PartialEq)]
pub struct AdminSettingsProps {
    /// `/api/config.authorized` — whether a refresh token exists, i.e.
    /// whether the drive is connected.
    pub authorized: bool,
    /// The site store: after a save or a committed reset, re-reads
    /// `/api/config` + `/api/me` in the shell so the top bar and the
    /// guard see the new state.
    pub site: SiteStore,
}

/// What is stored, the form showing it, and the tenant split the select
/// needs — as ONE value (see the module docs).
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    pub view: SettingsView,
    pub form: SettingsForm,
    pub tenant: TenantField,
}

impl Loaded {
    /// The loaded state for a stored view: the form prefilled from it
    /// (secret blank) and the tenant split onto the select.
    pub fn from_view(view: SettingsView) -> Self {
        Self {
            tenant: split_tenant(&view.tenant),
            form: settings_form_from_view(&view),
            view,
        }
    }
}

/// How the re-authorization warning names each credential, in the order
/// `credential_changes` returns them.
pub fn credential_label(field: CredentialField) -> &'static str {
    match field {
        CredentialField::Tenant => "tenant",
        CredentialField::ClientId => "client_id",
        CredentialField::ClientSecret => "client_secret",
        CredentialField::RedirectUri => "回调地址",
    }
}

/// The confirmation checkbox's sentence for the fields a save now changes.
pub fn confirm_text(changed: &[CredentialField]) -> String {
    let labels: Vec<&str> = changed
        .iter()
        .map(|field| credential_label(*field))
        .collect();
    format!(
        "我确认：本次保存将修改 {}，已保存的微软授权会被清除，之后需要重新登录。",
        labels.join("、")
    )
}

/// Whether editing this field withdraws a confirmation tick given for
/// the previous state. The switch and the site fields are not
/// credentials, so editing them must not withdraw a tick the
/// credentials still need; clearing a credential field back to blank
/// withdraws it too, because it changed what a save would do.
pub fn patch_resets_confirm(field: &str) -> bool {
    !matches!(
        field,
        "siteTitle"
            | "siteLogo"
            | "publicAccess"
            | "streamMode"
            | "rootPath"
            | "protectedFolders"
            | "folderPassword"
    )
}

/// The refusal shown when a credential-changing save is submitted
/// without the tick.
pub const CONFIRM_REQUIRED_MESSAGE: &str =
    "本次保存会修改 Azure 凭据并清除已保存的授权，需要重新登录 Microsoft。请勾选下方确认框。";

/// Whether this save must be refused before any request: credentials
/// would change and the confirmation tick is not given.
pub fn save_blocked(changed: &[CredentialField], confirm_reauth: bool) -> Option<&'static str> {
    if !changed.is_empty() && !confirm_reauth {
        Some(CONFIRM_REQUIRED_MESSAGE)
    } else {
        None
    }
}

/// What a settings save decided.
#[derive(Debug, Clone, PartialEq)]
pub struct SaveOutcome {
    /// The refilled loaded state on success; `None` on failure, meaning
    /// "keep the form exactly as typed" (a rejected body changes nothing
    /// on the server, so the owner fixes the named field in place).
    pub loaded: Option<Loaded>,
    pub error: String,
    pub saved: bool,
    /// Whether the write dropped the stored refresh token — computed by
    /// the caller *before* the write and carried through here, because
    /// after it the fact is no longer knowable from the form.
    pub drop_token: bool,
    /// Every save re-reads the shell state, credential change included:
    /// only the shell owns `/api/config`.
    pub refresh: bool,
}

/// Applies a `put_settings` answer.
pub fn save_outcome(
    result: &Result<SettingsView, ApiError>,
    would_drop_token: bool,
) -> SaveOutcome {
    match result {
        Ok(next) => SaveOutcome {
            loaded: Some(Loaded::from_view(next.clone())),
            error: String::new(),
            saved: true,
            drop_token: would_drop_token,
            refresh: true,
        },
        Err(error) => SaveOutcome {
            loaded: None,
            error: if error.message.is_empty() {
                "保存失败，请重试".to_string()
            } else {
                error.message.clone()
            },
            saved: false,
            drop_token: false,
            refresh: false,
        },
    }
}

/// The payload for this form, refusing an unknown stream mode without
/// tripping [`build_settings_payload`]'s panic.
///
/// Task 3's builder is infallible by design (the old client's thrown
/// error, spelled as a panic). Reachable values of this form's
/// `stream_mode` are `settings_form_from_view`'s wire name and the two
/// constrained `<select>` options, so the panic is unreachable from the
/// UI — but this guard is the belt behind that brace: it refuses with
/// the very line the old page's catch produced for the thrown error,
/// instead of unwinding the component. A blank mode is an omission
/// (keep), not an unknown mode, and builds normally.
pub fn guarded_payload(
    form: &SettingsForm,
    view: &SettingsView,
) -> Result<SettingsPayload, String> {
    if !is_blank(&form.stream_mode) && !is_known_mode(&form.stream_mode) {
        return Err("保存失败，请重试".to_string());
    }
    Ok(build_settings_payload(form, view))
}

/// The message a failed settings load shows: the backend's own, or the
/// page's one line for a silent failure.
pub fn load_error_message(error: &ApiError) -> String {
    if error.message.is_empty() {
        "读取设置失败".to_string()
    } else {
        error.message.clone()
    }
}

/// The connection row's answer: what the shell knows, sharpened by a
/// save this page just made. A display flag only — never cleared,
/// because the way back is `/api/auth/start`, a full navigation.
pub fn is_connected(authorized: bool, reauth_required: bool) -> bool {
    authorized && !reauth_required
}

/// The message a failed reset call should show.
///
/// Branching on `code`, never on the message. Three earn their own
/// words: `enrollment_in_progress` (a reset is already staged and
/// cannot be replaced or re-shown from here — say how long it lasts),
/// `otp_replayed` (the code was right and already spent), and
/// `rate_limited` (the credential was not even looked at). Everything
/// else carries the backend's Chinese message as-is.
pub fn describe_reset_error(error: &ApiError, fallback: &str) -> String {
    if error.code == "enrollment_in_progress" {
        return "已有一个待完成的重置记录（约 15 分钟内有效），这段时间内不能重新开始。扫描刚才那张二维码并确认新动态码即可完成；二维码已经关掉的话，等它过期后再来。".to_string();
    }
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

/// The reset start's local check: six digits, so a typo does not spend
/// one of the metered attempts.
pub fn validate_reset_code(code: &str) -> Result<(), String> {
    if is_six_digits(code) {
        Ok(())
    } else {
        Err("请输入当前认证器上的 6 位动态码。".to_string())
    }
}

/// What starting a reset decided.
#[derive(Debug, Clone, PartialEq)]
pub struct ResetStartOutcome {
    pub enrollment: Option<Enrollment>,
    pub error: String,
    /// The current code is spent exactly when the stage succeeded.
    pub clear_code: bool,
}

/// Applies a `start_otp_reset` answer.
pub fn reset_start_outcome(result: &Result<Enrollment, ApiError>) -> ResetStartOutcome {
    match result {
        Ok(enrollment) => ResetStartOutcome {
            enrollment: Some(enrollment.clone()),
            error: String::new(),
            clear_code: true,
        },
        Err(error) => ResetStartOutcome {
            enrollment: None,
            error: describe_reset_error(error, "无法开始重置，请重试"),
            clear_code: false,
        },
    }
}

/// What confirming a reset decided.
#[derive(Debug, Clone, PartialEq)]
pub struct ResetConfirmOutcome {
    /// The enrollment still on screen: kept after an ordinary failure,
    /// gone after success or expiry (the only code that may clear it —
    /// this page cannot show that QR again).
    pub enrollment: Option<Enrollment>,
    pub error: String,
    /// The new authenticator is live; the done panel replaces the form.
    pub done: bool,
    /// The commit bumped the session version, so the shell total must be
    /// re-read before anything describes the old session.
    pub refresh: bool,
}

/// Applies a `confirm_admin_enrollment` answer in the reset flow.
/// `keeps_qr_on_failure` owns the keep/drop rule, shared with the login
/// page so a mistyped digit costs a retry rather than the enrollment.
pub fn reset_confirm_outcome(
    result: &Result<OkResponse, ApiError>,
    current: &Enrollment,
) -> ResetConfirmOutcome {
    match result {
        Ok(_) => ResetConfirmOutcome {
            enrollment: None,
            error: String::new(),
            done: true,
            refresh: true,
        },
        Err(error) => ResetConfirmOutcome {
            enrollment: if keeps_qr_on_failure(&error.code) {
                Some(current.clone())
            } else {
                None
            },
            error: describe_reset_error(error, "确认失败，请重试"),
            done: false,
            refresh: false,
        },
    }
}

/// The mode select; the same two values the wizard offers.
const STREAM_MODE_OPTIONS: [(&str, &str); 2] = [
    ("redirect", "redirect（微软直链，服务器零带宽）"),
    ("proxy", "proxy（经本服务器转发）"),
];

/// The tenant select, with the same three choices the wizard offers.
const TENANT_OPTIONS: [(TenantChoice, &str, &str); 3] = [
    (
        TenantChoice::Organizations,
        "organizations",
        "organizations（工作/学校账户）",
    ),
    (
        TenantChoice::Consumers,
        "consumers",
        "consumers（个人版 OneDrive）",
    ),
    (TenantChoice::Custom, "custom", "自定义（直接填租户 ID）"),
];

fn tenant_choice_from_value(value: &str) -> TenantChoice {
    match value {
        "consumers" => TenantChoice::Consumers,
        "custom" => TenantChoice::Custom,
        _ => TenantChoice::Organizations,
    }
}

fn admin_settings_style() -> Style {
    Style::new(css!(
        r##"
        display: flex;
        flex: 1;
        min-height: 0;
        flex-direction: column;
        align-items: center;
        overflow-y: auto;
        overscroll-behavior: contain;
        padding: var(--space-6) var(--space-4);

        & .card {
            /* Named container for the settings grid: the two-column
               field rows answer to the card the fields actually sit in
               (content-box), not to the viewport behind the page. */
            container-type: inline-size;
            container-name: admin-card;
            display: flex;
            width: 100%;
            max-width: 736px;
            flex-direction: column;
            gap: var(--space-5);
            padding: var(--space-5);
            border-radius: var(--radius-lg);
            background: var(--bg);
            box-shadow: var(--shadow);
        }

        & .title {
            margin: 0;
            font-size: 1.15rem;
            font-weight: 500;
            text-wrap: balance;
        }

        & .form {
            display: flex;
            flex-direction: column;
            gap: var(--space-5);
        }

        & .section {
            display: flex;
            flex-direction: column;
            gap: var(--space-3);
            padding: var(--space-4);
            border-radius: var(--radius-lg);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
        }

        & .section-title {
            margin: 0;
            color: var(--text);
            font-size: 0.9rem;
            font-weight: 500;
            letter-spacing: 0.02em;
        }

        & .grid {
            display: grid;
            grid-template-columns: 1fr;
            gap: var(--space-4);
        }

        @container admin-card (min-width: 576px) {
            & .grid {
                grid-template-columns: 1fr 1fr;
            }
        }

        /* Narrow card: sections shed their inner padding first, so the
           fields keep the room the card no longer has. (The card's own
           padding is the container's, and a container never styles
           itself — hence the sections, its descendants.) */
        @container admin-card (max-width: 420px) {
            & .section {
                padding: var(--space-3);
            }
        }

        & .grid > .field {
            min-width: 0;
        }

        & .field {
            display: flex;
            flex-direction: column;
            gap: var(--space-2);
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
            font-family: inherit;
            font-size: 0.95rem;
            transition: box-shadow 200ms ease-out;
        }

        & .input:focus {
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
            line-height: 1.6;
        }

        & .status {
            display: flex;
            flex-wrap: wrap;
            align-items: center;
            gap: var(--space-2);
            padding: var(--space-2) var(--space-3);
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            font-size: 0.85rem;
        }

        & .ok {
            color: var(--success);
            font-weight: 500;
        }

        & .off {
            color: var(--warning);
            font-weight: 500;
        }

        & .status-text {
            flex: 1;
            min-width: 128px;
            color: var(--muted);
        }

        & .reauth {
            flex: none;
            padding: var(--space-1) var(--space-3);
            border: 0;
            border-radius: var(--radius-sm);
            background: var(--bg);
            box-shadow: var(--neu-raised-sm);
            color: var(--accent);
            font-family: inherit;
            font-size: 0.85rem;
            cursor: pointer;
            text-decoration: none;
            transition: box-shadow 200ms ease-out, color 200ms ease-out;
        }

        & .reauth:hover {
            box-shadow: var(--neu-raised-xs);
            color: var(--accent-hover);
        }

        & .reauth:active {
            box-shadow: var(--neu-recessed-sm);
        }

        & .reauth:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 2px;
        }

        & .switch-row {
            display: inline-flex;
            align-self: flex-start;
            align-items: center;
            gap: var(--space-2);
            padding: var(--space-2) var(--space-3);
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            cursor: pointer;
            transition: box-shadow 200ms ease-out;
        }

        & .switch-row:focus-within {
            box-shadow: var(--neu-recessed-focus);
        }

        & .switch {
            width: 1.1rem;
            height: 1.1rem;
            flex: none;
            margin: 0;
            accent-color: var(--accent);
            cursor: pointer;
        }

        & .switch-label {
            font-size: 0.9rem;
            font-weight: 500;
        }

        & .rules {
            display: flex;
            margin: 0;
            flex-direction: column;
            gap: var(--space-2);
            padding-left: var(--space-4);
            color: var(--muted);
            font-size: 0.85rem;
            line-height: 1.6;
        }

        & .rules strong {
            color: var(--text);
        }

        & .confirm {
            display: flex;
            align-items: flex-start;
            gap: var(--space-2);
            padding: var(--space-2) var(--space-3);
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            color: var(--warning);
            font-size: 0.8rem;
            line-height: 1.5;
        }

        & .confirm input[type="checkbox"] {
            flex: none;
            margin: 2px 0 0;
            accent-color: var(--warning);
        }

        & .saved {
            padding: var(--space-3);
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            color: var(--success);
            font-size: 0.85rem;
        }

        & .reauth-notice {
            display: flex;
            flex-direction: column;
            gap: var(--space-1);
            padding: var(--space-3);
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            color: var(--warning);
            font-size: 0.85rem;
            line-height: 1.5;
        }

        & .reauth-title {
            margin: 0;
            font-weight: 500;
        }

        & .reauth-notice p {
            margin: 0;
        }

        & .danger {
            display: flex;
            flex-direction: column;
            gap: var(--space-3);
            padding: var(--space-4);
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
        }

        & .danger .section-title {
            color: var(--warning);
        }

        & .reset-form {
            display: flex;
            flex-direction: column;
            gap: var(--space-3);
        }

        & .back-row {
            display: flex;
            flex-direction: column;
            align-items: flex-start;
            gap: var(--space-2);
        }

        & .secondary {
            align-self: flex-start;
            padding: var(--space-2) var(--space-4);
            border: 0;
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-raised-sm);
            color: var(--text);
            font-family: inherit;
            font-size: 0.9rem;
            font-weight: 500;
            cursor: pointer;
            transition: box-shadow 200ms ease-out, color 200ms ease-out;
        }

        & .secondary:hover:not(:disabled) {
            box-shadow: var(--neu-raised-xs);
            color: var(--accent);
        }

        & .secondary:active:not(:disabled) {
            box-shadow: var(--neu-recessed-sm);
        }

        & .secondary:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 2px;
        }

        & .secondary:disabled {
            box-shadow: var(--neu-recessed-sm);
            color: var(--text-faint);
            cursor: not-allowed;
        }

        /* A plain in-flow row, deliberately not sticky and not
           full-bleed: the previous sticky strip (negative margins to
           the card edges, bottom corners rounded) always read as
           overlapping the 重置认证器 section below it, at rest and
           while scrolling alike. In-flow with the form's own gap, it
           cannot overlap anything. */
        & .actions {
            display: flex;
            align-items: center;
            gap: var(--space-3);
            padding: var(--space-3) var(--space-4);
            border-radius: var(--radius-lg);
            background: var(--bg);
            box-shadow: var(--neu-raised-sm);
        }

        & .submit {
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
            font-size: 0.85rem;
        }

        & .loading {
            margin: 0;
            padding: var(--space-4);
            color: var(--muted);
            font-size: 0.9rem;
            text-align: center;
        }

        & .saved-title {
            margin: 0;
            font-weight: 500;
        }

        & .saved-text {
            margin: 0;
            color: var(--muted);
            font-size: 0.85rem;
            line-height: 1.6;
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
    "##
    ))
    .expect("built-in component stylesheet must parse")
}

fn origin() -> String {
    web_sys::window()
        .and_then(|window| window.location().origin().ok())
        .unwrap_or_default()
}

/// Reads an input's current value out of an event target. A `<textarea>` target is
/// `HtmlTextAreaElement`, not `HtmlInputElement`, so both are tried (`dyn_ref` does not
/// consume the target).
fn input_value(event: &InputEvent) -> Option<String> {
    let target = event.target()?;
    if let Some(input) = target.dyn_ref::<web_sys::HtmlInputElement>() {
        return Some(input.value());
    }
    target
        .dyn_ref::<web_sys::HtmlTextAreaElement>()
        .map(|area| area.value())
}

fn select_value(event: &Event) -> Option<String> {
    event
        .target()
        .and_then(|target| target.dyn_into::<web_sys::HtmlSelectElement>().ok())
        .map(|select| select.value())
}

fn checkbox_value(event: &Event) -> Option<bool> {
    event
        .target()
        .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok())
        .map(|input| input.checked())
}

/// One labelled field: a label, the control, and the hint that says what
/// leaving it blank would mean.
fn field(id: &str, label: &str, hint: Option<String>, control: Html) -> Html {
    let hint_block = match hint {
        Some(hint) if !hint.is_empty() => html! { <p class="hint">{ hint }</p> },
        _ => Html::default(),
    };
    html! {
        <div class="field">
            <label class="label" for={id.to_string()}>{ label.to_string() }</label>
            { control }
            { hint_block }
        </div>
    }
}

#[function_component(AdminSettings)]
pub fn admin_settings(props: &AdminSettingsProps) -> Html {
    let style = admin_settings_style();
    let loaded = use_state_eq(|| None::<Loaded>);
    let saving = use_state_eq(|| false);
    let error = use_state_eq(String::new);
    let saved = use_state_eq(|| false);
    let confirm_reauth = use_state_eq(|| false);
    let reauth_required = use_state_eq(|| false);

    let reset_code = use_state_eq(String::new);
    let reset_enrollment = use_state_eq(|| None::<Enrollment>);
    let reset_busy = use_state_eq(|| false);
    let reset_error = use_state_eq(String::new);
    let reset_done = use_state_eq(|| false);

    // The settings are read when the page mounts — once, and again only
    // through a save's own response. A field filled from a five-minute-old
    // response is a field that would overwrite whatever changed since.
    {
        let loaded = loaded.clone();
        let error = error.clone();
        let saved = saved.clone();
        let confirm_reauth = confirm_reauth.clone();
        use_effect_with((), move |_| {
            yew::platform::spawn_local(async move {
                match get_settings().await {
                    Ok(next) => {
                        loaded.set(Some(Loaded::from_view(next)));
                        saved.set(false);
                        confirm_reauth.set(false);
                    }
                    Err(failure) => error.set(load_error_message(&failure)),
                }
            });
            || {}
        });
    }

    // --- form patches: one functional patch per input --------------------

    let patch_text = |apply: fn(&mut SettingsForm, String), field_name: &'static str| {
        let loaded = loaded.clone();
        let saved = saved.clone();
        let confirm_reauth = confirm_reauth.clone();
        Callback::from(move |event: InputEvent| {
            if let Some(value) = input_value(&event) {
                if let Some(current) = (*loaded).clone() {
                    let mut next = current.clone();
                    apply(&mut next.form, value);
                    loaded.set(Some(next));
                }
                saved.set(false);
                if patch_resets_confirm(field_name) {
                    confirm_reauth.set(false);
                }
            }
        })
    };
    let on_site_title = patch_text(|form, value| form.site_title = value, "siteTitle");
    let on_site_logo = patch_text(|form, value| form.site_logo = value, "siteLogo");
    let on_root_path = patch_text(|form, value| form.root_path = value, "rootPath");
    let on_client_id = patch_text(|form, value| form.client_id = value, "clientId");
    let on_client_secret = patch_text(|form, value| form.client_secret = value, "clientSecret");
    let on_redirect_uri = patch_text(|form, value| form.redirect_uri = value, "redirectUri");
    let on_protected_folders = patch_text(
        |form, value| form.protected_folders_text = value,
        "protectedFolders",
    );
    let on_folder_password =
        patch_text(|form, value| form.folder_password = value, "folderPassword");

    let on_stream_mode = {
        let loaded = loaded.clone();
        let saved = saved.clone();
        let confirm_reauth = confirm_reauth.clone();
        Callback::from(move |event: Event| {
            if let Some(value) = select_value(&event) {
                if let Some(mut current) = (*loaded).clone() {
                    // The select only ever offers the two known modes; the
                    // value lands verbatim and `guarded_payload` refuses
                    // anything else before it can reach the builder.
                    current.form.stream_mode = value;
                    loaded.set(Some(current));
                }
                saved.set(false);
                if patch_resets_confirm("streamMode") {
                    confirm_reauth.set(false);
                }
            }
        })
    };

    let on_public_access = {
        let loaded = loaded.clone();
        let saved = saved.clone();
        let confirm_reauth = confirm_reauth.clone();
        Callback::from(move |event: Event| {
            if let Some(checked) = checkbox_value(&event) {
                if let Some(mut current) = (*loaded).clone() {
                    current.form.public_access = checked;
                    loaded.set(Some(current));
                }
                saved.set(false);
                if patch_resets_confirm("publicAccess") {
                    confirm_reauth.set(false);
                }
            }
        })
    };

    // The tenant select writes its split state and folds it into the
    // string the payload builder reads; like every credential edit it
    // withdraws the tick.
    let on_tenant_choice = {
        let loaded = loaded.clone();
        let saved = saved.clone();
        let confirm_reauth = confirm_reauth.clone();
        Callback::from(move |event: Event| {
            if let Some(value) = select_value(&event) {
                let choice = tenant_choice_from_value(&value);
                if let Some(mut current) = (*loaded).clone() {
                    let mut next_tenant = current.tenant.clone();
                    next_tenant.choice = choice;
                    current.form.tenant = join_tenant(&next_tenant);
                    current.tenant = next_tenant;
                    loaded.set(Some(current));
                }
                saved.set(false);
                confirm_reauth.set(false);
            }
        })
    };
    let on_tenant_custom = {
        let loaded = loaded.clone();
        let saved = saved.clone();
        let confirm_reauth = confirm_reauth.clone();
        Callback::from(move |event: InputEvent| {
            if let Some(value) = input_value(&event) {
                if let Some(mut current) = (*loaded).clone() {
                    let mut next_tenant = current.tenant.clone();
                    next_tenant.custom = value;
                    current.form.tenant = join_tenant(&next_tenant);
                    current.tenant = next_tenant;
                    loaded.set(Some(current));
                }
                saved.set(false);
                confirm_reauth.set(false);
            }
        })
    };
    let on_confirm_reauth = {
        let confirm_reauth = confirm_reauth.clone();
        Callback::from(move |event: Event| {
            if let Some(checked) = checkbox_value(&event) {
                confirm_reauth.set(checked);
            }
        })
    };

    // --- the save ----------------------------------------------------------

    let on_submit = {
        let loaded = loaded.clone();
        let saving = saving.clone();
        let error = error.clone();
        let saved = saved.clone();
        let confirm_reauth = confirm_reauth.clone();
        let reauth_required = reauth_required.clone();
        let site = props.site.clone();
        let in_flight = *saving;
        let snapshot = (*loaded).clone();
        let ticked = *confirm_reauth;
        Callback::from(move |event: SubmitEvent| {
            event.prevent_default();
            if in_flight {
                return;
            }
            let Some(current) = snapshot.clone() else {
                return;
            };
            // Not a `window.confirm`: the message belongs in the same box
            // as the backend's own copy, and the decision stays a tested
            // function (`credential_changes`).
            let changed = credential_changes(&current.form, &current.view);
            if let Some(message) = save_blocked(&changed, ticked) {
                error.set(message.to_string());
                return;
            }
            let payload = match guarded_payload(&current.form, &current.view) {
                Ok(payload) => payload,
                Err(message) => {
                    error.set(message);
                    return;
                }
            };
            // Computed before the write: after it, `credential_changes`
            // would compare the new form against the new view and report
            // "nothing changed" — the very fact this branch needs.
            let would_drop_token = !changed.is_empty();
            let loaded = loaded.clone();
            let saving = saving.clone();
            let error = error.clone();
            let saved = saved.clone();
            let confirm_reauth = confirm_reauth.clone();
            let reauth_required = reauth_required.clone();
            let site = site.clone();
            saving.set(true);
            error.set(String::new());
            yew::platform::spawn_local(async move {
                let outcome = save_outcome(&put_settings(&payload).await, would_drop_token);
                if let Some(next) = outcome.loaded.clone() {
                    // The response is the new view, so the form re-prefills
                    // from it: the secret field goes blank again, and
                    // saving the same form twice is a no-op rather than a
                    // second credential change.
                    loaded.set(Some(next));
                    confirm_reauth.set(false);
                    saved.set(true);
                    if outcome.drop_token {
                        reauth_required.set(true);
                    }
                    error.set(String::new());
                } else {
                    saved.set(false);
                    error.set(outcome.error.clone());
                }
                if outcome.refresh {
                    // Always, including after a credential change: the
                    // top bar reads its title from `/api/config`, the
                    // guard reads `publicAccess` from it, and only the
                    // shell owns that signal.
                    site.refresh_config().await;
                }
                saving.set(false);
            });
        })
    };

    // --- 重置认证器 --------------------------------------------------------

    let on_start_reset = {
        let reset_code = reset_code.clone();
        let reset_enrollment = reset_enrollment.clone();
        let reset_busy = reset_busy.clone();
        let reset_error = reset_error.clone();
        let reset_done = reset_done.clone();
        let in_flight = *reset_busy;
        Callback::from(move |event: SubmitEvent| {
            event.prevent_default();
            if in_flight {
                return;
            }
            // Six digits, checked here so a typo does not spend one of
            // the metered attempts.
            if let Err(message) = validate_reset_code(&reset_code) {
                reset_error.set(message);
                return;
            }
            let typed = (*reset_code).clone();
            let reset_code = reset_code.clone();
            let reset_enrollment = reset_enrollment.clone();
            let reset_busy = reset_busy.clone();
            let reset_error = reset_error.clone();
            let reset_done = reset_done.clone();
            reset_busy.set(true);
            reset_error.set(String::new());
            yew::platform::spawn_local(async move {
                let outcome = reset_start_outcome(&start_otp_reset(&typed).await);
                if let Some(staged) = outcome.enrollment.clone() {
                    reset_enrollment.set(Some(staged));
                    reset_done.set(false);
                }
                if outcome.clear_code {
                    // The current code is spent; keeping it in a signal
                    // would leave it in memory for no reason.
                    reset_code.set(String::new());
                }
                reset_error.set(outcome.error);
                reset_busy.set(false);
            });
        })
    };

    let on_confirm_reset = {
        let reset_enrollment = reset_enrollment.clone();
        let reset_busy = reset_busy.clone();
        let reset_error = reset_error.clone();
        let reset_done = reset_done.clone();
        let site = props.site.clone();
        let in_flight = *reset_busy;
        let current = (*reset_enrollment).clone();
        Callback::from(move |typed: String| {
            if in_flight {
                return;
            }
            let Some(current) = current.clone() else {
                return;
            };
            let reset_enrollment = reset_enrollment.clone();
            let reset_busy = reset_busy.clone();
            let reset_error = reset_error.clone();
            let reset_done = reset_done.clone();
            let site = site.clone();
            reset_busy.set(true);
            reset_error.set(String::new());
            yew::platform::spawn_local(async move {
                let outcome =
                    reset_confirm_outcome(&confirm_admin_enrollment(&typed).await, &current);
                reset_enrollment.set(outcome.enrollment.clone());
                if outcome.done {
                    reset_done.set(true);
                }
                reset_error.set(outcome.error.clone());
                if outcome.refresh {
                    // The commit bumped the session version; every other
                    // browser's cookie died at that moment.
                    site.refresh_config().await;
                }
                reset_busy.set(false);
            });
        })
    };

    // 返回上一步 — puts the start form back on screen. It does **not**
    // cancel the staged reset: there is no endpoint that releases a
    // `Reset` record, so the record lives out its 15 minutes whatever
    // this page shows, and a start attempted before then answers
    // `409 enrollment_in_progress`, which `describe_reset_error`
    // explains in words.
    let on_return_to_reset_start = {
        let reset_enrollment = reset_enrollment.clone();
        let reset_error = reset_error.clone();
        Callback::from(move |_| {
            reset_enrollment.set(None);
            reset_error.set(String::new());
        })
    };

    let on_reset_code_input = {
        let reset_code = reset_code.clone();
        Callback::from(move |event: InputEvent| {
            if let Some(value) = input_value(&event) {
                reset_code.set(normalize_code(&value));
            }
        })
    };

    let connected = is_connected(props.authorized, *reauth_required);
    let derived_redirect_uri = default_redirect_uri(&origin());

    let unconnected_notice = if !props.authorized {
        html! {
            <p class="notice">
                { "还没有连接 OneDrive，设置保存后需要授权一次才能浏览文件。" }
                <Link<Route> to={Route::Authorize} classes="link">{ "前往授权" }</Link<Route>>
            </p>
        }
    } else {
        Html::default()
    };

    // Two exclusive states, one at a time. There is no separate loading
    // flag: `loaded === None` already means "no form to show yet", and
    // the only two reasons for that are a request in flight (say
    // 加载中…) and a request that failed (say why).
    let body = match (*loaded).clone() {
        None => {
            if error.is_empty() {
                html! { <p class="loading" role="status">{ "加载中…" }</p> }
            } else {
                html! { <div class="error" role="alert">{ (*error).clone() }</div> }
            }
        }
        Some(current) => {
            let changed = credential_changes(&current.form, &current.view);

            let tenant_value = match current.tenant.choice {
                TenantChoice::Organizations => "organizations",
                TenantChoice::Consumers => "consumers",
                TenantChoice::Custom => "custom",
            };
            // `selected=` per option: the select-level `value=` does not
            // establish selectedness in Yew/DOM, so without it the browser
            // falls back to the last option (Task 12 fix round 1, defect 2).
            let tenant_options: Vec<Html> = TENANT_OPTIONS
                .iter()
                .map(|(_choice, value, label)| {
                    let selected = *value == tenant_value;
                    html! { <option value={*value} selected={selected}>{ *label }</option> }
                })
                .collect();
            let custom_tenant = if current.tenant.choice == TenantChoice::Custom {
                html! {
                    <input
                        id="tenantCustom"
                        name="tenant_custom"
                        class="input mono"
                        type="text"
                        placeholder="contoso.onmicrosoft.com"
                        value={current.tenant.custom.clone()}
                        oninput={on_tenant_custom.clone()}
                        autocomplete="off"
                        spellcheck="false"
                        aria-label="租户 ID"
                    />
                }
            } else {
                Html::default()
            };

            let stream_options: Vec<Html> = STREAM_MODE_OPTIONS
                .iter()
                .map(|(value, label)| {
                    let selected = *value == current.form.stream_mode.as_str();
                    html! { <option value={*value} selected={selected}>{ *label }</option> }
                })
                .collect();

            let confirm_block = if changed.is_empty() {
                Html::default()
            } else {
                html! {
                    <label class="confirm">
                        <input
                            id="confirmReauth"
                            name="confirm_reauth"
                            type="checkbox"
                            checked={*confirm_reauth}
                            onchange={on_confirm_reauth.clone()}
                        />
                        <span>{ confirm_text(&changed) }</span>
                    </label>
                }
            };

            let reauth_block = if *reauth_required {
                html! {
                    <div class="reauth-notice" role="alert">
                        <p class="reauth-title">{ "凭据已变更，必须重新授权" }</p>
                        <p>
                            {
                                "已保存的微软授权随旧凭据一起失效了。点上方 重新授权 用新应用注册重新登录微软；页面会重新加载，站点标题等改动会同时生效。"
                            }
                        </p>
                    </div>
                }
            } else {
                Html::default()
            };

            let error_block = if error.is_empty() {
                Html::default()
            } else {
                html! { <div class="error" role="alert">{ (*error).clone() }</div> }
            };

            let saved_block = if *saved && !*reauth_required {
                html! { <div class="saved" role="status">{ "已保存。" }</div> }
            } else {
                Html::default()
            };

            let secret_hint = if current.view.has_client_secret {
                "密钥不会回显；留空表示保持已保存的那个，填入新值则替换。"
            } else {
                "尚未保存密钥；留空表示保持不变。"
            };
            let secret_placeholder = if current.view.has_client_secret {
                "留空保持不变"
            } else {
                ""
            };
            let folder_password_placeholder = if current.view.has_folder_password {
                "留空保持不变"
            } else {
                ""
            };
            let redirect_hint = format!(
                "留空表示按访问域名推断为 {}。该地址必须已在 Azure 应用注册里登记。",
                derived_redirect_uri
            );

            // 管理员安全 is a *sibling* of the settings form, not a child:
            // `EnrollmentForm` renders a `<form>` of its own, and a nested
            // form is invalid HTML — the parser drops the inner opening
            // tag, so 确认并完成绑定 would submit the *settings* form.
            let danger_block = {
                let reset_body = if let Some(pending) = (*reset_enrollment).clone() {
                    html! {
                        <>
                            <EnrollmentForm
                                enrollment={pending}
                                busy={*reset_busy}
                                error={(*reset_error).clone()}
                                on_confirm={on_confirm_reset.clone()}
                            />
                            <div class="back-row">
                                <button
                                    class="secondary"
                                    type="button"
                                    onclick={on_return_to_reset_start.clone()}
                                    disabled={*reset_busy}
                                >
                                    { "返回上一步" }
                                </button>
                                <p class="hint">
                                    {
                                        "返回只是把这个区域切回输入框：待完成的重置记录仍然保留（约 15 分钟），这期间重新开始会被拒绝。想继续，扫描上面那张二维码并确认 6 位新动态码即可。"
                                    }
                                </p>
                            </div>
                        </>
                    }
                } else if *reset_done {
                    html! {
                        <div class="saved" role="status">
                            <p class="saved-title">{ "新的认证器已生效" }</p>
                            <p class="saved-text">
                                { "当前认证器已被替换，其它设备上的管理员会话已失效，需要用新认证器重新登录。" }
                            </p>
                        </div>
                    }
                } else {
                    let reset_error_block = if reset_error.is_empty() {
                        Html::default()
                    } else {
                        html! { <div class="error" role="alert">{ (*reset_error).clone() }</div> }
                    };
                    html! {
                        <form class="reset-form" onsubmit={on_start_reset.clone()}>
                            { field(
                                "resetCurrentCode",
                                "当前动态码",
                                Some("当前认证器 App 上显示的 6 位数字。".to_string()),
                                html! {
                                    <input
                                        id="resetCurrentCode"
                                        name="reset_current_code"
                                        class="input mono"
                                        type="text"
                                        value={(*reset_code).clone()}
                                        oninput={on_reset_code_input.clone()}
                                        inputmode="numeric"
                                        pattern="[0-9]{6}"
                                        maxlength="6"
                                        autocomplete="one-time-code"
                                        spellcheck="false"
                                    />
                                },
                            ) }
                            { reset_error_block }
                            <button class="secondary" type="submit" disabled={*reset_busy}>
                                { if *reset_busy { "验证中…" } else { "开始重置" } }
                            </button>
                        </form>
                    }
                };

                html! {
                    <section class="danger">
                        <h2 class="section-title">{ "重置认证器" }</h2>
                        <p class="hint">
                            {
                                "换手机或认证器丢失时，用当前认证器授权一次替换：先输入它现在显示的 6 位动态码，再扫描新的二维码并确认。确认新码后当前认证器立即作废，其它设备上的管理员会话也同时失效。"
                            }
                        </p>
                        { reset_body }
                    </section>
                }
            };

            html! {
                <div class="form">
                    <form class="form" onsubmit={on_submit}>
                        <div class="status">
                            <span class={if connected { "ok" } else { "off" }}>
                                { if connected { "● 已连接" } else { "● 未连接" } }
                            </span>
                            <span class="status-text">
                                {
                                    if connected {
                                        "已取得微软授权。"
                                    } else {
                                        "尚未取得微软授权，文件列表不可用。"
                                    }
                                }
                            </span>
                            // An anchor, not a scripted navigation: the
                            // backend answers with its own 302, and a
                            // plain href gets there with no JS (the old
                            // `location.href = AUTH_START_PATH`).
                            <a class="reauth" href={AUTH_START_PATH}>{ "重新授权" }</a>
                        </div>

                        <section class="section">
                            <h2 class="section-title">{ "站点" }</h2>
                            <div class="grid">
                                { field(
                                    "siteTitle",
                                    "站点标题",
                                    None,
                                    html! {
                                        <input
                                            id="siteTitle"
                                            name="site_title"
                                            class="input"
                                            type="text"
                                            value={current.form.site_title.clone()}
                                            oninput={on_site_title.clone()}
                                            autocomplete="off"
                                        />
                                    },
                                ) }

                                { field(
                                    "siteLogo",
                                    "站点 Logo",
                                    Some("一个 emoji，或图片地址。".to_string()),
                                    html! {
                                        <input
                                            id="siteLogo"
                                            name="site_logo"
                                            class="input"
                                            type="text"
                                            value={current.form.site_logo.clone()}
                                            oninput={on_site_logo.clone()}
                                            autocomplete="off"
                                            spellcheck="false"
                                            placeholder="🗂️"
                                        />
                                    },
                                ) }

                                { field(
                                    "streamMode",
                                    "播放模式",
                                    Some("只影响音视频播放与普通下载；直链约一小时过期，长视频建议 proxy。".to_string()),
                                    html! {
                                        <select
                                            id="streamMode"
                                            name="stream_mode"
                                            class="input"
                                            value={current.form.stream_mode.clone()}
                                            onchange={on_stream_mode.clone()}
                                        >
                                            { stream_options }
                                        </select>
                                    },
                                ) }
                            </div>

                            { field(
                                "rootPath",
                                "根文件夹",
                                Some("OneDrive 中的文件夹路径，如 /Photos；填 / 表示整个网盘。改动立即生效，不需要重新授权；收藏/最近访问中的旧路径可能失效。路径不存在或不是文件夹时将无法浏览。".to_string()),
                                html! {
                                    <input
                                        id="rootPath"
                                        name="root_path"
                                        class="input mono"
                                        type="text"
                                        value={current.form.root_path.clone()}
                                        oninput={on_root_path.clone()}
                                        placeholder="/（整个 OneDrive 根目录）"
                                        autocomplete="off"
                                        spellcheck="false"
                                    />
                                },
                            ) }
                        </section>

                        <section class="section">
                            <h2 class="section-title">{ "公开访问" }</h2>
                            <label class="switch-row" for="publicAccess">
                                <input
                                    id="publicAccess"
                                    name="public_access"
                                    class="switch"
                                    type="checkbox"
                                    checked={current.form.public_access}
                                    onchange={on_public_access.clone()}
                                />
                                <span class="switch-label">
                                    {
                                        if current.form.public_access {
                                            "公开访问已开启"
                                        } else {
                                            "公开访问已关闭"
                                        }
                                    }
                                </span>
                            </label>
                            <ul class="rules">
                                <li>
                                    <strong>{ "开启" }</strong>
                                    { "：任何人可浏览、预览、播放和下载；目录锁仍然有效，加了锁的目录还是要口令。" }
                                </li>
                                <li>
                                    <strong>{ "关闭" }</strong>
                                    { "：浏览、预览、播放和下载都需要管理员登录；收藏、最近访问和播放进度始终只有管理员可见，与这个开关无关。" }
                                </li>
                            </ul>
                        </section>

                        <section class="section">
                            <h2 class="section-title">{ "目录保护" }</h2>
                            <p class="hint">
                                {
                                    "列入清单的目录及其子目录需要输入统一口令；输一次，7 天内所有受保护目录都打开。清单与口令都要填才生效，改口令后已解锁的浏览器需要重新输入。"
                                }
                            </p>
                            { field(
                                "protectedFolders",
                                "受保护的文件夹",
                                Some("相对根文件夹填写，一行一个路径，按浏览器地址栏里看到的路径填，如 /相册；留空行会忽略，填 / 表示保护整个根目录。".to_string()),
                                html! {
                                    <textarea
                                        id="protectedFolders"
                                        name="protected_folders"
                                        class="input mono"
                                        rows="4"
                                        value={current.form.protected_folders_text.clone()}
                                        oninput={on_protected_folders.clone()}
                                        placeholder="/相册\n/私密/文档"
                                        autocomplete="off"
                                        spellcheck="false"
                                    />
                                },
                            ) }
                            { field(
                                "folderPassword",
                                "口令",
                                Some("留空表示保持不变；填入新值则替换。".to_string()),
                                html! {
                                    <input
                                        id="folderPassword"
                                        name="folder_password"
                                        class="input mono"
                                        type="password"
                                        value={current.form.folder_password.clone()}
                                        oninput={on_folder_password.clone()}
                                        autocomplete="off"
                                        spellcheck="false"
                                        placeholder={folder_password_placeholder}
                                    />
                                },
                            ) }
                        </section>

                        <section class="section">
                            <h2 class="section-title">{ "Azure 应用凭据" }</h2>
                            <p class="hint">
                                {
                                    "全部留空表示保持不变。改动 tenant / client_id / client_secret / 回调地址会使已保存的授权失效，保存后需要重新登录 Microsoft。"
                                }
                            </p>

                            <div class="grid">
                                { field(
                                    "tenant",
                                    "tenant",
                                    None,
                                    html! {
                                        <>
                                            <select
                                                id="tenant"
                                                name="tenant"
                                                class="input"
                                                value={tenant_value.to_string()}
                                                onchange={on_tenant_choice.clone()}
                                            >
                                                { tenant_options }
                                            </select>
                                            { custom_tenant }
                                        </>
                                    },
                                ) }

                                { field(
                                    "clientId",
                                    "client_id",
                                    None,
                                    html! {
                                        <input
                                            id="clientId"
                                            name="client_id"
                                            class="input mono"
                                            type="text"
                                            value={current.form.client_id.clone()}
                                            oninput={on_client_id.clone()}
                                            autocomplete="off"
                                            spellcheck="false"
                                        />
                                    },
                                ) }

                                { field(
                                    "clientSecret",
                                    "client_secret",
                                    Some(secret_hint.to_string()),
                                    html! {
                                        <input
                                            id="clientSecret"
                                            name="client_secret"
                                            class="input mono"
                                            type="password"
                                            value={current.form.client_secret.clone()}
                                            oninput={on_client_secret.clone()}
                                            autocomplete="off"
                                            spellcheck="false"
                                            placeholder={secret_placeholder.to_string()}
                                        />
                                    },
                                ) }

                                { field(
                                    "redirectUri",
                                    "回调地址",
                                    Some(redirect_hint),
                                    html! {
                                        <input
                                            id="redirectUri"
                                            name="redirect_uri"
                                            class="input mono"
                                            type="text"
                                            value={current.form.redirect_uri.clone()}
                                            oninput={on_redirect_uri.clone()}
                                            autocomplete="off"
                                            spellcheck="false"
                                            placeholder={derived_redirect_uri.clone()}
                                        />
                                    },
                                ) }
                            </div>
                        </section>

                        { confirm_block }
                        { reauth_block }
                        { error_block }
                        { saved_block }

                        <div class="actions">
                            <button class="submit" type="submit" disabled={*saving}>
                                { if *saving { "保存中…" } else { "保存设置" } }
                            </button>
                        </div>
                    </form>

                    { danger_block }
                </div>
            }
        }
    };

    html! {
        <main id="main-content" class={style.get_class_name().to_string()}>
            <div class="card">
                <h1 class="title">{ "管理员设置" }</h1>
                { unconnected_notice }
                { body }
            </div>
        </main>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::client::ApiError;
    use crate::api::settings::{CredentialField, SettingsForm, SettingsPayload};
    use crate::api::setup::TenantChoice;
    use crate::types::{Enrollment, SettingsView, StreamMode};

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

    fn stored() -> SettingsView {
        SettingsView {
            site_title: "我的网盘".to_string(),
            site_logo: String::new(),
            root_path: "/".into(),
            public_access: false,
            stream_mode: StreamMode::Redirect,
            tenant: "contoso.onmicrosoft.com".to_string(),
            client_id: "client-id".to_string(),
            has_client_secret: true,
            redirect_uri: "https://old.example/api/auth/callback".to_string(),
            protected_folders: Vec::new(),
            has_folder_password: false,
        }
    }

    fn ok_enrollment() -> Result<crate::api::client::OkResponse, ApiError> {
        Ok(crate::api::client::OkResponse { ok: true })
    }

    #[test]
    fn settings_grid_splits_by_the_card_container() {
        let css = admin_settings_style().get_style_str().to_string();
        assert!(
            css.contains("container-name: admin-card") && css.contains("@container admin-card"),
            "admin-card container query missing:\n{css}"
        );
        assert!(
            !css.contains("@media (min-width:"),
            "viewport breakpoint must be gone:\n{css}"
        );
    }

    #[test]
    fn loaded_from_view_keeps_view_form_and_tenant_atomic_and_blanks_secret() {
        let view = stored();
        let loaded = Loaded::from_view(view.clone());
        assert_eq!(loaded.view, view);
        // The form is the view minus the secret, which is never sent down.
        assert_eq!(
            loaded.form,
            crate::api::settings::settings_form_from_view(&view)
        );
        assert_eq!(loaded.form.client_secret, "");
        // A non-preset tenant lands on the custom text field.
        assert_eq!(loaded.tenant.choice, TenantChoice::Custom);
        assert_eq!(loaded.tenant.custom, "contoso.onmicrosoft.com");
        // Empty clientSecret means keep: no credential change, no submission.
        assert!(crate::api::settings::credential_changes(&loaded.form, &loaded.view).is_empty());
        assert_eq!(
            crate::api::settings::build_settings_payload(&loaded.form, &loaded.view),
            SettingsPayload::default()
        );
    }

    #[test]
    fn credential_labels_and_confirm_text_name_each_changed_field() {
        assert_eq!(credential_label(CredentialField::Tenant), "tenant");
        assert_eq!(credential_label(CredentialField::ClientId), "client_id");
        assert_eq!(
            credential_label(CredentialField::ClientSecret),
            "client_secret"
        );
        assert_eq!(credential_label(CredentialField::RedirectUri), "回调地址");
        assert_eq!(
            confirm_text(&[CredentialField::ClientId, CredentialField::RedirectUri]),
            "我确认：本次保存将修改 client_id、回调地址，已保存的微软授权会被清除，之后需要重新登录。"
        );
    }

    #[test]
    fn only_credential_edits_withdraw_the_confirmation_tick() {
        // Site fields and the public switch must not withdraw a tick the
        // credentials still need; a credential edit must.
        for field in [
            "siteTitle",
            "siteLogo",
            "publicAccess",
            "streamMode",
            "rootPath",
            "protectedFolders",
            "folderPassword",
        ] {
            assert!(!patch_resets_confirm(field), "{field} must keep the tick");
        }
        for field in ["tenant", "clientId", "clientSecret", "redirectUri"] {
            assert!(
                patch_resets_confirm(field),
                "{field} must withdraw the tick"
            );
        }
    }

    #[test]
    fn save_is_blocked_until_a_credential_change_is_confirmed() {
        assert_eq!(
            save_blocked(&[CredentialField::ClientSecret], false),
            Some(
                "本次保存会修改 Azure 凭据并清除已保存的授权，需要重新登录 Microsoft。请勾选下方确认框。"
            )
        );
        assert_eq!(save_blocked(&[CredentialField::ClientSecret], true), None);
        assert_eq!(save_blocked(&[], false), None);
        assert_eq!(save_blocked(&[], true), None);
    }

    #[test]
    fn save_outcome_refills_form_marks_saved_and_refreshes_on_success() {
        let mut next = stored();
        next.site_title = "新标题".to_string();
        next.client_id = "new-id".to_string();
        let outcome = save_outcome(&Ok(next.clone()), true);
        let loaded = outcome.loaded.expect("a successful save refills the form");
        assert_eq!(loaded.view, next);
        assert_eq!(loaded.form.site_title, "新标题");
        assert_eq!(
            loaded.form.client_secret, "",
            "the secret goes blank again after a save"
        );
        assert_eq!(outcome.error, "");
        assert!(outcome.saved);
        assert!(outcome.drop_token);
        assert!(outcome.refresh, "every save must await the shell refresh");

        // The ordinary title-only save drops nothing.
        let plain = save_outcome(&Ok(stored()), false);
        assert!(plain.saved);
        assert!(!plain.drop_token);
        assert!(plain.refresh);

        // A rejected body changes nothing: the typed form stays put.
        let failed = save_outcome(&Err(api_error("bad_request", "回调地址不合法", 400)), true);
        assert_eq!(failed.loaded, None);
        assert_eq!(failed.error, "回调地址不合法");
        assert!(!failed.saved);
        assert!(!failed.refresh);

        let silent = save_outcome(&Err(api_error("internal", "", 500)), false);
        assert_eq!(silent.error, "保存失败，请重试");
    }

    #[test]
    fn guarded_payload_refuses_an_unknown_mode_without_panicking() {
        // The infallible Task 3 signature panics on an unknown mode; the
        // settings form only ever holds values from its constrained select
        // (or `settings_form_from_view`), and this guard is the belt behind
        // that brace — it mirrors the old client's thrown-then-caught error.
        let mut form = SettingsForm::default();
        form.stream_mode = "transcode".to_string();
        assert_eq!(
            guarded_payload(&form, &stored()),
            Err("保存失败，请重试".to_string())
        );
        // A blank mode is an omission (keep), not an unknown mode.
        let blank = SettingsForm::default();
        assert!(guarded_payload(&blank, &stored()).is_ok());
        // A known mode diffs exactly as `build_settings_payload` does.
        let mut proxy = SettingsForm::default();
        proxy.stream_mode = "proxy".to_string();
        let payload = guarded_payload(&proxy, &stored()).expect("known mode builds");
        assert_eq!(payload.stream_mode.as_deref(), Some("proxy"));
    }

    #[test]
    fn load_error_shows_the_backend_message_or_the_read_failed_line() {
        assert_eq!(
            load_error_message(&api_error("unauthorized", "未登录", 401)),
            "未登录"
        );
        assert_eq!(
            load_error_message(&api_error("internal", "", 500)),
            "读取设置失败"
        );
    }

    #[test]
    fn connected_is_authorized_and_not_dropped_by_this_pages_save() {
        assert!(is_connected(true, false));
        assert!(!is_connected(true, true));
        assert!(!is_connected(false, false));
        assert!(!is_connected(false, true));
    }

    #[test]
    fn describe_reset_error_covers_in_progress_replayed_and_rate_limited() {
        let pending = api_error("enrollment_in_progress", "已有绑定进行中", 409);
        assert_eq!(
            describe_reset_error(&pending, "无法开始重置，请重试"),
            "已有一个待完成的重置记录（约 15 分钟内有效），这段时间内不能重新开始。扫描刚才那张二维码并确认新动态码即可完成；二维码已经关掉的话，等它过期后再来。"
        );
        let replayed = api_error("otp_replayed", "动态码错误", 401);
        assert_eq!(
            describe_reset_error(&replayed, "无法开始重置，请重试"),
            "这个动态码刚刚已经用过，等认证器显示下一个再试。"
        );
        let throttled = api_error("rate_limited", "", 429);
        assert_eq!(
            describe_reset_error(&throttled, "无法开始重置，请重试"),
            "尝试次数过多，请稍后再试。"
        );
        let throttled_spoken = api_error("rate_limited", "先歇会儿", 429);
        assert_eq!(
            describe_reset_error(&throttled_spoken, "无法开始重置，请重试"),
            "先歇会儿"
        );
        let spoken = api_error("unauthorized", "动态码不正确", 401);
        assert_eq!(
            describe_reset_error(&spoken, "无法开始重置，请重试"),
            "动态码不正确"
        );
        let silent = api_error("internal", "", 500);
        assert_eq!(
            describe_reset_error(&silent, "无法开始重置，请重试"),
            "无法开始重置，请重试"
        );
    }

    #[test]
    fn reset_code_validation_and_start_outcome_spend_the_current_code() {
        assert_eq!(validate_reset_code("123456"), Ok(()));
        assert_eq!(
            validate_reset_code("12345"),
            Err("请输入当前认证器上的 6 位动态码。".to_string())
        );

        let staged = reset_start_outcome(&Ok(enrollment("data:reset")));
        assert_eq!(staged.enrollment, Some(enrollment("data:reset")));
        assert_eq!(staged.error, "");
        assert!(staged.clear_code, "the spent current code must be cleared");

        let conflict = reset_start_outcome(&Err(api_error(
            "enrollment_in_progress",
            "已有绑定进行中",
            409,
        )));
        assert_eq!(conflict.enrollment, None);
        assert!(conflict.error.contains("已有一个待完成的重置记录"));
        assert!(!conflict.clear_code);
    }

    #[test]
    fn reset_confirm_keeps_the_qr_except_when_the_record_is_gone() {
        let current = enrollment("data:reset");
        let done = reset_confirm_outcome(&ok_enrollment(), &current);
        assert_eq!(done.enrollment, None);
        assert_eq!(done.error, "");
        assert!(done.done);
        assert!(done.refresh, "a committed reset must refresh the shell");

        let wrong = reset_confirm_outcome(
            &Err(api_error("unauthorized", "动态码不正确", 401)),
            &current,
        );
        assert_eq!(wrong.enrollment, Some(current.clone()));
        assert!(!wrong.done);
        assert!(!wrong.refresh);

        let expired = reset_confirm_outcome(
            &Err(api_error("enrollment_expired", "绑定已过期", 401)),
            &current,
        );
        assert_eq!(expired.enrollment, None);
        assert!(!expired.done);
    }
}
