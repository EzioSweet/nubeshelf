use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fmt::Write as _;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use actix_web::cookie::{time, Cookie, CookieBuilder, SameSite};
use actix_web::http::header;
use actix_web::{delete, get, post, put, web, HttpRequest, HttpResponse, ResponseError};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::RwLockReadGuard;

use crate::graph::{GraphError, Item, ItemKind, ListResult, REFRESH_TOKEN_KEY, TOO_LARGE};
use crate::store::{now_millis, Favorite, Progress, Recent, Settings, StreamMode};
use crate::util::{normalize_path, parent_dirs};
use crate::web::cookies::{
    hmac_sha256, sign_session, sign_unlock, verify_session, verify_unlock, COOKIE_TTL_SECS,
    SESSION_COOKIE, UNLOCK_COOKIE,
};
use crate::web::guard::filter_hidden;
use crate::web::stream::{
    content_disposition, download_name, fetch, inline_view, preview_view, proxy,
};
use crate::AppState;

const DEFAULT_TENANT: &str = "organizations";

#[derive(Debug)]
pub struct ApiError {
    status: actix_web::http::StatusCode,
    code: &'static str,
    message: String,
    /// Set only for `locked`, so the UI can address the directory that demands a password.
    locked_at: Option<String>,
}

impl ApiError {
    fn new(
        status: actix_web::http::StatusCode,
        code: &'static str,
        message: impl Into<String>,
    ) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            locked_at: None,
        }
    }

    /// 403 `locked`: the path is inside a directory whose `.password` has not been entered.
    ///
    /// The status keeps it distinguishable from a 401 (which the browser answers with the site
    /// password screen) while `lockedAt` names the exact directory to unlock.
    pub fn locked(locked_at: impl Into<String>) -> Self {
        Self {
            status: actix_web::http::StatusCode::FORBIDDEN,
            code: "locked",
            message: "该目录已加锁，请先解锁".to_string(),
            locked_at: Some(locked_at.into()),
        }
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(
            actix_web::http::StatusCode::UNAUTHORIZED,
            "unauthorized",
            message,
        )
    }

    /// 403 shares the `unauthorized` code: the credential is valid, the permission is not.
    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(
            actix_web::http::StatusCode::FORBIDDEN,
            "unauthorized",
            message,
        )
    }

    /// A malformed or incomplete request: the caller's fault, never a server fault.
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(
            actix_web::http::StatusCode::BAD_REQUEST,
            "bad_request",
            message,
        )
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(actix_web::http::StatusCode::NOT_FOUND, "not_found", message)
    }

    pub fn too_large(message: impl Into<String>) -> Self {
        Self::new(
            actix_web::http::StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            message,
        )
    }

    pub fn upstream(message: impl Into<String>) -> Self {
        Self::new(
            actix_web::http::StatusCode::BAD_GATEWAY,
            "upstream",
            message,
        )
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(
            actix_web::http::StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            message,
        )
    }

    /// 500 with the `reauthorize` code: the OneDrive credential is dead and only the user can renew it.
    ///
    /// Shares the 500 status with `internal` so the frontend never mistakes it for a lost site
    /// session, but carries its own code so a routine token expiry stays distinguishable from a
    /// server bug.
    pub fn reauthorize(message: impl Into<String>) -> Self {
        Self::new(
            actix_web::http::StatusCode::INTERNAL_SERVER_ERROR,
            "reauthorize",
            message,
        )
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl ResponseError for ApiError {
    fn status_code(&self) -> actix_web::http::StatusCode {
        self.status
    }

    fn error_response(&self) -> HttpResponse {
        let mut error = json!({ "code": self.code, "message": self.message });
        if let Some(locked_at) = self.locked_at.as_ref() {
            error["lockedAt"] = json!(locked_at);
        }
        HttpResponse::build(self.status).json(json!({ "error": error }))
    }
}

pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or_default()
}

/// Trusts `X-Forwarded-Proto` from a TLS-terminating proxy, else the scheme of the connection.
pub fn connection_is_https(req: &HttpRequest) -> bool {
    if let Some(value) = req.headers().get("x-forwarded-proto") {
        if let Ok(value) = value.to_str() {
            let first = value.split(',').next().unwrap_or_default().trim();
            return first.eq_ignore_ascii_case("https");
        }
    }
    req.connection_info().scheme().eq_ignore_ascii_case("https")
}

/// Builds a cookie with the flags every cookie in this app shares.
///
/// One place, because the flag set is a security decision and restating it is how a future change
/// (`Partitioned`, a different `SameSite`, a narrower path) gets applied to three of five copies.
/// All three cookie *types* — `session`, `unlocked`, `oauth_state` — are HttpOnly, `path=/`,
/// `SameSite=Lax`, and `Secure` exactly when the request arrived over https (directly, or through a
/// TLS-terminating proxy that sets `X-Forwarded-Proto`).
///
/// `max_age` of 0 is how a cookie is cleared, which is why the cleared variants pass it rather than
/// building their own.
fn cookie_builder(
    name: &'static str,
    value: String,
    req: &HttpRequest,
    max_age: i64,
) -> Cookie<'static> {
    CookieBuilder::new(name, value)
        .path("/")
        .http_only(true)
        .same_site(SameSite::Lax)
        .secure(connection_is_https(req))
        .max_age(time::Duration::seconds(max_age))
        .finish()
}

fn session_cookie(state: &AppState, req: &HttpRequest) -> Result<Cookie<'static>, ApiError> {
    Ok(cookie_builder(
        SESSION_COOKIE,
        sign_session(
            &state.secret,
            unix_now().saturating_add(COOKIE_TTL_SECS),
            session_version(state)?,
        ),
        req,
        COOKIE_TTL_SECS,
    ))
}

/// The admin session version every session cookie is minted with and checked against.
///
/// One reader for both halves on purpose: if signing and verifying disagreed about the current
/// version, every cookie would be rejected. `Ok(0)` is the legitimate "no version yet" case — a key
/// that has never been written — so a virgin instance still signs and accepts version-`0` sessions.
///
/// A key that exists but does not parse is an error, and both directions fail closed on it. Minting
/// would hand out a version-`0` cookie, and verifying would compare every cookie against `0`, so a
/// single corrupt byte would let any unexpired pre-bump cookie back in and defeat revocation.
fn session_version(state: &AppState) -> Result<u64, ApiError> {
    state
        .store
        .session_version()
        .map_err(|error| ApiError::internal(format!("读取会话版本失败：{error}")))
}

fn cleared_session_cookie(req: &HttpRequest) -> Cookie<'static> {
    cookie_builder(SESSION_COOKIE, String::new(), req, 0)
}

/// The signed `unlocked` cookie for `paths`, sharing the session cookie's lifetime and flags.
fn unlock_cookie(state: &AppState, req: &HttpRequest, paths: &[String]) -> Cookie<'static> {
    cookie_builder(
        UNLOCK_COOKIE,
        sign_unlock(
            &state.secret,
            unix_now().saturating_add(COOKIE_TTL_SECS),
            paths,
        ),
        req,
        COOKIE_TTL_SECS,
    )
}

/// A valid, unexpired `session` cookie signed with the current session secret and carrying the
/// current session version.
///
/// Fails closed when the stored version cannot be read: if we cannot say which version is current,
/// no cookie can match it, so every session is refused rather than silently compared against `0`.
fn session_cookie_valid(req: &HttpRequest, state: &AppState) -> bool {
    let ver = match session_version(state) {
        Ok(ver) => ver,
        Err(_) => return false,
    };
    req.cookie(SESSION_COOKIE)
        .and_then(|cookie| {
            verify_session(&state.secret, cookie.value(), unix_now(), ver).map(|_| ())
        })
        .is_some()
}

/// An empty site password opens the site; otherwise the signed `session` cookie must be valid.
pub fn session_ok(req: &HttpRequest, state: &AppState) -> bool {
    let settings: RwLockReadGuard<'_, Settings> = match state.settings.try_read() {
        Ok(settings) => settings,
        // A write is in flight: fail closed rather than read a half-applied password.
        Err(_) => return false,
    };
    settings.site_password.is_empty() || session_cookie_valid(req, state)
}

/// True only while the in-memory settings still carry no `clientId`, i.e. the install is virgin.
///
/// Fails closed: if a settings write is in flight we report "configured", so setup demands a
/// session rather than briefly reopening itself.
fn client_id_is_empty(state: &AppState) -> bool {
    match state.settings.try_read() {
        Ok(settings) => settings.client_id.trim().is_empty(),
        Err(_) => false,
    }
}

/// Setup is open while the instance is unconfigured (no `clientId` yet), and beyond that only to a
/// caller holding a valid session cookie.
///
/// `session_ok` cannot be reused directly here: it reports `true` for a passwordless site, which
/// would leave setup — and therefore the Azure credentials — open forever to anonymous callers. The
/// credential half is the right predicate once a `clientId` exists, so a configured-but-passwordless
/// instance is still closed to *setup* until its owner sets a site password (`PUT /api/settings`,
/// which has a wider gate on purpose — see `settings_writable`).
fn setup_is_open(req: &HttpRequest, state: &AppState) -> bool {
    client_id_is_empty(state) || session_cookie_valid(req, state)
}

/// The settings gate: `setup_is_open`, plus "the instance has no site password yet".
///
/// Rationale: a passwordless instance is open by documented design — `session_ok` already lets
/// anyone read the whole drive — so refusing configuration writes there buys nothing and costs
/// recoverability.
///
/// Without the extra arm the gate is a terminal lockout: `POST /api/login` answers 400 while
/// `site_password` is empty, so no session cookie can be minted, and an empty `sitePassword` means
/// "keep", so the password can never be added either. A configured-but-passwordless instance (the
/// state a pre-gate anonymous PUT left behind) would be permanently unreachable for
/// `PUT /api/settings` *and* `POST /api/setup`. The first write that sets a password closes the door
/// behind it, because `session_ok` then demands a session for everyone.
fn settings_writable(req: &HttpRequest, state: &AppState) -> bool {
    session_ok(req, state) || client_id_is_empty(state)
}

/// Compares two secrets through fixed-width HMACs, so the comparison itself is constant-time.
///
/// Both sides are first reduced to a 32-byte HMAC-SHA256 tag under the process session secret;
/// the loop below therefore always runs over exactly 32 bytes and its duration is independent of
/// *both* inputs' lengths (the only length-dependent work left is the HMAC itself, which hashes
/// each input without early exit). Equal tags mean equal messages up to HMAC collision resistance,
/// which is what makes this safe to use for password equality.
fn constant_time_eq(secret: &[u8], left: &str, right: &str) -> bool {
    let left = hmac_sha256(secret, left.as_bytes());
    let right = hmac_sha256(secret, right.as_bytes());
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

async fn settings_snapshot(state: &AppState) -> Settings {
    state.settings.read().await.clone()
}

/// The stream mode, read without cloning the rest of the settings (which carry the site password
/// and the Azure secret) on a path that runs once per media request.
async fn stream_mode(state: &AppState) -> StreamMode {
    state.settings.read().await.stream_mode
}

fn authorized(state: &AppState) -> Result<bool, ApiError> {
    state
        .store
        .get_str(REFRESH_TOKEN_KEY)
        .map(|token| token.is_some())
        .map_err(|error| ApiError::internal(format!("读取授权状态失败：{error}")))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Prefill {
    tenant: String,
    client_id: String,
    redirect_uri: String,
    has_client_secret: bool,
    site_title: String,
    site_logo: String,
    stream_mode: &'static str,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConfigResponse {
    site_title: String,
    site_logo: String,
    site_auth_required: bool,
    authorized: bool,
    setup_required: bool,
    prefill: Prefill,
}

#[get("/api/config")]
pub async fn config(state: web::Data<AppState>) -> Result<HttpResponse, ApiError> {
    let settings = settings_snapshot(&state).await;
    let authorized = authorized(&state)?;
    Ok(HttpResponse::Ok().json(ConfigResponse {
        site_title: settings.site_title.clone(),
        site_logo: settings.site_logo.clone(),
        site_auth_required: !settings.site_password.is_empty(),
        authorized,
        // "Needs setup" means *never configured*, which is the same predicate `setup_is_open` and
        // `settings_writable` already use — not "no refresh token". Spec §7.2 lists four landings and
        // calls `/setup` the 首次 wizard, reachable 仅 `setupRequired`; §6.3:158 then describes a
        // separate 授权引导页 for `authorized: false`. Keying this on `!authorized` collapsed the two:
        // the authorize page became unreachable, a configured-but-unauthorised owner was dumped into the
        // wizard (whose blank fields *clear* what is stored, unlike the settings panel), and the ⚙ panel
        // disappeared exactly when the credentials needed fixing. A token is a *later* fact than a
        // clientId, so `setup_required` must not depend on it.
        setup_required: client_id_is_empty(&state),
        prefill: Prefill {
            tenant: settings.tenant.clone(),
            client_id: settings.client_id.clone(),
            redirect_uri: settings.redirect_uri.clone(),
            has_client_secret: !settings.client_secret.is_empty(),
            site_title: settings.site_title.clone(),
            site_logo: settings.site_logo.clone(),
            stream_mode: settings.stream_mode.as_str(),
        },
    }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupBody {
    #[serde(default)]
    pub tenant: String,
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
    #[serde(default)]
    pub redirect_uri: String,
    #[serde(default)]
    pub site_title: String,
    #[serde(default)]
    pub site_password: String,
    #[serde(default)]
    pub site_logo: String,
    #[serde(default)]
    pub stream_mode: String,
}

#[post("/api/setup")]
pub async fn setup(
    req: HttpRequest,
    state: web::Data<AppState>,
    body: web::Json<SetupBody>,
) -> Result<HttpResponse, ApiError> {
    let body = body.into_inner();
    // Setup stays open only while the instance has never been configured (no stored `clientId`);
    // once one exists the caller must hold a valid session cookie, or a passwordless instance would
    // let anyone rewrite the Azure credentials.
    if !setup_is_open(&req, &state) {
        return Err(ApiError::forbidden("请先登录后再修改初始化设置"));
    }
    if body.client_id.trim().is_empty() {
        return Err(ApiError::bad_request("Client ID 不能为空"));
    }

    let stream_mode = StreamMode::parse(&body.stream_mode).unwrap_or(StreamMode::Redirect);
    // Same serialisation as `put_settings`: setup writes the whole struct, so it must not interleave
    // with a concurrent settings write.
    let _write_guard = state.settings_write.lock().await;
    // Neither secret is ever echoed back, so on a re-run both wizard fields are blank. Blank means
    // *keep* here, exactly as in `put_settings` — the two writes now share one rule. The alternative
    // (writing verbatim) made "open the wizard, change the title, save" wipe the Azure secret and,
    // worse, the site password, silently turning a protected instance world-readable; the UI ticks
    // that used to stand in for this rule are gone because the write itself is no longer destructive.
    let current = settings_snapshot(&state).await;
    let keep_if_empty = |stored: String, submitted: String| {
        if submitted.is_empty() {
            stored
        } else {
            submitted
        }
    };
    let settings = Settings {
        site_title: body.site_title,
        site_password: keep_if_empty(current.site_password.clone(), body.site_password),
        // Setup does not own the access flag; leave whatever the instance already had (on a fresh
        // install that is the default, public). Task 3 moves this write behind TOTP enrollment.
        public_access: current.public_access,
        stream_mode,
        site_logo: body.site_logo,
        tenant: if body.tenant.is_empty() {
            DEFAULT_TENANT.to_string()
        } else {
            body.tenant
        },
        client_id: body.client_id,
        client_secret: keep_if_empty(current.client_secret.clone(), body.client_secret),
        redirect_uri: body.redirect_uri,
    };
    // The session cookie is minted *before* the write: a corrupt session version must fail the
    // request outright, and it must not leave the settings applied with a 500 on top.
    let session = if settings.site_password.is_empty() {
        None
    } else {
        Some(session_cookie(&state, &req)?)
    };
    settings
        .save(&state.store)
        .map_err(|error| ApiError::internal(format!("保存设置失败：{error}")))?;
    *state.settings.write().await = settings.clone();
    state.tokens.update_settings(&settings);

    let mut response = HttpResponse::Ok();
    if let Some(cookie) = session {
        response.cookie(cookie);
    }
    Ok(response.json(json!({ "ok": true })))
}

#[derive(Debug, Deserialize)]
pub struct LoginBody {
    #[serde(default)]
    pub password: String,
}

#[post("/api/login")]
pub async fn login(
    req: HttpRequest,
    state: web::Data<AppState>,
    body: web::Json<LoginBody>,
) -> Result<HttpResponse, ApiError> {
    let settings = settings_snapshot(&state).await;
    if settings.site_password.is_empty() {
        return Err(ApiError::bad_request("站点未设置口令"));
    }
    if !constant_time_eq(&state.secret, &body.password, &settings.site_password) {
        return Err(ApiError::unauthorized("口令错误"));
    }
    Ok(HttpResponse::Ok()
        .cookie(session_cookie(&state, &req)?)
        .json(json!({ "ok": true })))
}

#[post("/api/logout")]
pub async fn logout(req: HttpRequest) -> Result<HttpResponse, ApiError> {
    Ok(HttpResponse::Ok()
        .cookie(cleared_session_cookie(&req))
        .json(json!({ "ok": true })))
}

/// The OAuth `state` echo cookie: short-lived, so an abandoned authorization cannot be replayed.
const OAUTH_STATE_COOKIE: &str = "oauth_state";
const OAUTH_STATE_TTL_SECS: i64 = 10 * 60;
const STATE_BYTES: usize = 32;
const CALLBACK_PATH: &str = "/api/auth/callback";
const FALLBACK_HOST: &str = "localhost";

/// A 32-byte random `state`, hex encoded (64 characters).
fn random_state() -> String {
    let bytes = rand::random::<[u8; STATE_BYTES]>();
    let mut state = String::with_capacity(STATE_BYTES * 2);
    for byte in bytes {
        let _ = write!(state, "{byte:02x}");
    }
    state
}

/// The callback address, identical for `/api/auth/start` and `/api/auth/callback`.
///
/// An explicit `Settings.redirect_uri` wins, because it is what the user registered in Azure and it
/// must not change with the host the browser happened to use. Otherwise it is derived from the
/// request: the scheme from `X-Forwarded-Proto` or the connection, the host from `Host`. Start and
/// callback must agree byte for byte — Microsoft rejects the code exchange otherwise — so both go
/// through this one function.
fn redirect_uri(req: &HttpRequest, settings: &Settings) -> String {
    if !settings.redirect_uri.is_empty() {
        return settings.redirect_uri.clone();
    }
    let scheme = if connection_is_https(req) {
        "https"
    } else {
        "http"
    };
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .unwrap_or(FALLBACK_HOST);
    format!("{scheme}://{host}{CALLBACK_PATH}")
}

fn oauth_state_cookie(req: &HttpRequest, state: &str) -> Cookie<'static> {
    cookie_builder(
        OAUTH_STATE_COOKIE,
        state.to_string(),
        req,
        OAUTH_STATE_TTL_SECS,
    )
}

fn cleared_oauth_state_cookie(req: &HttpRequest) -> Cookie<'static> {
    cookie_builder(OAUTH_STATE_COOKIE, String::new(), req, 0)
}

/// `GET /api/auth/start`: mints the `state`, remembers it in a cookie and points at Microsoft.
#[get("/api/auth/start")]
pub async fn auth_start(
    req: HttpRequest,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    if !session_ok(&req, &state) {
        return Err(ApiError::unauthorized("请先登录"));
    }
    let settings = settings_snapshot(&state).await;
    // `authorize_url` is synchronous and falls back to its own snapshot when the lock is busy; seed
    // that snapshot from the settings just read so the URL cannot be built from defaults mid-write.
    state.tokens.update_settings(&settings);
    let state_value = random_state();
    let location = state
        .tokens
        .authorize_url(&redirect_uri(&req, &settings), &state_value);
    let location = header::HeaderValue::from_str(&location)
        .map_err(|error| ApiError::internal(format!("授权地址无效：{error}")))?;
    Ok(HttpResponse::Found()
        .cookie(oauth_state_cookie(&req, &state_value))
        .insert_header((header::LOCATION, location))
        .finish())
}

#[derive(Debug, Deserialize)]
pub struct CallbackQuery {
    #[serde(default)]
    code: String,
    #[serde(default)]
    state: String,
}

/// `GET /api/auth/callback`: verifies the echoed `state`, trades the code for a refresh token.
#[get("/api/auth/callback")]
pub async fn auth_callback(
    req: HttpRequest,
    state: web::Data<AppState>,
    query: web::Query<CallbackQuery>,
) -> Result<HttpResponse, ApiError> {
    let expected = req
        .cookie(OAUTH_STATE_COOKIE)
        .map(|cookie| cookie.value().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::bad_request("缺少 OAuth state"))?;
    if query.state.is_empty() || !constant_time_eq(&state.secret, &query.state, &expected) {
        return Err(ApiError::bad_request("OAuth state 不匹配"));
    }
    if query.code.is_empty() {
        return Err(ApiError::bad_request("缺少授权码"));
    }
    let settings = settings_snapshot(&state).await;
    state
        .tokens
        .exchange_code(&query.code, &redirect_uri(&req, &settings))
        .await
        .map_err(|error| ApiError::upstream(format!("换取访问令牌失败：{error}")))?;
    Ok(HttpResponse::Found()
        .cookie(cleared_oauth_state_cookie(&req))
        .insert_header((header::LOCATION, "/"))
        .finish())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingsView {
    site_title: String,
    site_logo: String,
    site_auth_required: bool,
    stream_mode: &'static str,
    tenant: String,
    client_id: String,
    /// The secret itself is never serialized; this is the only trace of it on the wire.
    has_client_secret: bool,
    redirect_uri: String,
}

impl SettingsView {
    fn new(settings: &Settings) -> Self {
        Self {
            site_title: settings.site_title.clone(),
            site_logo: settings.site_logo.clone(),
            site_auth_required: !settings.site_password.is_empty(),
            stream_mode: settings.stream_mode.as_str(),
            tenant: settings.tenant.clone(),
            client_id: settings.client_id.clone(),
            has_client_secret: !settings.client_secret.is_empty(),
            redirect_uri: settings.redirect_uri.clone(),
        }
    }
}

#[get("/api/settings")]
pub async fn get_settings(
    req: HttpRequest,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    if !session_ok(&req, &state) {
        return Err(ApiError::unauthorized("请先登录"));
    }
    let settings = settings_snapshot(&state).await;
    Ok(HttpResponse::Ok().json(SettingsView::new(&settings)))
}

/// An explicit callback address must be something Microsoft can actually send an authorization code
/// back to: an absolute `https` URL with a host.
///
/// Without this an unusable `redirectUri` is stored verbatim and only surfaces much later — as a 500
/// from `/api/auth/start` (when the address cannot become a `Location`), or as Microsoft rejecting
/// the code exchange at the callback. An empty value is left to the caller: it means "derive the
/// address from the request", which `redirect_uri` handles.
fn validate_redirect_uri(value: &str) -> Result<(), ApiError> {
    let parsed = url::Url::parse(value)
        .map_err(|error| ApiError::bad_request(format!("redirectUri 不是合法地址：{error}")))?;
    if parsed.scheme() != "https" {
        return Err(ApiError::bad_request("redirectUri 必须是 https 地址"));
    }
    // Checked explicitly rather than trusting `url`'s normalization: a parsed URL with no host cannot
    // become a callback Microsoft would accept.
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err(ApiError::bad_request("redirectUri 缺少主机名"));
    }
    Ok(())
}

/// Every field is optional so a partial update never erases what it did not mention.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsBody {
    #[serde(default)]
    site_title: Option<String>,
    #[serde(default)]
    site_logo: Option<String>,
    #[serde(default)]
    site_password: Option<String>,
    #[serde(default)]
    stream_mode: Option<String>,
    #[serde(default)]
    tenant: Option<String>,
    #[serde(default)]
    client_id: Option<String>,
    #[serde(default)]
    client_secret: Option<String>,
    #[serde(default)]
    redirect_uri: Option<String>,
}

impl SettingsBody {
    /// The value to write, or `None` to keep the current one.
    ///
    /// Empty means "keep" for the two secrets: the settings panel renders both as blank inputs and
    /// must not wipe a stored credential by submitting the form untouched.
    fn keep_if_empty(value: Option<String>) -> Option<String> {
        value.filter(|value| !value.is_empty())
    }
}

#[put("/api/settings")]
pub async fn put_settings(
    req: HttpRequest,
    state: web::Data<AppState>,
    body: web::Json<SettingsBody>,
) -> Result<HttpResponse, ApiError> {
    // `session_ok` answers 401 for an anonymous caller on a password-protected instance, which is what
    // the UI turns into the password screen; `settings_writable` widens that to the states where no
    // session can exist in the first place (no password yet, or no `clientId` yet), so the gate can
    // never become a lockout. See `settings_writable` for why that is safe.
    if !settings_writable(&req, &state) {
        return Err(ApiError::unauthorized("请先登录"));
    }
    let body = body.into_inner();
    // Only the two secrets treat an empty value as "keep"; every other field is taken literally, so
    // an unrecognised or missing mode is the caller's mistake rather than a silent no-op.
    let stream_mode = match body.stream_mode.as_deref() {
        Some(mode) => Some(
            StreamMode::parse(mode)
                .ok_or_else(|| ApiError::bad_request("streamMode 只能是 redirect 或 proxy"))?,
        ),
        None => None,
    };
    if body
        .client_id
        .as_deref()
        .is_some_and(|client_id| client_id.trim().is_empty())
    {
        return Err(ApiError::bad_request("Client ID 不能为空"));
    }
    // Validated here, before anything is written, so a rejected body leaves the store untouched.
    if let Some(value) = body
        .redirect_uri
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        validate_redirect_uri(value)?;
    }

    // From here to the end of the handler the mutation is serialised: the snapshot below, the sled
    // writes, the refresh-token delete and the in-memory publish must all belong to one writer, or
    // two concurrent PUTs can each compute `credentials_changed` from a view the other has already
    // changed. See `AppState::settings_write`.
    let _write_guard = state.settings_write.lock().await;
    let current = settings_snapshot(&state).await;
    let mut settings = current.clone();
    if let Some(value) = body.site_title {
        settings.site_title = value;
    }
    if let Some(value) = body.site_logo {
        settings.site_logo = value;
    }
    if let Some(value) = SettingsBody::keep_if_empty(body.site_password) {
        settings.site_password = value;
    }
    if let Some(mode) = stream_mode {
        settings.stream_mode = mode;
    }
    if let Some(value) = SettingsBody::keep_if_empty(body.tenant) {
        // An empty tenant would make the authorize endpoint `{base}//oauth2/v2.0/authorize`, which no
        // tenant addresses, so an empty value keeps the current one — exactly as setup defaults it.
        settings.tenant = value;
    }
    if let Some(value) = body.client_id {
        settings.client_id = value;
    }
    if let Some(value) = SettingsBody::keep_if_empty(body.client_secret) {
        settings.client_secret = value;
    }
    if let Some(value) = body.redirect_uri {
        // An empty value is meaningful here: it means "derive the callback address from the request"
        // (`redirect_uri`), the same way setup's prefill treats it.
        settings.redirect_uri = value;
    }

    // The stored refresh token belongs to the Azure registration it was granted under; changing any
    // of these four fields makes it unusable, so it is dropped and the user is sent through
    // authorization again rather than being left with a token Microsoft will reject.
    let credentials_changed = settings.tenant != current.tenant
        || settings.client_id != current.client_id
        || settings.client_secret != current.client_secret
        || settings.redirect_uri != current.redirect_uri;

    // Ordering is the whole consistency story here, because sled offers no transaction across these
    // keys. The refresh token is dropped *first*: deleting a token twice is harmless, and an orphaned
    // delete with unchanged settings is benign (the user merely authorizes again). If that delete
    // fails, nothing else has been written, so the store still matches `state.settings`. A failure of
    // `save` after it leaves the token gone but the settings unchanged — also consistent, since the
    // in-memory state and the token are both still the old ones' counterpart. What can never happen
    // is the reverse order's outcome: new credentials stored while the old registration's token
    // survives.
    if credentials_changed {
        state
            .store
            .del(REFRESH_TOKEN_KEY)
            .map_err(|error| ApiError::internal(format!("清除授权状态失败：{error}")))?;
    }
    settings
        .save(&state.store)
        .map_err(|error| ApiError::internal(format!("保存设置失败：{error}")))?;
    // Reached only when sled accepted the new settings, so the two views are updated together.
    *state.settings.write().await = settings.clone();
    state.tokens.update_settings(&settings);

    Ok(HttpResponse::Ok().json(SettingsView::new(&settings)))
}

/// A `.password` file longer than this is treated as an upstream failure, not as a password.
const PASSWORD_FILE_LIMIT: usize = 4096;

#[derive(Debug, Deserialize)]
pub struct UnlockBody {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub password: String,
}

/// How many directories the `unlocked` cookie may name at once.
///
/// The list is otherwise unbounded: one entry per locked directory the visitor unlocks, and every
/// successful unlock slides the whole list to a fresh 7 days (`unlock_cookie`). Past the browser's
/// ~4 KB cookie ceiling the cookie is silently dropped and *every* lock in the tree reappears at
/// once, which reads as a lock bug rather than a size bug. 64 paths is a few hundred bytes signed.
pub const UNLOCK_LIST_LIMIT: usize = 64;

/// The `unlocked` cookie path list, extended by `path`, deduplicated, and bounded to
/// [`UNLOCK_LIST_LIMIT`] entries by dropping the least recently unlocked.
///
/// Order is recency: oldest first, newest last. Re-unlocking a directory moves it to the end, so
/// eviction from the front drops what was unlocked longest ago. The guard compares the list as a
/// set, so the order is only ever the eviction policy.
fn merged_unlocks(existing: Vec<String>, path: &str) -> Vec<String> {
    let mut paths: Vec<String> = existing
        .into_iter()
        // `path` is appended below, so drop any earlier copy: re-unlocking refreshes its recency
        // rather than duplicating the entry.
        .filter(|entry| entry != path)
        .collect();
    paths.push(path.to_string());
    if paths.len() > UNLOCK_LIST_LIMIT {
        paths.drain(0..paths.len() - UNLOCK_LIST_LIMIT);
    }
    paths
}

/// `POST /api/unlock`: verifies the `.password` of the nearest locked ancestor of `path`.
///
/// The target directory is always resolved server-side (`nearest_lock`), so a caller cannot unlock
/// a directory that carries no password, and unlocking a child never opens a locked parent.
#[post("/api/unlock")]
pub async fn unlock(
    req: HttpRequest,
    state: web::Data<AppState>,
    body: web::Json<UnlockBody>,
) -> Result<HttpResponse, ApiError> {
    if !session_ok(&req, &state) {
        return Err(ApiError::unauthorized("请先登录"));
    }
    let path = normalize_path(&body.path)
        .map_err(|error| ApiError::bad_request(format!("路径无效：{error}")))?;

    let Some(locked) = state.guard.nearest_lock(&path).await.map_err(graph_error)? else {
        return Err(ApiError::not_found("该目录没有设置密码"));
    };

    let password_file = if locked == "/" {
        "/.password".to_string()
    } else {
        format!("{locked}/.password")
    };
    let content = state
        .graph
        .fetch_content(&password_file, PASSWORD_FILE_LIMIT)
        .await
        // A locked probe followed by a vanished `.password` means the directory no longer has a
        // lock; reporting "资源不存在" would name the wrong cause. An oversized lock file arrives as
        // the shared `too_large` upstream marker, which must be turned into copy before it reaches a
        // person — otherwise the internal sentinel shows up as `上游请求失败：too_large`. Other Graph
        // failures keep the shared mapping.
        .map_err(|error| match error {
            GraphError::NotFound => ApiError::not_found("该目录没有设置密码"),
            GraphError::Upstream(detail) if detail == TOO_LARGE => {
                ApiError::upstream("口令文件过大，无法读取")
            }
            other => graph_error(other),
        })?;
    // Both malformed-file cases below are data faults, not credential faults: they must answer 502,
    // so the user can tell "the lock file is broken" apart from "I typed the wrong password".
    let Ok(expected) = std::str::from_utf8(&content) else {
        return Err(ApiError::upstream("口令文件编码无效"));
    };
    // An empty (or newlines-only) file must never be satisfiable: `UnlockBody.password` defaults to
    // `""`, so an empty expectation would let anyone in with no password at all.
    let expected = expected.trim_end_matches(['\r', '\n']);
    if expected.is_empty() {
        return Err(ApiError::upstream("口令文件为空"));
    }
    if !constant_time_eq(&state.secret, &body.password, expected) {
        return Err(ApiError::forbidden("密码错误"));
    }

    let paths = merged_unlocks(unlocked_paths(&req, &state), &locked);
    Ok(HttpResponse::Ok()
        .cookie(unlock_cookie(&state, &req, &paths))
        .json(json!({ "path": locked })))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MeResponse {
    authenticated: bool,
    site_auth_required: bool,
}

#[get("/api/me")]
pub async fn me(req: HttpRequest, state: web::Data<AppState>) -> Result<HttpResponse, ApiError> {
    let settings = settings_snapshot(&state).await;
    Ok(HttpResponse::Ok().json(MeResponse {
        authenticated: session_ok(&req, &state),
        site_auth_required: !settings.site_password.is_empty(),
    }))
}

/// Maps a Graph failure onto the shared envelope. Shared by every Graph-backed handler.
///
/// - `NotFound` → 404 `not_found`: the item or directory is gone.
/// - `Unauthorized` → 500 `reauthorize`: the refresh token was rejected; the UI must ask for a new
///   authorization. Never a 401 — the browser treats 401 as "the site session is gone" and bounces
///   to the site-password screen, which cannot fix a dead refresh token.
/// - `NotConfigured` → 502 `upstream`: no OneDrive authorization has been stored yet.
/// - `Upstream(detail)` → 502 `upstream`: Graph answered with an error; `detail` is passed through.
pub(crate) fn graph_error(error: GraphError) -> ApiError {
    match error {
        GraphError::NotFound => ApiError::not_found("资源不存在"),
        GraphError::Unauthorized => ApiError::reauthorize("OneDrive 授权已失效，请重新授权"),
        GraphError::NotConfigured => ApiError::upstream("OneDrive 尚未授权"),
        GraphError::Upstream(detail) => ApiError::upstream(format!("上游请求失败：{detail}")),
    }
}

/// The `progress` field of a media item: how far into the file playback had reached.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProgressDto {
    position_ms: u64,
    duration_ms: u64,
}

impl From<Progress> for ProgressDto {
    fn from(progress: Progress) -> Self {
        Self {
            position_ms: progress.position_ms,
            duration_ms: progress.duration_ms,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ListItem {
    id: String,
    name: String,
    kind: ItemKind,
    size: Option<u64>,
    modified: Option<String>,
    /// Only ever set for image/video/audio: a folder or an ordinary file has no playback position.
    progress: Option<ProgressDto>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ListResponse {
    path: String,
    locked: bool,
    locked_at: Option<String>,
    truncated: bool,
    items: Vec<ListItem>,
}

impl ListResponse {
    fn locked(path: String, locked_at: String) -> Self {
        Self {
            path,
            locked: true,
            locked_at: Some(locked_at),
            truncated: false,
            items: Vec::new(),
        }
    }

    /// Builds the wire view of one page, resolving the playback progress of its media items in a
    /// single store call.
    fn listed(
        path: String,
        result: &ListResult,
        store: &crate::store::Store,
    ) -> Result<Self, ApiError> {
        let items = filter_hidden(result.items.clone());
        let progress = page_progress(store, &items)?;
        Ok(Self {
            path,
            locked: false,
            locked_at: None,
            truncated: result.truncated,
            items: items
                .into_iter()
                .map(|item| {
                    let item_progress = if is_media(item.kind) {
                        progress.get(&item.id).copied().map(ProgressDto::from)
                    } else {
                        None
                    };
                    ListItem {
                        id: item.id,
                        name: item.name,
                        kind: item.kind,
                        size: item.size,
                        modified: item.modified,
                        progress: item_progress,
                    }
                })
                .collect(),
        })
    }
}

/// The kinds that can carry a playback position; the rest always report `progress: null`.
fn is_media(kind: ItemKind) -> bool {
    matches!(kind, ItemKind::Image | ItemKind::Video | ItemKind::Audio)
}

/// The progress rows for one page of items, read only for the media entries actually shown.
///
/// Folders and plain files are filtered out *before* the lookup, so a directory of 500 documents
/// costs zero sled reads and a page of media costs one point read per item — never a scan.
fn page_progress(
    store: &crate::store::Store,
    items: &[Item],
) -> Result<HashMap<String, Progress>, ApiError> {
    let ids: Vec<String> = items
        .iter()
        .filter(|item| is_media(item.kind))
        .map(|item| item.id.clone())
        .collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    store
        .list_progress(&ids)
        .map_err(|error| ApiError::internal(format!("读取播放进度失败：{error}")))
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    path: String,
}

/// The `unlocked` cookie's paths, or an empty list for any missing/invalid/expired cookie.
fn unlocked_paths(req: &HttpRequest, state: &AppState) -> Vec<String> {
    req.cookie(UNLOCK_COOKIE)
        .and_then(|cookie| verify_unlock(&state.secret, cookie.value(), unix_now()))
        .map(|payload| payload.paths)
        .unwrap_or_default()
}

#[get("/api/list")]
pub async fn list(
    req: HttpRequest,
    state: web::Data<AppState>,
    query: web::Query<ListQuery>,
) -> Result<HttpResponse, ApiError> {
    if !session_ok(&req, &state) {
        return Err(ApiError::unauthorized("请先登录"));
    }
    let raw = if query.path.is_empty() {
        "/"
    } else {
        &query.path
    };
    let path =
        normalize_path(raw).map_err(|error| ApiError::bad_request(format!("路径无效：{error}")))?;

    // The lock check comes first and its failure is never swallowed: a probe error must not let an
    // unfiltered listing through, and a locked directory must not be served from the list cache.
    let unlocked = unlocked_paths(&req, &state);
    if let Some(locked_at) = state
        .guard
        .locked_at(&path, &unlocked)
        .await
        .map_err(graph_error)?
    {
        return Ok(HttpResponse::Ok().json(ListResponse::locked(path, locked_at)));
    }

    let result = match state.caches.lists.get(&path).await {
        Some(cached) => cached,
        None => {
            let fetched = state
                .graph
                .list_children(&path)
                .await
                .map_err(graph_error)?;
            let fetched = Arc::new(fetched);
            state
                .caches
                .lists
                .insert(path.clone(), Arc::clone(&fetched))
                .await;
            fetched
        }
    };
    Ok(HttpResponse::Ok().json(ListResponse::listed(path, &result, &state.store)?))
}

/// The path of a single file, resolved for every content endpoint.
///
/// The order is fixed and security-relevant: session, then normalization, then the lock check.
/// The lock walk runs before any Graph content call and its error is propagated — a failed probe
/// must never be read as "unlocked".
async fn file_path(
    req: &HttpRequest,
    state: &AppState,
    query_path: &str,
) -> Result<String, ApiError> {
    if !session_ok(req, state) {
        return Err(ApiError::unauthorized("请先登录"));
    }
    let requested = if query_path.is_empty() {
        "/"
    } else {
        query_path
    };
    let path = normalize_path(requested)
        .map_err(|error| ApiError::bad_request(format!("路径无效：{error}")))?;

    let unlocked = unlocked_paths(req, state);
    if let Some(locked_at) = state
        .guard
        .locked_at(&path, &unlocked)
        .await
        .map_err(graph_error)?
    {
        return Err(ApiError::locked(locked_at));
    }
    Ok(path)
}

/// The presigned download URL of `path`, cached for 45 minutes as the CDN URLs stay valid for
/// about an hour. Concurrent callers share one Graph request.
async fn download_url(state: &AppState, path: &str) -> Result<String, ApiError> {
    state
        .caches
        .urls
        .try_get_with(path.to_string(), state.graph.download_url(path))
        .await
        .map_err(|error| graph_error((*error).clone()))
}

/// The client's `Range` value, verbatim, or `None` when absent or not ASCII.
///
/// It is forwarded as-is: rewriting byte ranges would break players that rely on open-ended or
/// suffix forms, and the CDN is the only party that can decide what a range means.
fn request_range(req: &HttpRequest) -> Option<String> {
    req.headers()
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
}

/// 302 to an upstream-supplied URL.
///
/// The URL is re-serialized from its parsed form before it becomes a header: `Url` normalizes away
/// tabs, CR and LF, so a hostile Graph answer can neither split the header nor point the browser at
/// a scheme we did not intend (`javascript:`, `data:`).
fn redirect_to(url: &str) -> Result<HttpResponse, ApiError> {
    let parsed = url::Url::parse(url)
        .map_err(|error| ApiError::upstream(format!("上游返回的地址无效：{error}")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(ApiError::upstream("上游返回的地址协议不受支持"));
    }
    Ok(HttpResponse::Found()
        .insert_header((header::LOCATION, parsed.as_str()))
        .finish())
}

#[derive(Debug, Deserialize)]
pub struct StreamQuery {
    #[serde(default)]
    path: String,
    /// `download=1` forces the proxy path; see `wants_download`.
    #[serde(default)]
    download: Option<String>,
}

/// `download=1` (or the bare/`true` spelling) asks for a saved file rather than playback.
///
/// A download is always proxied, even in redirect mode: the presigned URL's own
/// `Content-Disposition` is not ours to set, and the browser would otherwise save a meaningless
/// name.
fn wants_download(query: &StreamQuery) -> bool {
    query
        .download
        .as_deref()
        .is_some_and(|value| matches!(value, "" | "1" | "true"))
}

/// `GET /api/stream`: playback via redirect or proxy, or a forced download.
///
/// The proxied, non-download case is inline at the app's own origin, so it is hardened exactly like
/// a preview: a scriptable type (by extension or by the CDN's own declaration) is downgraded to
/// `text/plain` and sandboxed. A download is an attachment and stays untouched.
#[get("/api/stream")]
pub async fn stream_file(
    req: HttpRequest,
    state: web::Data<AppState>,
    query: web::Query<StreamQuery>,
) -> Result<HttpResponse, ApiError> {
    let path = file_path(&req, &state, &query.path).await?;
    let url = download_url(&state, &path).await?;
    let download = wants_download(&query);

    if !download && stream_mode(&state).await == StreamMode::Redirect {
        return redirect_to(&url);
    }

    let range = request_range(&req);
    let upstream = fetch(&state.stream_http, &url, range.as_deref()).await?;
    if download {
        // The saved name comes from the raw query path: `path` is normalized (lowercased), so using
        // it here would rename `MyVideo.MP4` to `myvideo.mp4`. An attachment is never rendered, so
        // the CDN's own type is left alone and no policy is attached.
        let disposition = content_disposition("attachment", download_name(&query.path, &path));
        return Ok(proxy(upstream, Some(&disposition), None, None));
    }
    // Playback is inline from the app's own origin just like a preview, so a scriptable type would
    // render attacker markup at our origin. The same classifier as `preview_mime` decides.
    let view = inline_view(&path, &upstream);
    Ok(proxy(
        upstream,
        None,
        view.content_type.as_deref(),
        view.csp,
    ))
}

#[derive(Debug, Deserialize)]
pub struct PathQuery {
    #[serde(default)]
    path: String,
}

/// `GET /api/preview`: inline rendering, always proxied, typed by extension and locked down.
///
/// Redirect mode is not an option here: Microsoft decides the headers of a redirect, and a browser
/// shown `application/octet-stream` cannot render a PDF inline.
///
/// Because the bytes are served inline from the app's own origin, the type is the *preview* type —
/// markup and script are downgraded to `text/plain` — and every response carries a CSP, so a hostile
/// `.html`/`.svg`/`.xml` file cannot run same-origin script with the viewer's session.
#[get("/api/preview")]
pub async fn preview_file(
    req: HttpRequest,
    state: web::Data<AppState>,
    query: web::Query<PathQuery>,
) -> Result<HttpResponse, ApiError> {
    let path = file_path(&req, &state, &query.path).await?;
    let url = download_url(&state, &path).await?;
    let disposition = content_disposition("inline", download_name(&query.path, &path));
    // One extension lookup for both the type and the policy; they are decided from the same suffix.
    let (content_type, csp) = preview_view(&path);

    let range = request_range(&req);
    let upstream = fetch(&state.stream_http, &url, range.as_deref()).await?;
    Ok(proxy(
        upstream,
        Some(&disposition),
        Some(&content_type),
        // Only a downgraded document gets `sandbox`; a PDF keeps the policy without it, since
        // browsers implement the sandbox by disallowing plugin content and would stop rendering.
        Some(csp),
    ))
}

/// Text previews stop here; a larger file is refused rather than buffered.
const RAW_LIMIT: usize = 1024 * 1024;

/// `GET /api/raw`: the file body as UTF-8 text, at most 1 MiB.
///
/// The declared type follows what the bytes actually are. The frontend routes anything it does not
/// recognise to the text viewer, so a binary file can reach here, and promising `charset=utf-8` for a
/// PNG is a claim the response cannot keep. `X-Content-Type-Options: nosniff` is set on every answer,
/// matching the proxy path — without it a browser could sniff a body we deliberately typed loosely.
#[get("/api/raw")]
pub async fn raw_text(
    req: HttpRequest,
    state: web::Data<AppState>,
    query: web::Query<PathQuery>,
) -> Result<HttpResponse, ApiError> {
    let path = file_path(&req, &state, &query.path).await?;
    let content = state
        .graph
        .fetch_content(&path, RAW_LIMIT)
        .await
        // The drive answered; the file is just too big to preview, which is a 413 and not a 502.
        .map_err(|error| match error {
            GraphError::Upstream(detail) if detail == TOO_LARGE => {
                ApiError::too_large("文件超过 1 MiB，无法在线预览")
            }
            other => graph_error(other),
        })?;
    let content_type = if std::str::from_utf8(&content).is_ok() {
        "text/plain; charset=utf-8"
    } else {
        "application/octet-stream"
    };
    Ok(HttpResponse::Ok()
        .insert_header((header::CONTENT_TYPE, content_type))
        .insert_header((header::X_CONTENT_TYPE_OPTIONS, "nosniff"))
        .body(content))
}

/// `GET /api/thumb`: a redirect to the presigned thumbnail, cached for 30 minutes.
#[get("/api/thumb")]
pub async fn thumb_url(
    req: HttpRequest,
    state: web::Data<AppState>,
    query: web::Query<PathQuery>,
) -> Result<HttpResponse, ApiError> {
    let path = file_path(&req, &state, &query.path).await?;
    let url = state
        .caches
        .thumbs
        .try_get_with(path.clone(), state.graph.thumbnail_url(&path))
        .await
        .map_err(|error| graph_error((*error).clone()))?;
    match url {
        Some(url) => redirect_to(&url),
        None => Err(ApiError::not_found("该文件没有缩略图")),
    }
}

/// A non-empty item id, or the shared 400 envelope: every state endpoint is keyed by it.
fn required_item_id(item_id: &str) -> Result<&str, ApiError> {
    if item_id.is_empty() {
        return Err(ApiError::bad_request("itemId 不能为空"));
    }
    Ok(item_id)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressBody {
    #[serde(default)]
    item_id: String,
    #[serde(default)]
    position_ms: u64,
    #[serde(default)]
    duration_ms: u64,
}

/// `PUT /api/progress`: a position at or past the end means the file was watched to completion, so
/// the record is dropped rather than stored. A zero duration carries no such signal (a live stream)
/// and must not erase a position.
#[put("/api/progress")]
pub async fn put_progress(
    req: HttpRequest,
    state: web::Data<AppState>,
    body: web::Json<ProgressBody>,
) -> Result<HttpResponse, ApiError> {
    if !session_ok(&req, &state) {
        return Err(ApiError::unauthorized("请先登录"));
    }
    let body = body.into_inner();
    let item_id = required_item_id(&body.item_id)?;
    if body.duration_ms > 0 && body.position_ms >= body.duration_ms {
        state
            .store
            .del_progress(item_id)
            .map_err(|error| ApiError::internal(format!("清除播放进度失败：{error}")))?;
    } else {
        state
            .store
            .set_progress(item_id, body.position_ms, body.duration_ms)
            .map_err(|error| ApiError::internal(format!("保存播放进度失败：{error}")))?;
    }
    Ok(HttpResponse::Ok().json(json!({ "ok": true })))
}

/// The directories whose lock decides whether a saved row may name its file.
///
/// Favorites and recent rows are snapshots (spec §6.8): name and path were captured when the row was
/// written, so a folder locked *after* that would otherwise keep naming its contents to whoever holds
/// the site session. Spec §10 requires an ancestor lock to intercept 全部读端点, so each row's parent
/// directory gets the same check a listing gets, and a row whose directory is locked is redacted.
///
/// Redacted rather than dropped: the row is still a pointer, and the panel that shows it can navigate to
/// the directory and answer the lock there. One probe per distinct parent (the guard caches probes for
/// five minutes), and a path that cannot be normalised fails closed — an unprovable directory is a locked
/// one.
async fn locked_row_dirs(
    state: &AppState,
    unlocked: &[String],
    paths: &[String],
) -> Result<HashSet<String>, ApiError> {
    let mut locked = HashSet::new();
    // Parent → the stored paths that sit in it, so one probe answers every row in the same folder.
    let mut by_parent: HashMap<String, Vec<String>> = HashMap::new();
    for path in paths {
        if path.is_empty() {
            // Nothing was stored, so nothing can leak.
            continue;
        }
        match normalize_path(path) {
            Ok(normalized) => {
                let parent = parent_dirs(&normalized)
                    .pop()
                    .unwrap_or_else(|| "/".to_string());
                by_parent.entry(parent).or_default().push(path.clone());
            }
            Err(_) => {
                locked.insert(path.clone());
            }
        }
    }
    for (parent, rows) in by_parent {
        if state
            .guard
            .locked_at(&parent, unlocked)
            .await
            .map_err(graph_error)?
            .is_some()
        {
            locked.extend(rows);
        }
    }
    Ok(locked)
}

/// What the two saved-row wire types have in common, so the lock redaction is written once.
trait SavedRow {
    /// The stored path, i.e. the key the lock probe was resolved against.
    fn stored_path(&self) -> &str;
    /// Blanks the fields that name the file; the id and the date stay, so the row is still a pointer
    /// the panel can navigate with (which is what answers the lock).
    fn hide(&mut self);
}

fn hide_locked<T: SavedRow>(rows: &mut [T], locked: &HashSet<String>) {
    for row in rows {
        if locked.contains(row.stored_path()) {
            row.hide();
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct FavoriteDto {
    item_id: String,
    name: String,
    path: String,
    kind: String,
    added_at: i64,
}

impl SavedRow for FavoriteDto {
    fn stored_path(&self) -> &str {
        &self.path
    }

    fn hide(&mut self) {
        self.name.clear();
        self.path.clear();
    }
}

impl From<Favorite> for FavoriteDto {
    fn from(favorite: Favorite) -> Self {
        Self {
            item_id: favorite.item_id,
            name: favorite.name,
            path: favorite.path,
            kind: favorite.kind,
            added_at: favorite.added_at,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RecentDto {
    item_id: String,
    name: String,
    path: String,
    kind: String,
    opened_at: i64,
}

impl SavedRow for RecentDto {
    fn stored_path(&self) -> &str {
        &self.path
    }

    fn hide(&mut self) {
        self.name.clear();
        self.path.clear();
    }
}

impl From<Recent> for RecentDto {
    fn from(recent: Recent) -> Self {
        Self {
            item_id: recent.item_id,
            name: recent.name,
            path: recent.path,
            kind: recent.kind,
            opened_at: recent.opened_at,
        }
    }
}

/// The body both `POST /api/favorites` and `POST /api/recent` accept.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemBody {
    #[serde(default)]
    item_id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    kind: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemQuery {
    #[serde(default)]
    item_id: String,
}

#[get("/api/favorites")]
pub async fn list_favorites(
    req: HttpRequest,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    if !session_ok(&req, &state) {
        return Err(ApiError::unauthorized("请先登录"));
    }
    let favorites = state
        .store
        .list_favorites()
        .map_err(|error| ApiError::internal(format!("读取收藏失败：{error}")))?;
    let mut rows: Vec<FavoriteDto> = favorites.into_iter().map(FavoriteDto::from).collect();
    let locked = locked_row_dirs(
        &state,
        &unlocked_paths(&req, &state),
        &rows.iter().map(|row| row.path.clone()).collect::<Vec<_>>(),
    )
    .await?;
    hide_locked(&mut rows, &locked);
    Ok(HttpResponse::Ok().json(rows))
}

/// Idempotent: re-adding an existing favorite only refreshes the snapshot, and the store keeps the
/// original `addedAt` so the panel does not reorder.
#[post("/api/favorites")]
pub async fn add_favorite(
    req: HttpRequest,
    state: web::Data<AppState>,
    body: web::Json<ItemBody>,
) -> Result<HttpResponse, ApiError> {
    if !session_ok(&req, &state) {
        return Err(ApiError::unauthorized("请先登录"));
    }
    let body = body.into_inner();
    let item_id = required_item_id(&body.item_id)?;
    state
        .store
        .add_favorite(Favorite {
            item_id: item_id.to_string(),
            name: body.name,
            path: body.path,
            kind: body.kind,
            added_at: now_millis(),
        })
        .map_err(|error| ApiError::internal(format!("保存收藏失败：{error}")))?;
    Ok(HttpResponse::Ok().json(json!({ "ok": true })))
}

#[delete("/api/favorites")]
pub async fn remove_favorite(
    req: HttpRequest,
    state: web::Data<AppState>,
    query: web::Query<ItemQuery>,
) -> Result<HttpResponse, ApiError> {
    if !session_ok(&req, &state) {
        return Err(ApiError::unauthorized("请先登录"));
    }
    let item_id = required_item_id(&query.item_id)?;
    state
        .store
        .remove_favorite(item_id)
        .map_err(|error| ApiError::internal(format!("删除收藏失败：{error}")))?;
    Ok(HttpResponse::Ok().json(json!({ "ok": true })))
}

#[get("/api/recent")]
pub async fn list_recent(
    req: HttpRequest,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    if !session_ok(&req, &state) {
        return Err(ApiError::unauthorized("请先登录"));
    }
    let recents = state
        .store
        .list_recent()
        .map_err(|error| ApiError::internal(format!("读取最近访问失败：{error}")))?;
    let mut rows: Vec<RecentDto> = recents.into_iter().map(RecentDto::from).collect();
    let locked = locked_row_dirs(
        &state,
        &unlocked_paths(&req, &state),
        &rows.iter().map(|row| row.path.clone()).collect::<Vec<_>>(),
    )
    .await?;
    hide_locked(&mut rows, &locked);
    Ok(HttpResponse::Ok().json(rows))
}

/// Upserts on the item id, so revisiting a file moves its single entry to the top instead of
/// growing the list; the store trims to the 200 newest.
#[post("/api/recent")]
pub async fn add_recent(
    req: HttpRequest,
    state: web::Data<AppState>,
    body: web::Json<ItemBody>,
) -> Result<HttpResponse, ApiError> {
    if !session_ok(&req, &state) {
        return Err(ApiError::unauthorized("请先登录"));
    }
    let body = body.into_inner();
    let item_id = required_item_id(&body.item_id)?;
    let recent = Recent {
        item_id: item_id.to_string(),
        name: body.name,
        path: body.path,
        kind: body.kind,
        opened_at: now_millis(),
    };
    state
        .store
        .touch_recent(recent.clone())
        .map_err(|error| ApiError::internal(format!("保存最近访问失败：{error}")))?;
    Ok(HttpResponse::Ok().json(RecentDto::from(recent)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::OAuthEndpoints;

    const SECRET: &[u8] = b"session-secret";

    /// A live app state over an empty data dir, so the store-backed session helpers can be driven
    /// without a mock Graph server (nothing here touches the network).
    fn state_in(dir: &std::path::Path) -> web::Data<AppState> {
        web::Data::new(
            crate::build_app_state_with(
                dir,
                OAuthEndpoints {
                    base: "http://127.0.0.1:1".to_string(),
                },
                "http://127.0.0.1:1/v1.0".to_string(),
                100,
            )
            .expect("build app state"),
        )
    }

    fn session_request(token: &str) -> HttpRequest {
        actix_web::test::TestRequest::get()
            .uri("/api/settings")
            .cookie(actix_web::cookie::Cookie::new(SESSION_COOKIE, token))
            .to_http_request()
    }

    /// A corrupt `meta:admin_session_version` must reject every cookie on a password-protected
    /// instance, including an unexpired `ver: 0` one: no version can match a value we cannot read.
    #[actix_web::test]
    async fn a_corrupt_session_version_rejects_a_version_zero_cookie() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path());
        state.settings.write().await.site_password = "pw".to_string();
        state
            .store
            .set_str("meta:admin_session_version", "not-a-number")
            .expect("corrupt the version");

        let token = sign_session(&state.secret, unix_now() + 60, 0);
        assert!(
            !session_ok(&session_request(&token), &state),
            "a ver:0 cookie authenticated against a corrupt version"
        );

        // Not any other version either, and the raw check agrees with the gate.
        for ver in [1, 7] {
            let token = sign_session(&state.secret, unix_now() + 60, ver);
            assert!(
                !session_ok(&session_request(&token), &state),
                "a ver:{ver} cookie authenticated against a corrupt version"
            );
        }
    }

    /// Issuance fails closed too: a corrupt counter must not mint a fresh version-`0` cookie, which
    /// is a cookie that would authenticate the moment the key is repaired to `0`.
    #[actix_web::test]
    async fn a_corrupt_session_version_refuses_to_mint_a_session_cookie() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path());
        let req = actix_web::test::TestRequest::post()
            .uri("/api/login")
            .to_http_request();

        state
            .store
            .set_str("meta:admin_session_version", "-1")
            .expect("corrupt the version");
        let error = session_cookie(&state, &req).expect_err("a corrupt version must not mint");
        assert_eq!(
            error.status_code(),
            actix_web::http::StatusCode::INTERNAL_SERVER_ERROR
        );
        assert_eq!(
            error.error_response().status(),
            actix_web::http::StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    /// The absent-key case stays legitimate: `Ok(0)` means "no version yet", so a virgin instance
    /// still mints and accepts version-`0` sessions.
    #[actix_web::test]
    async fn an_absent_session_version_is_zero_and_still_works() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path());
        assert_eq!(session_version(&state).unwrap(), 0);

        state.settings.write().await.site_password = "pw".to_string();
        // The request only supplies the cookie flags for minting; its own cookie is irrelevant.
        let req = actix_web::test::TestRequest::post()
            .uri("/api/login")
            .to_http_request();
        let cookie =
            session_cookie(&state, &req).expect("a virgin instance mints a session cookie");
        let req = session_request(cookie.value());
        assert!(session_cookie_valid(&req, &state));
        assert!(session_ok(&req, &state));
    }

    #[test]
    fn redirect_uri_validation_accepts_only_absolute_https_urls() {
        for good in [
            "https://drive.example/api/auth/callback",
            "https://drive.example:8443/cb?x=1#frag",
        ] {
            assert!(validate_redirect_uri(good).is_ok(), "should accept {good}");
        }
        // Every case below would otherwise be stored and only break at `/api/auth/start` or at the
        // callback, after the user has already been sent to Microsoft.
        //
        // Note the deliberately absent cases: `https:drive.example/cb` and `https:///cb` are *not*
        // rejected, because `url` normalizes them to a real `https://host/…` address, which works.
        for bad in [
            "",
            "not a url",
            "/api/auth/callback",
            "drive.example/cb",
            "http://drive.example/cb",
            "ftp://drive.example/cb",
            "javascript:alert(1)",
            "https://drive example/cb",
        ] {
            assert!(validate_redirect_uri(bad).is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn constant_time_eq_matches_only_equal_secrets() {
        assert!(constant_time_eq(SECRET, "pw", "pw"));
        assert!(constant_time_eq(SECRET, "", ""));
        assert!(!constant_time_eq(SECRET, "pw", "pW"));
        assert!(!constant_time_eq(SECRET, "pw", "pwd"));
        assert!(!constant_time_eq(SECRET, "pwd", "pw"));
        assert!(!constant_time_eq(SECRET, "pw", ""));
        assert!(!constant_time_eq(SECRET, "", "pw"));
    }

    #[test]
    fn constant_time_eq_length_does_not_shortcut() {
        // A very long candidate must still only match the identical long string, never its prefix.
        let long = "x".repeat(100_000);
        assert!(constant_time_eq(SECRET, &long, &long));
        assert!(!constant_time_eq(SECRET, &long, &long[1..]));
        assert!(!constant_time_eq(SECRET, &long, "x"));
    }

    #[test]
    fn constant_time_eq_depends_on_the_secret() {
        // The tags are keyed, so the same pair compares equal under any secret but the tags differ;
        // this pins that the secret is actually mixed in rather than compared raw.
        assert!(constant_time_eq(b"other-secret", "pw", "pw"));
        assert!(!constant_time_eq(b"other-secret", "pw", "pw "));
        assert_ne!(
            crate::web::cookies::hmac_sha256(SECRET, b"pw"),
            crate::web::cookies::hmac_sha256(b"other-secret", b"pw")
        );
    }
}
