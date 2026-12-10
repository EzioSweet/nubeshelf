use std::collections::HashMap;
use std::fmt;
use std::fmt::Write as _;
use std::sync::Arc;

use actix_web::cookie::{Cookie, CookieBuilder, SameSite, time};
use actix_web::http::header;
use actix_web::{
    HttpRequest, HttpResponse, HttpResponseBuilder, ResponseError, delete, get, post, put, web,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::AppState;
use crate::admin;
use crate::graph::{GraphError, Item, ItemKind, ListResult, REFRESH_TOKEN_KEY, TOO_LARGE};
use crate::search_index::{lock_allows_file, lock_allows_folder, name_matches, parent_of};
use crate::store::{
    ADMIN_LAST_TOTP_STEP_KEY, ADMIN_RECOVERY_TICKET_KEY, ADMIN_SESSION_VERSION_KEY,
    ADMIN_TOTP_SECRET_KEY, MAX_FOLDER_PASSWORD_LEN, PUBLIC_ACCESS_KEY, Progress, SITE_PASSWORD_KEY,
    Settings, StreamMode, hash_folder_password, now_secs, public_access_literal,
    verify_folder_password,
};
use crate::util::{join_root, normalize_path, normalize_root_path};
use crate::web::cookies::{
    COOKIE_TTL_SECS, SESSION_COOKIE, UNLOCK_COOKIE, hmac_sha256, sign_session, sign_unlock,
    verify_session, verify_unlock,
};
use crate::web::guard::filter_hidden;
use crate::web::rate_limit::GLOBAL_SCOPE;
use crate::web::stream::{
    content_disposition, download_name, fetch, inline_view, preview_view, proxy,
};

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

    /// 403 `locked`: the path is inside a directory protected by the folder password.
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

    /// 503 with the `unconfigured` code: the instance holds no OneDrive authorization at all.
    ///
    /// Kept apart from `upstream` on purpose, because the two ask opposite things of the visitor: an
    /// `upstream` failure (Graph 5xx, Graph throttling, a proxy's 502) is worth a retry, while this one
    /// cannot succeed until an admin connects the drive. Sharing 502 would make every retryable 5xx look
    /// like a permanently unconfigured instance, and sharing the code would be the same lie in reverse.
    ///
    /// 503 rather than 403 or 409: the SPA maps a codeless 403 to `unauthorized` (a login prompt that
    /// cannot fix this) and a codeless 409 to `bad_request`. A *coded* 503 is safe — `toApiError` keeps
    /// the server's code and only falls back to the status map when the body does not parse.
    pub fn unconfigured(message: impl Into<String>) -> Self {
        Self::new(
            actix_web::http::StatusCode::SERVICE_UNAVAILABLE,
            "unconfigured",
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

    /// 401: an enrollment existed but its deadline has passed, so it can no longer be confirmed.
    ///
    /// Distinct from `unauthorized` because the caller *did* hold a valid enrollment cookie: the UI
    /// can say "the code expired, start again" instead of "you are not allowed here", and the two
    /// need different recovery steps.
    pub fn enrollment_expired(message: impl Into<String>) -> Self {
        Self::new(
            actix_web::http::StatusCode::UNAUTHORIZED,
            "enrollment_expired",
            message,
        )
    }

    /// 409: another enrollment is already pending, and it is not this caller's to replace.
    ///
    /// The status says what a 401 could not: the request was legitimate, but the instance already has
    /// one live enrollment and silently swapping its secret would strand the browser holding the QR.
    pub fn enrollment_in_progress(message: impl Into<String>) -> Self {
        Self::new(
            actix_web::http::StatusCode::CONFLICT,
            "enrollment_in_progress",
            message,
        )
    }

    /// 429: too many failed authentication attempts inside the window, for this address or instance-wide.
    ///
    /// The client is told to back off rather than to re-check the credential, and the handler refuses
    /// before looking at the code at all — that is the point of asking the limiter first.
    pub fn rate_limited(message: impl Into<String>) -> Self {
        Self::new(
            actix_web::http::StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            message,
        )
    }

    /// 401 with the `otp_replayed` code: the code is correct but its time step was already spent.
    ///
    /// Kept separate from a plain wrong code so the UI can say "that one has been used, wait for a new
    /// one" instead of "wrong password", which would send a confident user back to typing it again.
    pub fn otp_replayed(message: impl Into<String>) -> Self {
        Self::new(
            actix_web::http::StatusCode::UNAUTHORIZED,
            "otp_replayed",
            message,
        )
    }

    /// 403 `recovery_required`: the instance can only be enrolled from the machine it runs on.
    ///
    /// An instance that is configured but has no admin secret *and* no legacy site password has no
    /// credential left to prove ownership with. The answer is `nubeshelf admin recovery`, which mints a
    /// one-shot token on the host itself — so the code names that route instead of letting a caller
    /// start an enrollment nobody can authorise (spec §5.4: 无口令旧实例 … 不接受匿名自选绑定).
    pub fn recovery_required(message: impl Into<String>) -> Self {
        Self::new(
            actix_web::http::StatusCode::FORBIDDEN,
            "recovery_required",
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
        // 5xx is the server's fault (or upstream's): leave a line an
        // operator can find in `docker logs`. The message logged is the
        // one already returned to the client, so nothing new is exposed.
        // 4xx stays in the access log only — it is the caller's mistake.
        if self.status.is_server_error() {
            log::error!(
                "api {} {}: {}",
                self.status.as_u16(),
                self.code,
                self.message
            );
        }
        let mut error = json!({ "code": self.code, "message": self.message });
        if let Some(locked_at) = self.locked_at.as_ref() {
            error["lockedAt"] = json!(locked_at);
        }
        HttpResponse::build(self.status).json(json!({ "error": error }))
    }
}

pub fn unix_now() -> i64 {
    now_secs()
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

/// The signed `unlocked` cookie for folder-password version `ver`, sharing the session cookie's
/// lifetime and flags. The version is the whole payload besides expiry: unlocking is global, so
/// one correct password opens every protected folder until the password changes.
fn unlock_cookie(state: &AppState, req: &HttpRequest, ver: u64) -> Cookie<'static> {
    cookie_builder(
        UNLOCK_COOKIE,
        sign_unlock(
            &state.secret,
            unix_now().saturating_add(COOKIE_TTL_SECS),
            ver,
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

/// The admin session version this request bears, or 401 when it bears none.
///
/// Built on the one verifier rather than a second copy of it: if signing, [`session_cookie_valid`]
/// and this function ever disagreed about what a session is, a cookie would be minted that the next
/// request refuses. A corrupt counter is a 500 here and not a 401 — "we cannot say which version is
/// current" is a server fault, and [`session_version`] owns that decision.
fn admin_session_version(req: &HttpRequest, state: &AppState) -> Result<u64, ApiError> {
    let ver = session_version(state)?;
    if session_cookie_valid(req, state) {
        Ok(ver)
    } else {
        Err(ApiError::unauthorized("请先登录"))
    }
}

/// Whether the request carries an admin session: a signed, unexpired cookie minted at the version
/// now current.
fn admin_authenticated(req: &HttpRequest, state: &AppState) -> bool {
    session_cookie_valid(req, state)
}

/// The admin gate: 401 unless the request carries a valid admin session, and the version it carries.
///
/// This is the *only* way into a private endpoint. There is deliberately no "no credential is
/// configured yet, so let them in" arm: an instance with no admin enrolled has no legitimate caller
/// for these routes at all, which is exactly the anonymous-write takeover that spec §5.4 removes.
fn require_admin(req: &HttpRequest, state: &AppState) -> Result<u64, ApiError> {
    admin_session_version(req, state)
}

/// The in-memory public-access switch, failing closed while a settings write is in flight.
///
/// "Closed" is the safe answer: a half-applied write must not be read as "the owner just opened the
/// site", and the very next request after the publish sees the committed value.
fn public_access(state: &AppState) -> bool {
    match state.settings.try_read() {
        Ok(settings) => settings.public_access,
        Err(_) => false,
    }
}

/// The read gate: `publicAccess || adminAuthenticated` (spec §5.4), reporting whether the caller is
/// the admin.
///
/// The answer matters, not only that the call is allowed: a public listing must carry
/// `progress: null` while the admin's listing carries their playback positions, so the caller needs
/// to know *which* of the two arms let them in. Checked against the session first — a public
/// instance's admin still gets the admin view.
fn require_read(req: &HttpRequest, state: &AppState) -> Result<bool, ApiError> {
    if admin_authenticated(req, state) {
        return Ok(true);
    }
    if public_access(state) {
        return Ok(false);
    }
    Err(ApiError::unauthorized("站点已关闭公开访问，请管理员登录"))
}

/// Whether the instance is still virgin, i.e. the in-memory settings carry no `clientId`.
///
/// Fails closed: if a settings write is in flight we report "configured", so setup stays closed
/// rather than briefly reopening itself.
fn client_id_is_empty(state: &AppState) -> bool {
    match state.settings.try_read() {
        Ok(settings) => settings.client_id.trim().is_empty(),
        Err(_) => false,
    }
}

/// Whether a legacy instance still has to be migrated: a stored site password and no admin secret.
///
/// Both halves are needed. A password alone means the instance has never been enrolled through the
/// new flow, which is what `POST /api/admin/migrate` (Task 5) exists for; a password *beside* an
/// admin secret is the leftover of an enrollment whose commit is already past, so it is not a state
/// the UI should act on.
fn migration_required(state: &AppState) -> Result<bool, ApiError> {
    let legacy = state
        .store
        .get_str(SITE_PASSWORD_KEY)
        .map_err(|error| ApiError::internal(format!("读取口令状态失败：{error}")))?;
    if legacy.is_none_or(|password| password.is_empty()) {
        return Ok(false);
    }
    let enrolled = state
        .store
        .admin_secret()
        .map_err(|error| ApiError::internal(format!("读取管理员状态失败：{error}")))?;
    Ok(enrolled.is_none())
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

/// The configured root folder snapshot, read once per handler like `stream_mode`.
/// Starts (or joins) a search-index build for the currently published
/// settings. Called at the moments configuration becomes real — setup
/// confirmation, Microsoft authorization, credential/root changes — so
/// an instance that boots unconfigured starts building as soon as setup
/// finishes, not at its first search or next ten-minute tick.
async fn kick_search_index(state: &AppState) {
    let root = root_path(state).await;
    state
        .search_index
        .kick(Arc::clone(&state.graph), Arc::clone(&state.caches), root);
}

async fn root_path(state: &AppState) -> String {
    state.settings.read().await.root_path.clone()
}

fn authorized(state: &AppState) -> Result<bool, ApiError> {
    state
        .store
        .get_str(REFRESH_TOKEN_KEY)
        .map(|token| token.is_some())
        .map_err(|error| ApiError::internal(format!("读取授权状态失败：{error}")))
}

/// The public landing contract (spec §5.4). Seven fields, and deliberately no Azure prefill: a
/// configuration that names the tenant, client id and callback address belongs to `/api/settings`,
/// which is admin-only now.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConfigResponse {
    site_title: String,
    site_logo: String,
    /// `canRead` for an anonymous visitor; the switch the admin controls from `/admin`.
    public_access: bool,
    /// Whether an admin authenticator has been bound — the instance is enrolled.
    admin_configured: bool,
    /// Never configured: `/setup` is the screen.
    setup_required: bool,
    /// A legacy site password with no authenticator yet: `/admin` must offer the migration.
    migration_required: bool,
    /// A refresh token exists, so the drive is reachable. Not the same fact as `setup_required`.
    authorized: bool,
}

#[get("/api/config")]
pub async fn config(state: web::Data<AppState>) -> Result<HttpResponse, ApiError> {
    let settings = settings_snapshot(&state).await;
    let admin_configured = state
        .store
        .admin_secret()
        .map_err(|error| ApiError::internal(format!("读取管理员状态失败：{error}")))?
        .is_some();
    Ok(HttpResponse::Ok().json(ConfigResponse {
        site_title: settings.site_title.clone(),
        site_logo: settings.site_logo.clone(),
        public_access: settings.public_access,
        admin_configured,
        // "Needs setup" means *never configured*, keyed on the committed `clientId` — not on
        // `!authorized` (spec §7.2 lists four landings; collapsing the two made `/authorize`
        // unreachable and dumped an owner who changed their Azure credentials into a first-run
        // wizard whose blank fields *clear* what they just typed). A token is a *later* fact than a
        // clientId, so `setup_required` must not depend on it.
        setup_required: client_id_is_empty(&state),
        migration_required: migration_required(&state)?,
        authorized: authorized(&state)?,
    }))
}

// ---- first-run enrollment ---------------------------------------------------------------------
//
// `POST /api/setup` no longer configures anything. It stages a pending enrollment — the wizard's
// settings, a fresh TOTP secret and the hash of a cookie token — and hands back a QR code. Only
// `POST /api/setup/confirm`, holding a 6-digit code from that QR, commits the whole thing in one sled
// batch. That ordering is the fix for the first-run exposure window: between opening the wizard and
// binding an authenticator the instance used to be fully configured and reachable with the owner's own
// Azure credentials, and a wizard abandoned halfway left the instance half-configured with no way back.

/// The enrollment cookie: it proves the caller is the browser that was shown the QR.
const SETUP_COOKIE: &str = "nubeshelf_setup";
/// Its lifetime matches the pending record's: past the record's deadline the cookie can unlock
/// nothing, so there is nothing to keep it around for.
const SETUP_COOKIE_TTL_SECS: i64 = admin::ENROLLMENT_TTL_SECS;

/// The body of `POST /api/setup`: the wizard's Azure and site fields, and *no* site password.
///
/// The site password is gone from the product; access is `Settings::public_access` (Task 4 exposes the
/// switch), so setup stages `public_access = true` and an empty password unconditionally.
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
    pub site_logo: String,
    #[serde(default)]
    pub root_path: String,
    #[serde(default)]
    pub stream_mode: String,
}

/// The body of `POST /api/setup/confirm`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmBody {
    #[serde(default)]
    pub code: String,
}

/// The only two fields an enrollment ever returns. The secret and the `otpauth://` URI stay server-side:
/// the QR is rendered from the URI and the URI is then dropped, so there is no field a future handler
/// can serialise by accident.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnrollmentResponse {
    qr_data_url: String,
    expires_at: i64,
}

/// Never cache an enrollment artifact: a QR on a shared proxy or a browser's history is a code generator
/// handed to whoever uses that machine next.
fn no_store(mut response: HttpResponseBuilder) -> HttpResponseBuilder {
    response.insert_header((header::CACHE_CONTROL, "no-store"));
    response
}

fn setup_cookie(req: &HttpRequest, token: &str) -> Cookie<'static> {
    cookie_builder(SETUP_COOKIE, token.to_string(), req, SETUP_COOKIE_TTL_SECS)
}

fn cleared_setup_cookie(req: &HttpRequest) -> Cookie<'static> {
    cookie_builder(SETUP_COOKIE, String::new(), req, 0)
}

/// The raw enrollment token the browser holds, or `None` when there is no usable one.
///
/// An empty value counts as absent: a cleared cookie is still *sent* until it expires, and hashing `""`
/// and comparing it against a record would treat "no enrollment" and "a cleared cookie" alike.
fn setup_token(req: &HttpRequest) -> Option<String> {
    enrollment_token(req, SETUP_COOKIE)
}

/// The non-empty value of the named cookie, or `None`. See [`setup_token`] for why empty is absent.
fn enrollment_token(req: &HttpRequest, name: &str) -> Option<String> {
    req.cookie(name)
        .map(|cookie| cookie.value().to_string())
        .filter(|value| !value.is_empty())
}

/// The pending enrollment this request's cookie unlocks.
///
/// Three things must all hold, and each failure says something different:
/// - a cookie whose hash matches the record (else 401: this caller is not the enrolled browser),
/// - a record that still exists and is not expired (expired is its own code, 401 `enrollment_expired`,
///   because the caller *was* legitimate and simply ran out of time — the recovery is to start again),
/// - the kind this route owns (`Setup`; a migration/reset/recovery record belongs to the Task 4/5 routes
///   and must not be confirmable through the first-run door).
///
/// The comparison hashes the *presented* token and compares it to the stored hash, so the token itself
/// is never needed server-side beyond this moment.
fn enrollment_for(
    req: &HttpRequest,
    state: &AppState,
) -> Result<admin::PendingEnrollment, ApiError> {
    let presented = setup_token(req).ok_or_else(|| ApiError::unauthorized("没有进行中的绑定"))?;
    pending_unlocked_by(state, &presented, &[admin::EnrollmentKind::Setup])
}

/// The core of every enrollment gate: the record the presented token unlocks, if this route owns it.
///
/// The order is deliberate and security-relevant, and Task 3's review approved it:
///
/// 1. **The token hash is compared before the kind is looked at.** Answering "that is the wrong kind of
///    enrollment" to a caller who does not hold the token would confirm the existence of an enrollment
///    and which flow it belongs to, to anyone who asks. A caller that cannot prove it holds the token
///    gets one answer, whatever is staged.
/// 2. **Then the kind**, because the four flows differ in who may reach them: the wizard's door must not
///    confirm a migration, and the migration door must not confirm a `Setup` record's staged settings.
///
/// Both cookie tokens are already fixed-width digests after hashing, so the comparison cannot leak the
/// presented token's length.
fn pending_unlocked_by(
    state: &AppState,
    presented: &str,
    allowed: &[admin::EnrollmentKind],
) -> Result<admin::PendingEnrollment, ApiError> {
    let record = match admin::read_pending(&state.store)
        .map_err(internal_store("读取绑定状态失败"))?
    {
        admin::PendingStatus::Live(record) => *record,
        admin::PendingStatus::Expired => {
            return Err(ApiError::enrollment_expired("绑定已过期，请重新开始"));
        }
        admin::PendingStatus::Absent => return Err(ApiError::unauthorized("没有进行中的绑定")),
    };
    let presented_hash = admin::hash_token(&state.secret, presented);
    if !constant_time_eq(&state.secret, &presented_hash, &record.token_hash) {
        return Err(ApiError::unauthorized("绑定凭据无效"));
    }
    if !allowed.contains(&record.kind) {
        return Err(ApiError::unauthorized("该绑定不属于此流程"));
    }
    Ok(record)
}

/// Maps a store failure onto the shared 500 envelope with a fixed prefix.
fn internal_store(prefix: &'static str) -> impl Fn(anyhow::Error) -> ApiError {
    move |error| ApiError::internal(format!("{prefix}：{error}"))
}

/// The settings a setup start stages, without writing them anywhere.
///
/// The "blank means keep" rule for the client secret is unchanged from the old single-phase setup: the
/// wizard renders both secret fields blank because neither is ever echoed back, so a re-run must not
/// wipe a stored credential. On a virgin install there is nothing to keep, which is the common case.
fn staged_settings(body: SetupBody, current: &Settings, root_path: String) -> Settings {
    let keep_if_empty = |stored: &str, submitted: String| {
        if submitted.is_empty() {
            stored.to_string()
        } else {
            submitted
        }
    };
    Settings {
        site_title: body.site_title,
        // Setup no longer owns a password: the site is public until the admin says otherwise, and the
        // legacy key is deleted by the commit.
        site_password: String::new(),
        public_access: true,
        stream_mode: StreamMode::parse(&body.stream_mode).unwrap_or(StreamMode::Redirect),
        site_logo: body.site_logo,
        root_path,
        // Folder protection is not setup's business: a re-run must not clear the admin's
        // protected list, the folder password hash, or its version (plan Task 4).
        protected_folders: current.protected_folders.clone(),
        folder_password_hash: current.folder_password_hash.clone(),
        folder_password_version: current.folder_password_version,
        tenant: if body.tenant.is_empty() {
            DEFAULT_TENANT.to_string()
        } else {
            body.tenant
        },
        client_id: body.client_id,
        client_secret: keep_if_empty(&current.client_secret, body.client_secret),
        redirect_uri: body.redirect_uri,
    }
}

/// `POST /api/setup`: stage an enrollment and return its QR. **Nothing is committed here.**
///
/// Open only while the instance has never been configured (no stored `clientId`). Unlike the old gate,
/// a session cookie no longer opens it: after the first successful enrollment the wizard is closed,
/// full stop, which is what keeps a configured instance's Azure credentials unwritable from outside.
#[post("/api/setup")]
pub async fn setup(
    req: HttpRequest,
    state: web::Data<AppState>,
    body: web::Json<SetupBody>,
) -> Result<HttpResponse, ApiError> {
    let body = body.into_inner();
    // Serialised with the settings writes so a start and a commit cannot interleave.
    let _write_guard = state.settings_write.lock().await;
    // The virgin gate is read *under* the lock: `setup_confirm` publishes the committed settings before
    // it releases the lock, so a check made before acquiring it can pass on a view a commit is about to
    // replace — and the start would then stage a second enrollment on a configured instance.
    if !client_id_is_empty(&state) {
        return Err(ApiError::forbidden("实例已初始化，无法重新绑定"));
    }
    if body.client_id.trim().is_empty() {
        return Err(ApiError::bad_request("Client ID 不能为空"));
    }
    // Validated before anything is staged, so a rejected body leaves the store untouched — the same
    // rule `put_settings` applies.
    if !body.redirect_uri.is_empty() {
        validate_redirect_uri(&body.redirect_uri)?;
    }
    let root_path = validated_root_path(&body.root_path)?;
    // An expired record is dropped first: it cannot be confirmed, so it must not hold the slot.
    admin::clear_expired_pending(&state.store).map_err(internal_store("读取绑定状态失败"))?;
    if admin::load_pending(&state.store)
        .map_err(internal_store("读取绑定状态失败"))?
        .is_some()
    {
        // One enrollment at a time. Replacing it would strand the first browser in front of a QR whose
        // secret no longer exists, so the newcomer is told to wait (or the first browser cancels).
        return Err(ApiError::enrollment_in_progress(
            "已有进行中的绑定，请先完成或取消",
        ));
    }

    let current = settings_snapshot(&state).await;
    let settings = staged_settings(body, &current, root_path);
    let secret = admin::new_secret();
    let token = admin::random_token();
    // The version is read now, not at commit time: it is the version a human was shown a QR against,
    // and a corrupt counter must fail the start rather than mint a doomed enrollment.
    let session_version = session_version(&state)?;
    let expires_at = unix_now().saturating_add(SETUP_COOKIE_TTL_SECS);
    let record = admin::PendingEnrollment {
        kind: admin::EnrollmentKind::Setup,
        secret: secret.clone(),
        token_hash: admin::hash_token(&state.secret, &token),
        expires_at,
        session_version,
        settings: Some(settings),
    };
    admin::store_pending(&state.store, &record).map_err(internal_store("保存绑定状态失败"))?;

    let qr_data_url =
        admin::qr_data_url(&secret).map_err(|_| ApiError::internal("生成二维码失败"))?;
    Ok(no_store(HttpResponse::Ok())
        .cookie(setup_cookie(&req, &token))
        .json(EnrollmentResponse {
            qr_data_url,
            expires_at,
        }))
}

/// `GET /api/setup/qr`: re-read the QR of the enrollment this browser started.
///
/// Exists because the wizard's only other copy of the code is on screen: a page refresh, or a second
/// tab, would otherwise leave the user with an enrollment they cannot complete and no way to see it.
#[get("/api/setup/qr")]
pub async fn setup_qr(
    req: HttpRequest,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    let record = enrollment_for(&req, &state)?;
    let qr_data_url =
        admin::qr_data_url(&record.secret).map_err(|_| ApiError::internal("生成二维码失败"))?;
    Ok(no_store(HttpResponse::Ok()).json(EnrollmentResponse {
        qr_data_url,
        expires_at: record.expires_at,
    }))
}

/// `POST /api/setup/confirm`: check the code, then commit everything at once.
///
/// The commit is a single sled batch — settings, TOTP secret, session version, spent step, and the
/// removal of the pending record and the legacy site password — followed by a flush. Either every key
/// is on disk or none is, so there is no window in which the instance is configured but unenrolled, or
/// enrolled but still holding a pending record. The session cookie is minted only after the batch is
/// durable, at the version the batch just wrote.
#[post("/api/setup/confirm")]
pub async fn setup_confirm(
    req: HttpRequest,
    state: web::Data<AppState>,
    body: web::Json<ConfirmBody>,
) -> Result<HttpResponse, ApiError> {
    // The directly-connected address, never `X-Forwarded-For`: a header the caller writes cannot be the
    // identity a brute-force budget is measured against.
    let scope = peer_scope(&req);
    let now = unix_now();
    if !state.auth_rate_limiter.allow_attempt(&scope, now) {
        return Err(ApiError::rate_limited("尝试次数过多，请稍后再试"));
    }
    let record = enrollment_for(&req, &state)?;
    let settings = record
        .settings
        .clone()
        .ok_or_else(|| ApiError::internal("绑定记录缺少待写入的设置"))?;

    // From here the whole check-and-commit is serialised with every other settings write. Two confirms
    // that raced each other would both read the same `last_totp_step`, both accept the same code, and
    // both commit — spending one code twice, which is exactly what the persisted step exists to prevent.
    // The lock is held across the batch so the step that decides acceptance is the step on disk.
    let write_guard = state.settings_write.lock().await;
    // "A pending record exists" does not authorise configuring an instance. A record on an instance that
    // is already configured can only be one a start staged through the race the lock above closes, and
    // confirming it would overwrite the committed credentials and replace the committed second factor.
    // Checked under the lock, like the start's gate, so the two cannot disagree about "configured".
    if !client_id_is_empty(&state) {
        return Err(ApiError::forbidden("实例已初始化，无法重新绑定"));
    }
    let last_step = state
        .store
        .last_totp_step()
        .map_err(internal_store("读取动态码状态失败"))?;
    let step = match admin::verify_code(&record.secret, &body.code, now, last_step) {
        Ok(step) => step,
        // Both refusals count as a failed attempt, on the address *and* against the instance-wide
        // budget, so a caller spread across many addresses cannot out-type the shared limit.
        Err(admin::AdminError::ReplayedCode) => {
            record_failure(&state, &scope, now);
            return Err(ApiError::otp_replayed("该动态码已使用，请稍后再试"));
        }
        // A valid enrollment cookie was presented, so any code here is a guess at its secret: both
        // scopes, whether or not the guess was shaped like a code. Deliberately stricter than
        // `login`, which has no cookie to gate on and must not let garbage fill the shared budget.
        Err(admin::AdminError::MalformedCode) | Err(admin::AdminError::InvalidCode) => {
            record_failure(&state, &scope, now);
            return Err(ApiError::unauthorized("动态码错误"));
        }
        // The staged secret is one we generated, so this is a server fault, not the caller's.
        Err(admin::AdminError::InvalidSecret) | Err(admin::AdminError::QrEncoding) => {
            return Err(ApiError::internal("绑定状态无效"));
        }
    };

    // One batch, one atomic write: settings + admin material in, pending record and legacy password out.
    let mut batch = sled::Batch::default();
    settings.write_batch(&mut batch);
    batch.insert(ADMIN_TOTP_SECRET_KEY.as_bytes(), record.secret.as_bytes());
    batch.insert(
        ADMIN_SESSION_VERSION_KEY.as_bytes(),
        record.session_version.to_string().as_bytes(),
    );
    batch.insert(
        ADMIN_LAST_TOTP_STEP_KEY.as_bytes(),
        step.to_string().as_bytes(),
    );
    batch.remove(admin::PENDING_ENROLLMENT_KEY.as_bytes());
    // Ordered after `write_batch`, which inserts an empty `meta:site_password`: a sled batch keeps one
    // operation per key, so the remove wins and the legacy key is *gone* rather than present-but-empty.
    // Gone matters because `Settings::load` migrates a missing key differently from an empty value, and
    // Task 5's migration flow keys off "a legacy password exists".
    batch.remove(SITE_PASSWORD_KEY.as_bytes());
    state
        .store
        .apply_batch(&batch)
        .map_err(internal_store("提交初始化设置失败"))?;
    // Durable before it is acknowledged: a commit reported as done must survive a crash, or the browser
    // moves on holding a session for an instance that is still unconfigured.
    state
        .store
        .flush()
        .map_err(internal_store("提交初始化设置失败"))?;

    // Only now does the process agree with the disk, and the write lock is released with it: the
    // published settings and the committed batch belong to the same writer.
    *state.settings.write().await = settings.clone();
    state.tokens.update_settings(&settings);
    drop(write_guard);
    // Setup is complete: start the first search-index crawl now rather
    // than waiting for the loop's next tick or the first search. (It
    // will fail until the Microsoft authorization lands; the callback
    // kicks again, and the loop keeps the ten-minute cadence regardless.)
    kick_search_index(&state).await;
    // A correct code is a successful authentication for this address, so its failures stop counting.
    state.auth_rate_limiter.record_success(&scope);
    state.auth_rate_limiter.record_success(GLOBAL_SCOPE);

    let session = sign_session(
        &state.secret,
        now.saturating_add(COOKIE_TTL_SECS),
        record.session_version,
    );
    Ok(no_store(HttpResponse::Ok())
        .cookie(cookie_builder(
            SESSION_COOKIE,
            session,
            &req,
            COOKIE_TTL_SECS,
        ))
        .cookie(cleared_setup_cookie(&req))
        .json(json!({ "ok": true })))
}

/// `DELETE /api/setup`: cancel the enrollment this browser started and start over.
///
/// This is the only escape for a user who lost their cookie *and* their QR — and the only way a
/// legitimate owner can replace a live enrollment, which is why `409` is not a dead end.
#[delete("/api/setup")]
pub async fn setup_cancel(
    req: HttpRequest,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    let _record = enrollment_for(&req, &state)?;
    admin::delete_pending(&state.store).map_err(internal_store("清除绑定状态失败"))?;
    Ok(no_store(HttpResponse::Ok())
        .cookie(cleared_setup_cookie(&req))
        .json(json!({ "ok": true })))
}

// ---- legacy migration and host-local recovery -------------------------------------------------
//
// Both flows reuse the two-phase enrollment Task 3 built: prove ownership (the old site password, or
// a one-time token that only a person with shell access to the host can mint), stage a
// `PendingEnrollment` behind the `nubeshelf_enroll` cookie, and commit nothing until a code from the new
// secret checks out. What differs between them — and from the wizard — is only *who is allowed to
// start one*.

/// The enrollment cookie for migration, reset and recovery (spec §5.3). Distinct from `nubeshelf_setup`
/// so a wizard cookie can never drive these flows: they commit different things, and the setup door
/// owns the staged `Settings`.
const ENROLL_COOKIE: &str = "nubeshelf_enroll";

/// The kinds the admin enrollment routes own. `Setup` is deliberately absent — the wizard has its own
/// endpoints, and its record carries a staged `Settings` these routes must not be able to commit.
const ADMIN_ENROLLMENT_KINDS: &[admin::EnrollmentKind] = &[
    admin::EnrollmentKind::Migration,
    admin::EnrollmentKind::Reset,
    admin::EnrollmentKind::Recovery,
];

fn enroll_cookie(req: &HttpRequest, token: &str) -> Cookie<'static> {
    cookie_builder(ENROLL_COOKIE, token.to_string(), req, SETUP_COOKIE_TTL_SECS)
}

fn cleared_enroll_cookie(req: &HttpRequest) -> Cookie<'static> {
    cookie_builder(ENROLL_COOKIE, String::new(), req, 0)
}

/// The pending record this request's `nubeshelf_enroll` cookie unlocks, if this route owns its kind.
fn admin_enrollment_for(
    req: &HttpRequest,
    state: &AppState,
) -> Result<admin::PendingEnrollment, ApiError> {
    let presented =
        admin_enrollment_token(req).ok_or_else(|| ApiError::unauthorized("没有进行中的绑定"))?;
    pending_unlocked_by(state, &presented, ADMIN_ENROLLMENT_KINDS)
}

fn admin_enrollment_token(req: &HttpRequest) -> Option<String> {
    enrollment_token(req, ENROLL_COOKIE)
}

/// The body of `POST /api/admin/migrate`: the instance's old site password.
///
/// Deliberately **no** `Debug`: a derived one prints the password into any `{:?}`, including the
/// message of a failed `unwrap` or `assert` — the same leak `Settings`'s hand-written impl exists to
/// prevent. The struct is only ever an extractor, so nothing needs the impl.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrateBody {
    #[serde(default)]
    pub password: String,
}

/// The body of `POST /api/admin/recover`: the one-time token `nubeshelf admin recovery` printed.
///
/// No `Debug` for the same reason as [`MigrateBody`]: this is a live credential until it is redeemed,
/// and the whole point of the design is that it reaches a human's eyes exactly once.
#[derive(Deserialize)]
pub struct RecoverBody {
    #[serde(default)]
    pub token: String,
}

/// Stages a pending enrollment of `kind` and answers with its QR and a fresh `nubeshelf_enroll` cookie.
///
/// Shared by the two starts because they differ only in how ownership was proved. The caller must
/// already hold `settings_write`, so the "is another enrollment live?" check and the write that
/// claims the slot belong to one writer.
fn stage_enrollment(
    req: &HttpRequest,
    state: &AppState,
    kind: admin::EnrollmentKind,
) -> Result<HttpResponse, ApiError> {
    let secret = admin::new_secret();
    let token = admin::random_token();
    // Read now rather than at confirm time, so a corrupt counter fails the start instead of minting
    // a doomed enrollment. The confirm re-reads it anyway: a token is not a revocation, so the
    // version may legitimately have moved by the time the code arrives.
    let session_version = session_version(state)?;
    let expires_at = unix_now().saturating_add(SETUP_COOKIE_TTL_SECS);
    let record = admin::PendingEnrollment {
        kind,
        secret: secret.clone(),
        token_hash: admin::hash_token(&state.secret, &token),
        expires_at,
        session_version,
        // Only `Setup` stages settings. A migration or recovery changes the second factor, not the
        // configuration, so there is nothing to write but the secret.
        settings: None,
    };
    admin::store_pending(&state.store, &record).map_err(internal_store("保存绑定状态失败"))?;
    let qr_data_url =
        admin::qr_data_url(&secret).map_err(|_| ApiError::internal("生成二维码失败"))?;
    Ok(no_store(HttpResponse::Ok())
        .cookie(enroll_cookie(req, &token))
        .json(EnrollmentResponse {
            qr_data_url,
            expires_at,
        }))
}

/// `POST /api/admin/migrate`: prove ownership with the legacy site password, then stage a TOTP
/// enrollment (spec §5.4).
///
/// Open only while `migrationRequired` holds. An instance that is configured but has *no* legacy
/// password has no credential left to prove ownership with, and the answer is the local recovery
/// command rather than an enrollment any anonymous caller could start.
#[post("/api/admin/migrate")]
pub async fn admin_migrate(
    req: HttpRequest,
    state: web::Data<AppState>,
    body: web::Json<MigrateBody>,
) -> Result<HttpResponse, ApiError> {
    // The directly-connected address, never `X-Forwarded-For`: a header the caller writes cannot be
    // the identity a brute-force budget is measured against.
    let scope = peer_scope(&req);
    let now = unix_now();
    if !state.auth_rate_limiter.allow_attempt(&scope, now) {
        return Err(ApiError::rate_limited("尝试次数过多，请稍后再试"));
    }
    let body = body.into_inner();

    let _write_guard = state.settings_write.lock().await;

    // A password is the only credential this door accepts. An empty or absent one is not "no check",
    // it is "there is nothing here to check", so it is answered with the route that does work.
    let legacy = state
        .store
        .get_str(SITE_PASSWORD_KEY)
        .map_err(internal_store("读取口令状态失败"))?
        .filter(|password| !password.is_empty())
        .ok_or_else(|| {
            ApiError::recovery_required(
                "该实例没有旧口令，请在本机运行 nubeshelf admin recovery 获取一次性恢复令牌",
            )
        })?;
    // A committed secret beside a password means the migration already happened, and this must not
    // become a way to install a second authenticator on an enrolled instance.
    if state
        .store
        .admin_secret()
        .map_err(internal_store("读取管理员状态失败"))?
        .is_some()
    {
        return Err(ApiError::forbidden("实例已完成绑定，无法再次迁移"));
    }

    // A wrong password is a credential that was really checked, so it is metered on the address *and*
    // against the instance-wide budget: this is one of the four endpoints §5.6 names.
    if !constant_time_eq(&state.secret, &body.password, &legacy) {
        record_failure(&state, &scope, now);
        return Err(ApiError::unauthorized("旧口令错误"));
    }
    // Counted as a success only once everything below has gone through, so a 409 from another live
    // enrollment does not hand back a budget this attempt did not earn.

    admin::clear_expired_pending(&state.store).map_err(internal_store("读取绑定状态失败"))?;
    if admin::load_pending(&state.store)
        .map_err(internal_store("读取绑定状态失败"))?
        .is_some()
    {
        return Err(ApiError::enrollment_in_progress(
            "已有进行中的绑定，请先完成或等待其过期",
        ));
    }

    let response = stage_enrollment(&req, &state, admin::EnrollmentKind::Migration)?;
    state.auth_rate_limiter.record_success(&scope);
    Ok(response)
}

/// `POST /api/admin/recover`: redeem a one-time token minted on this machine, then stage a TOTP
/// enrollment (spec §5.4, §5.7).
///
/// The redemption is deliberately *atomic*: deleting the ticket and writing the pending record happen
/// in one sled batch. A token therefore cannot be redeemed twice — not by two sequential requests,
/// and not by two concurrent ones, which the settings write lock serialises — and a valid token
/// really does replace an enrollment still in progress, which is the escape hatch for a browser that
/// walked away from a QR.
///
/// Nothing is revoked here. The session version is bumped by the *confirmation*, when the secret
/// actually changes: the admin who ran the command may never redeem the token, and logging them out
/// for printing one would be a self-inflicted outage.
#[post("/api/admin/recover")]
pub async fn admin_recover(
    req: HttpRequest,
    state: web::Data<AppState>,
    body: web::Json<RecoverBody>,
) -> Result<HttpResponse, ApiError> {
    let scope = peer_scope(&req);
    let now = unix_now();
    if !state.auth_rate_limiter.allow_attempt(&scope, now) {
        return Err(ApiError::rate_limited("尝试次数过多，请稍后再试"));
    }
    let body = body.into_inner();

    let _write_guard = state.settings_write.lock().await;

    // Read under the lock so two redemptions cannot both see the ticket: the first consume clears it,
    // and the second is answered from a store that no longer has it.
    let ticket = match admin::read_recovery_ticket(&state.store)
        .map_err(internal_store("读取恢复令牌失败"))?
    {
        admin::RecoveryTicketStatus::Live(ticket) => *ticket,
        // Both "never issued" and "issued, then expired" are the same answer to a caller: the token
        // cannot be redeemed and the operator has to run the command again. Reporting them apart
        // would tell an anonymous caller whether a recovery was ever started.
        admin::RecoveryTicketStatus::Absent | admin::RecoveryTicketStatus::Expired => {
            record_failure(&state, &scope, now);
            return Err(ApiError::unauthorized("恢复令牌无效或已过期"));
        }
    };
    if !constant_time_eq(
        &state.secret,
        &admin::hash_token(&state.secret, &body.token),
        &ticket.token_hash,
    ) {
        record_failure(&state, &scope, now);
        return Err(ApiError::unauthorized("恢复令牌无效或已过期"));
    }

    // The atomic consume: the ticket goes and the enrollment arrives in one sled batch, so a reader
    // can never observe "ticket spent, nothing staged" (a lost enrollment) or "both present" (a
    // reusable token). The insert overwrites any pending record, which is the documented behaviour:
    // a valid token outranks an enrollment nobody may be able to confirm any more.
    let secret = admin::new_secret();
    let token = admin::random_token();
    let session_version = session_version(&state)?;
    let expires_at = now.saturating_add(SETUP_COOKIE_TTL_SECS);
    let record = admin::PendingEnrollment {
        kind: admin::EnrollmentKind::Recovery,
        secret: secret.clone(),
        token_hash: admin::hash_token(&state.secret, &token),
        expires_at,
        session_version,
        settings: None,
    };
    let mut batch = sled::Batch::default();
    batch.remove(ADMIN_RECOVERY_TICKET_KEY.as_bytes());
    batch.insert(
        admin::PENDING_ENROLLMENT_KEY.as_bytes(),
        serde_json::to_string(&record)
            .map_err(|error| ApiError::internal(format!("保存绑定状态失败：{error}")))?
            .as_bytes(),
    );
    state
        .store
        .apply_batch(&batch)
        .map_err(internal_store("兑换恢复令牌失败"))?;
    // Durable before it is acknowledged: a token reported as spent must not be spendable again after
    // a crash, and the ticket's removal rides the same batch as the staged enrollment — a lost batch
    // would lose both and hand the token back to whoever still holds it.
    state
        .store
        .flush()
        .map_err(internal_store("兑换恢复令牌失败"))?;

    let qr_data_url =
        admin::qr_data_url(&secret).map_err(|_| ApiError::internal("生成二维码失败"))?;
    state.auth_rate_limiter.record_success(&scope);
    Ok(no_store(HttpResponse::Ok())
        .cookie(enroll_cookie(&req, &token))
        .json(EnrollmentResponse {
            qr_data_url,
            expires_at,
        }))
}

/// The body of `POST /api/admin/otp/start`: the six digits the *current* authenticator is showing.
///
/// A separate type from [`ConfirmBody`] on purpose, even though both are one string: the two codes
/// belong to two different secrets, and a body threaded into the wrong handler would otherwise type
/// check.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OtpStartBody {
    #[serde(default)]
    pub current_code: String,
}

/// `POST /api/admin/otp/start`: prove the current authenticator, then stage a replacement QR
/// (spec §5.4 OTP 重置).
///
/// Two credentials gate this, and both are checked before anything is staged:
///
/// 1. **The admin session** ([`require_admin`]). A reset is administered by the person already logged
///    in; there is no anonymous path to replacing the second factor. Read under `settings_write`, so
///    the version it reports is the one the record captures — nothing can bump the counter between
///    the read and the write that consumes the slot.
/// 2. **The code from the current authenticator** (`currentCode`), verified against the *committed*
///    secret and metered by §5.6's rule, which is the login's: the limiter is asked first, a wrong or
///    replayed code charges the caller's address **and** the instance-wide budget, and a body that
///    cannot be a code charges only the address, because it never reached the cryptography.
///
/// The accepted step is then advanced and **flushed before the QR is returned**, exactly as `login`
/// does, and for a sharper reason: here the code is the credential that authorises replacing the
/// second factor. A step that were only buffered could come back after a crash and buy the same
/// replacement twice. §5.6 makes the point explicitly ("验证成功时立即推进 last step，即使随后新绑定
/// 过期，该时间步也不能重复使用"), which is also why nothing below ever rolls the step back: an
/// enrollment that expires strands its code just as a confirmed one does.
///
/// What is *not* done here is the replacement. The old secret and the session version are untouched
/// until [`admin_enrollment_confirm`] accepts a code from the new QR, so an abandoned reset changes
/// nothing at all.
#[post("/api/admin/otp/start")]
pub async fn admin_otp_start(
    req: HttpRequest,
    state: web::Data<AppState>,
    body: web::Json<OtpStartBody>,
) -> Result<HttpResponse, ApiError> {
    // The directly-connected address, never `X-Forwarded-For`: a header the caller writes cannot be
    // the identity a brute-force budget is measured against.
    let scope = peer_scope(&req);
    let now = unix_now();
    if !state.auth_rate_limiter.allow_attempt(&scope, now) {
        return Err(ApiError::rate_limited("尝试次数过多，请稍后再试"));
    }
    let body = body.into_inner();

    let _write_guard = state.settings_write.lock().await;

    // The gate, under the lock: the version this admits is the version `stage_enrollment` will
    // capture a moment later, so the record's base is provably the caller's own.
    require_admin(&req, &state)?;

    // An instance with no committed secret has nothing to replace; that is a first-run install, and
    // the answer is the wizard rather than a 401 (same shape as `login`).
    let secret = state
        .store
        .admin_secret()
        .map_err(internal_store("读取管理员状态失败"))?
        .ok_or_else(|| ApiError::bad_request("实例尚未初始化，请先完成初始化"))?;
    let last_step = state
        .store
        .last_totp_step()
        .map_err(internal_store("读取动态码状态失败"))?;
    let step = match admin::verify_code(&secret, &body.current_code, now, last_step) {
        Ok(step) => step,
        // Both of these are a credential that was really checked, so both count — on the address and
        // on the instance-wide budget. A brute-force guess is by definition six digits, so charging a
        // wrong guess to the address alone would leave the 30/300 s shared cap untouched by this
        // endpoint, and a distributed attacker would get five guesses per address, unbounded.
        Err(admin::AdminError::ReplayedCode) => {
            record_failure(&state, &scope, now);
            return Err(ApiError::otp_replayed("该动态码已使用，请稍后再试"));
        }
        Err(admin::AdminError::InvalidCode) => {
            record_failure(&state, &scope, now);
            return Err(ApiError::unauthorized("动态码错误"));
        }
        // The one arm that never presents a code: a body that cannot be a code never reached the
        // cryptography, so it is not a guess and must not be able to fill the shared budget. §5.6
        // makes this the login's rule verbatim ("与登录使用相同的限速和重放规则"); the caller's own
        // address is still charged, because address churn is what that budget bounds.
        Err(admin::AdminError::MalformedCode) => {
            state.auth_rate_limiter.record_failure(&scope, now);
            return Err(ApiError::unauthorized("动态码错误"));
        }
        // The committed secret is one this instance generated, so this is a server fault.
        Err(admin::AdminError::InvalidSecret) | Err(admin::AdminError::QrEncoding) => {
            return Err(ApiError::internal("管理员认证状态无效"));
        }
    };

    // Durable before it is acknowledged, and before the record exists: a crash must not hand this step
    // back, or the code that authorised the replacement could authorise a second one. `set_str` is a
    // bare insert sled may still be buffering, so the flush is what makes that true — same pair, same
    // reasoning, as `login`. §5.6 asks for exactly this ordering ("验证成功时立即推进 last step"), which
    // is why the flush precedes even the conflict check below: from the moment a code checks out it is
    // spent, whatever this request goes on to answer.
    state
        .store
        .set_str(ADMIN_LAST_TOTP_STEP_KEY, &step.to_string())
        .map_err(internal_store("保存动态码状态失败"))?;
    state
        .store
        .flush()
        .map_err(internal_store("保存动态码状态失败"))?;

    // One enrollment at a time (spec §5.3). Checked after the code, like `admin_migrate`, so the
    // conflict is only ever visible to a caller who has proved the current code — and an expired
    // record is dropped first, so a stale one cannot block a legitimate reset.
    admin::clear_expired_pending(&state.store).map_err(internal_store("读取绑定状态失败"))?;
    if admin::load_pending(&state.store)
        .map_err(internal_store("读取绑定状态失败"))?
        .is_some()
    {
        return Err(ApiError::enrollment_in_progress(
            "已有进行中的绑定，请先完成或等待其过期",
        ));
    }

    // `Reset` stages no settings: it replaces the second factor, not the configuration.
    let response = stage_enrollment(&req, &state, admin::EnrollmentKind::Reset)?;
    // A correct code is a successful authentication for this address, so its failures stop counting.
    // Only this address: clearing `GLOBAL_SCOPE` would hand a distributed attacker a reset button.
    state.auth_rate_limiter.record_success(&scope);
    Ok(response)
}

/// `GET /api/admin/enrollment`: re-read the QR of the enrollment this browser started.
///
/// The gate is kind-dependent, because the flows differ in whether a session can exist at all:
/// migration and recovery are reached by a caller who has *no* session yet (that is the whole point),
/// so the enrollment cookie is the only credential they have. A reset belongs to an admin who is
/// already logged in — it replaces a live authenticator — so it also demands the session, and a
/// reset record forged into the store cannot be read without one.
#[get("/api/admin/enrollment")]
pub async fn admin_enrollment(
    req: HttpRequest,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    let record = admin_enrollment_for(&req, &state)?;
    if record.kind == admin::EnrollmentKind::Reset {
        require_admin(&req, &state)?;
    }
    let qr_data_url =
        admin::qr_data_url(&record.secret).map_err(|_| ApiError::internal("生成二维码失败"))?;
    Ok(no_store(HttpResponse::Ok()).json(EnrollmentResponse {
        qr_data_url,
        expires_at: record.expires_at,
    }))
}

/// `POST /api/admin/enrollment/confirm`: check the new code, then commit the migration, recovery or
/// reset.
///
/// The commit is one sled batch — new secret, `version = current + 1`, the spent step, and the removal
/// of the pending record — followed by a flush. The migration and recovery arms add the materialised
/// public-access flag and the removal of the legacy site password and any recovery ticket. Either
/// every key lands or none does, so there is no window in which the instance is enrolled but still
/// holding the old credential, or revoked but still carrying the old secret.
///
/// The version is `current + 1`, read here rather than taken from the record: the record captured the
/// version at *start* time, and a bump that already happened in between must not be undone by
/// writing a stale number back.
///
/// **The reset arm differs in three ways, all of them deliberate:**
///
/// 1. It demands the admin session, and specifically the one that *started* it: the live version must
///    equal the record's captured `session_version`, checked under `settings_write` so no bump can
///    slip between the check and the commit. A session minted after some other revocation did not
///    authorise this replacement and must not be able to complete it.
/// 2. The new secret's code is verified against a step counter of **0**, not the instance's live
///    `meta:admin_last_totp_step`. Starting the reset spent the current code's step, and the new QR's
///    first code is almost always in that same 30-second window — so verifying against the old counter
///    would refuse every reset performed inside one window as `otp_replayed`. The step budget is
///    per-secret ("重置 OTP 后从新 secret 重新开始"), and the old secret is discarded in the batch below,
///    so restarting at 0 costs nothing: the old step can never be compared against a secret again.
/// 3. Nothing about the configuration is touched. The legacy password and the recovery ticket belong
///    to the migration and recovery arms; a reset replaces the second factor and the session version,
///    and — unlike a migration — must not materialise `meta:public_access`, because it deletes
///    nothing that `Settings::load` derives from.
#[post("/api/admin/enrollment/confirm")]
pub async fn admin_enrollment_confirm(
    req: HttpRequest,
    state: web::Data<AppState>,
    body: web::Json<ConfirmBody>,
) -> Result<HttpResponse, ApiError> {
    let scope = peer_scope(&req);
    let now = unix_now();
    if !state.auth_rate_limiter.allow_attempt(&scope, now) {
        return Err(ApiError::rate_limited("尝试次数过多，请稍后再试"));
    }
    let record = admin_enrollment_for(&req, &state)?;
    let is_reset = record.kind == admin::EnrollmentKind::Reset;

    // Serialised with every other writer from here on: two confirms racing each other would both read
    // the same `last_totp_step`, both accept the same code and both commit, spending one code twice.
    let write_guard = state.settings_write.lock().await;

    // The reset's session gate, and it comes *before* the code: the caller must be the admin whose
    // session the start captured. `require_admin` reports the version now current, so comparing it
    // with the record's base is exactly "this is the session that started the reset".
    if is_reset {
        let current = require_admin(&req, &state)?;
        if current != record.session_version {
            return Err(ApiError::unauthorized(
                "重置由其它会话发起，请重新输入当前动态码",
            ));
        }
    }

    // Ruling: a reset's new secret restarts its step budget at 0 (see the doc comment). Every other
    // kind verifies against the instance's live counter, because their staged secret replaces nothing
    // that was ever accepted a code.
    let last_step = if is_reset {
        0
    } else {
        state
            .store
            .last_totp_step()
            .map_err(internal_store("读取动态码状态失败"))?
    };
    let step = match admin::verify_code(&record.secret, &body.code, now, last_step) {
        Ok(step) => step,
        Err(admin::AdminError::ReplayedCode) => {
            record_failure(&state, &scope, now);
            return Err(ApiError::otp_replayed("该动态码已使用，请稍后再试"));
        }
        // A valid enrollment cookie was presented, so any code here is a guess at its secret: both
        // scopes, whether or not the guess was shaped like a code (same rule as `setup_confirm`).
        Err(admin::AdminError::MalformedCode) | Err(admin::AdminError::InvalidCode) => {
            record_failure(&state, &scope, now);
            return Err(ApiError::unauthorized("动态码错误"));
        }
        // The staged secret is one we generated, so this is a server fault, not the caller's.
        Err(admin::AdminError::InvalidSecret) | Err(admin::AdminError::QrEncoding) => {
            return Err(ApiError::internal("绑定状态无效"));
        }
    };

    // A reset's base version was just proved equal to the live one under this lock, so it is also the
    // right number to increment; the other kinds re-read it, because for them the record's captured
    // version is only informative.
    let base = if is_reset {
        record.session_version
    } else {
        session_version(&state)?
    };
    let version = base
        .checked_add(1)
        .ok_or_else(|| ApiError::internal("会话版本已溢出"))?;

    let mut batch = sled::Batch::default();
    batch.insert(ADMIN_TOTP_SECRET_KEY.as_bytes(), record.secret.as_bytes());
    batch.insert(
        ADMIN_SESSION_VERSION_KEY.as_bytes(),
        version.to_string().as_bytes(),
    );
    batch.insert(
        ADMIN_LAST_TOTP_STEP_KEY.as_bytes(),
        step.to_string().as_bytes(),
    );
    batch.remove(admin::PENDING_ENROLLMENT_KEY.as_bytes());
    // The configuration half of the commit belongs to the flows that *end an instance's old
    // authentication model*. A reset replaces a live secret on an already-enrolled instance, so it has
    // no legacy password to drop, no ticket to consume, and no derived `publicAccess` to materialise.
    let published = if is_reset {
        None
    } else {
        // Read the current settings through the one loader that owns the legacy derivation: deleting
        // `meta:site_password` without materialising `meta:public_access` first would make
        // `Settings::load` derive "public" and silently open a site that was closed.
        let current = Settings::load(&state.store).map_err(internal_store("读取设置失败"))?;
        batch.insert(
            PUBLIC_ACCESS_KEY.as_bytes(),
            public_access_literal(current.public_access),
        );
        batch.remove(SITE_PASSWORD_KEY.as_bytes());
        // The ticket was consumed at redemption; removing it again makes "the flow is over" true even
        // if the operator ran the command a second time between redeeming and confirming.
        batch.remove(ADMIN_RECOVERY_TICKET_KEY.as_bytes());
        let mut published = current;
        // Blanked as well as removed on disk: `Settings::save` writes it back from the snapshot, so a
        // stale copy would resurrect it on the next settings change.
        published.site_password = String::new();
        Some(published)
    };
    state
        .store
        .apply_batch(&batch)
        .map_err(internal_store("提交绑定失败"))?;
    // Durable before it is acknowledged: a commit reported as done must survive a crash, or the
    // browser moves on with a session for an instance that is still on the old credential.
    state
        .store
        .flush()
        .map_err(internal_store("提交绑定失败"))?;

    // The process agrees with the disk, and the write lock is released with it. Only the kinds that
    // changed the configuration have anything to publish.
    if let Some(published) = published {
        *state.settings.write().await = published.clone();
        state.tokens.update_settings(&published);
    }
    drop(write_guard);

    // Only the caller's own budget recovers. Clearing `GLOBAL_SCOPE` here would let one honest
    // authentication wipe the instance-wide limit a distributed attacker is being held back by.
    state.auth_rate_limiter.record_success(&scope);

    let session = sign_session(&state.secret, now.saturating_add(COOKIE_TTL_SECS), version);
    Ok(no_store(HttpResponse::Ok())
        .cookie(cookie_builder(
            SESSION_COOKIE,
            session,
            &req,
            COOKIE_TTL_SECS,
        ))
        .cookie(cleared_enroll_cookie(&req))
        .json(json!({ "ok": true })))
}

/// The rate-limit scope for a request: its directly-connected peer address, or a marker when the
/// transport does not report one (tests, unix sockets).
///
/// The fallback is deliberately a *single* shared bucket rather than "no limit": an environment where
/// `peer_addr` is unavailable must not become an unlimited path through the limiter.
fn peer_scope(req: &HttpRequest) -> String {
    match req.peer_addr() {
        Some(addr) => addr.ip().to_string(),
        None => "peer-unknown".to_string(),
    }
}

/// Records one failed authentication against both the caller's address and the instance-wide budget.
fn record_failure(state: &AppState, scope: &str, now: i64) {
    state.auth_rate_limiter.record_failure(scope, now);
    state.auth_rate_limiter.record_failure(GLOBAL_SCOPE, now);
}

/// The body of `POST /api/login`: six digits from the admin's authenticator, and nothing else.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginBody {
    #[serde(default)]
    pub code: String,
}

/// `POST /api/login`: verify a TOTP code and mint a 7-day admin session.
///
/// The single credential-checking endpoint a stranger can reach, so the shape here is the whole
/// brute-force story:
///
/// 1. Ask the limiter *first*. A spent budget refuses without the code ever being read, or an
///    attacker whose attempts are already refused still gets each guess verified for free.
/// 2. Count a failure on **both** the caller's address and the instance-wide budget wherever a
///    credential was actually checked: a replayed code and a well-formed wrong guess. Only a body that
///    cannot be a code is charged to the address alone — it never reached the cryptography, and
///    letting it feed the shared budget would give a cookieless caller a way to lock the owner out.
///    The per-address budget is charged in every case, because address churn is what it bounds.
/// 3. On success, advance `meta:admin_last_totp_step` durably and clear only *this address's*
///    failures. The global scope is fed here and never cleared: wiping it on one honest login would
///    hand a distributed attacker a reset button.
#[post("/api/login")]
pub async fn login(
    req: HttpRequest,
    state: web::Data<AppState>,
    body: web::Json<LoginBody>,
) -> Result<HttpResponse, ApiError> {
    // The directly-connected address, never `X-Forwarded-For`: a header the caller writes cannot be
    // the identity a brute-force budget is measured against.
    let scope = peer_scope(&req);
    let now = unix_now();
    if !state.auth_rate_limiter.allow_attempt(&scope, now) {
        return Err(ApiError::rate_limited("尝试次数过多，请稍后再试"));
    }
    // An unenrolled instance has nothing to verify against: no admin has ever bound an authenticator,
    // so this is a first-run install and setup is the screen. Not a 401 — the caller may well be the
    // owner, and the answer they need is "there is nothing here yet".
    //
    // Read under the same lock as the code check below, so the secret and the step are the pair on
    // disk: two logins racing each other would otherwise both accept the same code, and a login
    // racing the enrollment commit would verify against a secret being replaced.
    let _write_guard = state.settings_write.lock().await;
    let secret = state
        .store
        .admin_secret()
        .map_err(internal_store("读取管理员状态失败"))?
        .ok_or_else(|| ApiError::bad_request("实例尚未初始化，请先完成初始化"))?;
    let last_step = state
        .store
        .last_totp_step()
        .map_err(internal_store("读取动态码状态失败"))?;
    let step = match admin::verify_code(&secret, &body.code, now, last_step) {
        Ok(step) => step,
        // Both refusals are a credential that was really checked, so they count — on the address and
        // on the instance-wide budget. A brute-force guess is by definition six digits, so if a wrong
        // guess were charged to the address alone the 30/300 s shared cap would never be fed by this
        // endpoint at all, and a distributed attacker would get five guesses per address, unbounded.
        Err(admin::AdminError::ReplayedCode) => {
            record_failure(&state, &scope, now);
            return Err(ApiError::otp_replayed("该动态码已使用，请稍后再试"));
        }
        Err(admin::AdminError::InvalidCode) => {
            record_failure(&state, &scope, now);
            return Err(ApiError::unauthorized("动态码错误"));
        }
        // The one arm that never presents a code: a body that cannot be a code never reached the
        // cryptography, so it is not a guess and must not be able to fill the shared budget with
        // garbage. The caller's own address is still charged, because address churn is what that
        // budget bounds.
        Err(admin::AdminError::MalformedCode) => {
            state.auth_rate_limiter.record_failure(&scope, now);
            return Err(ApiError::unauthorized("动态码错误"));
        }
        // The stored secret is one we generated, so this is a server fault, not the caller's.
        Err(admin::AdminError::InvalidSecret) | Err(admin::AdminError::QrEncoding) => {
            return Err(ApiError::internal("管理员认证状态无效"));
        }
    };
    // Persisted *durably* before the session is minted: a code that authenticated one request must
    // never authenticate a second one, even if this process dies a moment later. `set_str` is a bare
    // insert that sled may still be holding in its buffer, so the flush is what makes the comment
    // true — without it a crash inside the skew window lets the accepted step be replayed. Same
    // reasoning, and the same two calls, as `setup_confirm`'s commit.
    state
        .store
        .set_str(ADMIN_LAST_TOTP_STEP_KEY, &step.to_string())
        .map_err(internal_store("保存动态码状态失败"))?;
    state
        .store
        .flush()
        .map_err(internal_store("保存动态码状态失败"))?;

    // Only the caller's own budget recovers. Clearing `GLOBAL_SCOPE` here would let one honest login
    // wipe the instance-wide limit a distributed attacker is being held back by.
    state.auth_rate_limiter.record_success(&scope);

    Ok(no_store(HttpResponse::Ok())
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
    // Admin only: the state cookie this mints is the one the callback trusts, so a visitor must not
    // be able to start a flow whose completion would overwrite the owner's refresh token.
    require_admin(&req, &state)?;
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
///
/// The admin gate comes *first*, before the state cookie is even read. The state cookie only proves
/// the caller started a flow; it is not a credential. A public visitor who somehow holds a correct
/// `oauth_state` (a shared browser, a leaked URL) must not be able to drive a token exchange that
/// would overwrite the owner's stored refresh token with one granted under their own account.
#[get("/api/auth/callback")]
pub async fn auth_callback(
    req: HttpRequest,
    state: web::Data<AppState>,
    query: web::Query<CallbackQuery>,
) -> Result<HttpResponse, ApiError> {
    require_admin(&req, &state)?;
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
    // The drive is connected now — this is the moment a crawl can
    // actually succeed, so build the first index right away.
    kick_search_index(&state).await;
    Ok(HttpResponse::Found()
        .cookie(cleared_oauth_state_cookie(&req))
        .insert_header((header::LOCATION, "/"))
        .finish())
}

/// The admin-only settings shape. It replaces the old `siteAuthRequired` with the switch that now
/// *is* the access control; the site password is gone from the wire entirely.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingsView {
    site_title: String,
    site_logo: String,
    root_path: String,
    /// Whether anonymous visitors may read files. Directory locks still apply in both modes.
    public_access: bool,
    stream_mode: &'static str,
    tenant: String,
    client_id: String,
    /// The secret itself is never serialized; this is the only trace of it on the wire.
    has_client_secret: bool,
    redirect_uri: String,
    /// Virtual paths guarded by the unified folder password, in the same view as `root_path`.
    protected_folders: Vec<String>,
    /// Whether a folder password is set at all. The hash itself is never serialized, exactly
    /// like `has_client_secret` is the only trace of the Azure secret.
    has_folder_password: bool,
}

impl SettingsView {
    fn new(settings: &Settings) -> Self {
        Self {
            site_title: settings.site_title.clone(),
            site_logo: settings.site_logo.clone(),
            root_path: settings.root_path.clone(),
            public_access: settings.public_access,
            stream_mode: settings.stream_mode.as_str(),
            tenant: settings.tenant.clone(),
            client_id: settings.client_id.clone(),
            has_client_secret: !settings.client_secret.is_empty(),
            redirect_uri: settings.redirect_uri.clone(),
            protected_folders: settings.protected_folders.clone(),
            has_folder_password: !settings.folder_password_hash.is_empty(),
        }
    }
}

#[get("/api/settings")]
pub async fn get_settings(
    req: HttpRequest,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    // Admin always, whatever `publicAccess` says: this response names the tenant, the Azure client id
    // and the callback address, and it is how the owner changes them.
    require_admin(&req, &state)?;
    let settings = settings_snapshot(&state).await;
    // A settings response is owner-only material, so it must not sit in a shared proxy's cache next
    // to the owner's browser (spec §5.3).
    Ok(no_store(HttpResponse::Ok()).json(SettingsView::new(&settings)))
}

/// An explicit callback address must be something Microsoft can actually send an authorization code
/// back to: an absolute `https` URL with a host, or an `http` URL on a loopback host for local development.
///
/// Without this an unusable `redirectUri` is stored verbatim and only surfaces much later — as a 500
/// from `/api/auth/start` (when the address cannot become a `Location`), or as Microsoft rejecting
/// the code exchange at the callback. An empty value is left to the caller: it means "derive the
/// address from the request", which `redirect_uri` handles.
fn validate_redirect_uri(value: &str) -> Result<(), ApiError> {
    let parsed = url::Url::parse(value)
        .map_err(|error| ApiError::bad_request(format!("redirectUri 不是合法地址：{error}")))?;
    let loopback_http = parsed.scheme() == "http"
        && matches!(parsed.host_str(), Some("localhost") | Some("127.0.0.1"));
    if parsed.scheme() != "https" && !loopback_http {
        return Err(ApiError::bad_request(
            "redirectUri 必须是 https 地址（本地 localhost / 127.0.0.1 可使用 http）",
        ));
    }
    // Checked explicitly rather than trusting `url`'s normalization: a parsed URL with no host cannot
    // become a callback Microsoft would accept.
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err(ApiError::bad_request("redirectUri 缺少主机名"));
    }
    Ok(())
}

/// A root folder must be a path the same normalization accepts; blank reads as the drive root.
fn validated_root_path(value: &str) -> Result<String, ApiError> {
    normalize_root_path(value)
        .map_err(|error| ApiError::bad_request(format!("根文件夹路径无效：{error}")))
}

/// Every field is optional so a partial update never erases what it did not mention.
///
/// `site_password` is gone: the site password is not a credential the product has any more, and a
/// body that still sends one is simply an unknown field. `public_access` is a real `bool` on the wire
/// so a wrongly-typed value is a 400 from serde (see `json_error_handler`) rather than a silent
/// coerce that would open or close the site.
/// Deliberately **no** `Debug`, like [`MigrateBody`]: this body carries two live credentials
/// (`clientSecret`, `folderPassword`), and a derived impl would print them into any `{:?}`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsBody {
    #[serde(default)]
    site_title: Option<String>,
    #[serde(default)]
    site_logo: Option<String>,
    #[serde(default)]
    root_path: Option<String>,
    #[serde(default)]
    public_access: Option<bool>,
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
    /// `None` keeps the list, `Some([])` clears it. Entries are normalized server-side.
    #[serde(default)]
    protected_folders: Option<Vec<String>>,
    /// Non-empty sets a new unified folder password; empty/absent keeps the current one,
    /// exactly like `client_secret`.
    #[serde(default)]
    folder_password: Option<String>,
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
    // Admin always. There is no "no credential configured yet, so let them through" arm any more:
    // that branch is what let an anonymous caller take a fresh install over, and the first-run write
    // path is `POST /api/setup`, which commits nothing until a code is confirmed.
    require_admin(&req, &state)?;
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
    let root_path = match body.root_path.as_deref() {
        Some(value) => Some(validated_root_path(value)?),
        None => None,
    };
    // Protected folders are normalized (and deduped/sorted) up front like `rootPath`: one bad
    // entry rejects the whole body before anything is written, and names the offending entry.
    // The folder password's length cap is enforced here, before hashing: a password that could
    // be set but never verified (over the cap) would lock the admin out of their own folders.
    if body
        .folder_password
        .as_deref()
        .is_some_and(|password| password.len() > MAX_FOLDER_PASSWORD_LEN)
    {
        return Err(ApiError::bad_request(format!(
            "文件夹口令过长，最多 {MAX_FOLDER_PASSWORD_LEN} 字节"
        )));
    }
    let protected_folders = match body.protected_folders.as_deref() {
        Some(entries) => {
            let mut normalized = Vec::with_capacity(entries.len());
            for entry in entries {
                // A blank entry is rejected, not normalized: `normalize_path("")` is `"/"`,
                // which would silently turn a stray blank line into "protect everything" —
                // the load path drops blanks for exactly this reason.
                if entry.trim().is_empty() {
                    return Err(ApiError::bad_request(format!(
                        "受保护文件夹路径无效：{entry:?}（空条目）"
                    )));
                }
                normalized.push(normalize_path(entry).map_err(|error| {
                    ApiError::bad_request(format!("受保护文件夹路径无效：{entry}（{error}）"))
                })?);
            }
            normalized.sort();
            normalized.dedup();
            Some(normalized)
        }
        None => None,
    };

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
    if let Some(value) = root_path {
        settings.root_path = value;
    }
    // The switch is presentation, not a credential: an admin may close their own site, and that
    // must never invalidate the OneDrive authorization the way a new client secret does.
    if let Some(value) = body.public_access {
        settings.public_access = value;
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
    // Folder protection is deliberately absent from `credentials_changed` below: neither field
    // is an Azure credential, so changing them must not drop the refresh token or force a
    // re-authorization. A new password hashes here and bumps the version, which is what revokes
    // every unlock cookie minted under the old password.
    if let Some(value) = protected_folders {
        settings.protected_folders = value;
    }
    if let Some(password) = SettingsBody::keep_if_empty(body.folder_password) {
        settings.folder_password_hash = hash_folder_password(&password);
        settings.folder_password_version = current
            .folder_password_version
            .checked_add(1)
            .ok_or_else(|| ApiError::internal("文件夹口令版本号已溢出"))?;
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
    if credentials_changed {
        // The old table names the previous registration's drive: drop
        // it before anything can serve it under the new credentials.
        state.search_index.invalidate();
    }
    if credentials_changed || settings.root_path != current.root_path {
        kick_search_index(&state).await;
    }

    Ok(no_store(HttpResponse::Ok()).json(SettingsView::new(&settings)))
}

/// Deliberately **no** `Debug`, like [`MigrateBody`]: the body is the visitor's folder password.
#[derive(Deserialize)]
pub struct UnlockBody {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub password: String,
}

/// Whether folder protection is in force at all: a password must be set *and* the list non-empty.
///
/// Either one alone locks nothing — a list with no password could never be unlocked, and a
/// password with no list guards no directory. This is the fail-open direction the spec chooses
/// deliberately: protection is opt-in by configuring both halves.
fn folder_lock_active(settings: &Settings) -> bool {
    !settings.folder_password_hash.is_empty() && !settings.protected_folders.is_empty()
}

/// Whether this request carries a live global unlock: protection active, a well-formed unlock
/// cookie, and its version equal to the current folder-password version. Changing the password
/// bumps the version, revoking every cookie minted before the change; changing only the list
/// does not, and unlocked visitors stay unlocked — the cookie proves knowledge of the one
/// password, not membership of any particular folder.
fn folder_unlocked(req: &HttpRequest, state: &AppState, settings: &Settings) -> bool {
    folder_lock_active(settings)
        && req
            .cookie(UNLOCK_COOKIE)
            .and_then(|cookie| verify_unlock(&state.secret, cookie.value(), unix_now()))
            .is_some_and(|payload| payload.ver == settings.folder_password_version)
}

/// `POST /api/unlock`: verifies the unified folder password for the nearest protected ancestor
/// of `path`.
///
/// The target directory is always resolved server-side (`nearest_protected`), so a caller cannot
/// unlock a directory that is not protected, and a miss — no password set, or no protected
/// ancestor — answers 404 without a credential ever being checked (and without a rate-limit
/// failure being recorded). A correct password mints the *global* unlock cookie (see
/// [`folder_unlocked`]): one password opens every protected folder for 7 days. No Graph request
/// is made on this path any more.
#[post("/api/unlock")]
pub async fn unlock(
    req: HttpRequest,
    state: web::Data<AppState>,
    body: web::Json<UnlockBody>,
) -> Result<HttpResponse, ApiError> {
    // A read: unlocking answers a directory's lock, which `publicAccess` governs like any other read.
    require_read(&req, &state)?;
    // Rate-limited exactly like the other credential checks: the attempt is counted by the
    // caller's peer address before any password work, a wrong guess is recorded against both the
    // address and the instance-wide budget, and a success clears only the address (the global
    // budget is never cleared by success, so the shared limit cannot be laundered).
    let scope = peer_scope(&req);
    let now = unix_now();
    if !state.auth_rate_limiter.allow_attempt(&scope, now) {
        return Err(ApiError::rate_limited("尝试次数过多，请稍后再试"));
    }
    let path = normalize_path(&body.path)
        .map_err(|error| ApiError::bad_request(format!("路径无效：{error}")))?;

    let settings = settings_snapshot(&state).await;
    let Some(locked) = folder_lock_active(&settings)
        .then(|| crate::web::guard::nearest_protected(&path, &settings.protected_folders))
        .flatten()
    else {
        return Err(ApiError::not_found("该目录没有设置密码"));
    };

    if !verify_folder_password(&body.password, &settings.folder_password_hash) {
        record_failure(&state, &scope, now);
        return Err(ApiError::forbidden("密码错误"));
    }

    state.auth_rate_limiter.record_success(&scope);
    Ok(HttpResponse::Ok()
        .cookie(unlock_cookie(
            &state,
            &req,
            settings.folder_password_version,
        ))
        .json(json!({ "path": locked })))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MeResponse {
    /// The caller holds a valid, current-version admin session.
    admin_authenticated: bool,
    /// `publicAccess || adminAuthenticated`: whether file reads will be served at all.
    can_read: bool,
}

#[get("/api/me")]
pub async fn me(req: HttpRequest, state: web::Data<AppState>) -> Result<HttpResponse, ApiError> {
    let is_admin = admin_authenticated(&req, &state);
    Ok(HttpResponse::Ok().json(MeResponse {
        admin_authenticated: is_admin,
        can_read: is_admin || public_access(&state),
    }))
}

/// Maps a Graph failure onto the shared envelope. Shared by every Graph-backed handler.
///
/// - `NotFound` → 404 `not_found`: the item or directory is gone.
/// - `Unauthorized` → 500 `reauthorize`: the refresh token was rejected; the UI must ask for a new
///   authorization. Never a 401 — the browser treats 401 as "the site session is gone" and bounces
///   to the site-password screen, which cannot fix a dead refresh token.
/// - `NotConfigured` → 503 `unconfigured`: no OneDrive authorization has been stored yet, so nothing was
///   asked of Graph and no retry can help until an admin connects the drive.
/// - `Upstream(detail)` → 502 `upstream`: Graph answered with an error; `detail` is passed through, and
///   this one *is* worth a retry (a throttle, a Graph 5xx). Never collapse it into `unconfigured`: `upstream`
///   is the code for every 5xx, so the distinction has to live here rather than in the client.
pub(crate) fn graph_error(error: GraphError) -> ApiError {
    match error {
        GraphError::NotFound => ApiError::not_found("资源不存在"),
        GraphError::Unauthorized => ApiError::reauthorize("OneDrive 授权已失效，请重新授权"),
        GraphError::NotConfigured => ApiError::unconfigured("OneDrive 尚未授权"),
        GraphError::Upstream(detail) => ApiError::upstream(format!("上游请求失败：{detail}")),
    }
}

/// The `progress` field of a media item: how far into the file playback had reached.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProgressDto {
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
    ///
    /// `is_admin` is a decision *this request* makes, not a property of the cached body: the list
    /// cache holds a `ListResult` (item metadata, no progress), and every render resolves progress
    /// afresh. A page cached by an admin's request is therefore still safe to serve to a public
    /// visitor, and a page cached by a public request still yields progress to the admin.
    /// `progress` is `null` for everyone else, which is what keeps a public listing from leaking what
    /// the owner watched and how far they got.
    fn listed(
        path: String,
        result: &ListResult,
        store: &crate::store::Store,
        is_admin: bool,
    ) -> Result<Self, ApiError> {
        let items = filter_hidden(result.items.clone());
        let progress = if is_admin {
            page_progress(store, &items)?
        } else {
            HashMap::new()
        };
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

/// The protected ancestor locking `path` for this request, under one settings snapshot.
///
/// `None` covers all three open cases — protection inactive, the visitor globally unlocked, and
/// no protected ancestor — so callers have a single check. The snapshot is taken by the caller
/// (one read per request, shared with the root where the handler needs it too).
fn locked_ancestor(
    req: &HttpRequest,
    state: &AppState,
    settings: &Settings,
    path: &str,
) -> Option<String> {
    if !folder_lock_active(settings) {
        return None;
    }
    let unlocked = folder_unlocked(req, state, settings);
    crate::web::guard::locked_at(path, &settings.protected_folders, unlocked)
}

#[get("/api/list")]
pub async fn list(
    req: HttpRequest,
    state: web::Data<AppState>,
    query: web::Query<ListQuery>,
) -> Result<HttpResponse, ApiError> {
    // `publicAccess || adminAuthenticated`, and the answer decides whether the page carries the
    // admin's playback positions (see `ListResponse::listed`).
    let is_admin = require_read(&req, &state)?;
    let raw = if query.path.is_empty() {
        "/"
    } else {
        &query.path
    };
    let path =
        normalize_path(raw).map_err(|error| ApiError::bad_request(format!("路径无效：{error}")))?;
    // One settings snapshot serves both the root and the lock decision.
    let settings = settings_snapshot(&state).await;
    let root = settings.root_path.clone();

    // The lock check comes first: a locked directory must not be served from the list cache,
    // and the decision is now a pure in-memory check against the admin's list, so there is no
    // probe failure to swallow (or to fail open on).
    if let Some(locked_at) = locked_ancestor(&req, &state, &settings, &path) {
        return Ok(HttpResponse::Ok().json(ListResponse::locked(path, locked_at)));
    }

    // The Graph call and the list-cache key use the real path under the configured root, so a
    // root change can never serve the previous root's listing under the same virtual path. The
    // response below keeps the virtual `path` (and any `lockedAt` above is virtual too).
    let real = join_root(&root, &path);
    let result = match state.caches.lists.get(&real).await {
        Some(cached) => cached,
        None => {
            let fetched = state
                .graph
                .list_children(&real)
                .await
                .map_err(graph_error)?;
            let fetched = Arc::new(fetched);
            state
                .caches
                .lists
                .insert(real.clone(), Arc::clone(&fetched))
                .await;
            fetched
        }
    };
    Ok(HttpResponse::Ok().json(ListResponse::listed(path, &result, &state.store, is_admin)?))
}

/// One page of search hits is capped at the listing's own cap: the same
/// 2000 the directory view truncates at, so the UI copy stays honest.
const SEARCH_MAX_RESULTS: usize = 2000;
/// A search term longer than this is a pasted document, not a query.
const SEARCH_MAX_QUERY_CHARS: usize = 200;

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    pub q: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SearchItemDto {
    pub id: String,
    pub name: String,
    pub kind: ItemKind,
    pub size: Option<u64>,
    pub modified: Option<String>,
    pub path: String,
    pub progress: Option<ProgressDto>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SearchResponse {
    pub ready: bool,
    pub building: bool,
    pub error: Option<String>,
    pub items: Vec<SearchItemDto>,
    pub truncated: bool,
    pub index_complete: bool,
}

/// `GET /api/search?q=…`: whole-drive name search over the background
/// index (see `search_index`). The index is the owner's crawl, so lock
/// visibility is re-decided here per visitor: a file under a directory
/// this visitor has not unlocked never reaches the response, and a
/// folder's own lock hides only its contents, never the folder.
#[get("/api/search")]
pub async fn search(
    req: HttpRequest,
    state: web::Data<AppState>,
    query: web::Query<SearchQuery>,
) -> Result<HttpResponse, ApiError> {
    let is_admin = require_read(&req, &state)?;
    let term = query.q.clone().unwrap_or_default();
    let term = term.trim();
    if term.is_empty() {
        return Err(ApiError::bad_request("搜索关键词不能为空"));
    }
    if term.chars().count() > SEARCH_MAX_QUERY_CHARS {
        return Err(ApiError::bad_request("搜索关键词过长"));
    }
    // One settings snapshot for the root and the per-request lock verdict below.
    let settings = settings_snapshot(&state).await;
    let root = settings.root_path.clone();
    let index = Arc::clone(&state.search_index);
    let mut snap = index.snapshot();
    if snap.root != root || !snap.ready {
        index.kick(
            Arc::clone(&state.graph),
            Arc::clone(&state.caches),
            root.clone(),
        );
        snap = index.snapshot();
        if snap.root != root || !snap.ready {
            // Building (or just kicked and not yet flagged): say so and
            // let the client poll. A recorded failure with nothing in
            // flight is reported as the error instead of "building".
            let building = snap.building || snap.failed.is_none();
            return Ok(HttpResponse::Ok().json(SearchResponse {
                ready: false,
                building,
                error: snap.failed.clone(),
                items: Vec::new(),
                truncated: false,
                index_complete: false,
            }));
        }
    }

    // The lock verdict is computed once per request: whether protection is active, and whether
    // this visitor holds the global unlock. Every per-parent decision below is then pure memory.
    let active = folder_lock_active(&settings);
    let unlocked = folder_unlocked(&req, &state, &settings);
    let needle = term.to_lowercase();
    // Both kinds check the parent chain (see `lock_allows_file`): locks
    // live on directories, so a file's own path probe would only buy an
    // uncacheable Graph round-trip. Decisions memoize per parent for
    // this request, and the scan stops one past the cap — entries are
    // path-sorted, so the first 2000 allowed are the answer either way.
    let mut locked_by_parent: HashMap<String, bool> = HashMap::new();
    let mut matched: Vec<crate::search_index::SearchEntry> = Vec::new();
    let mut truncated = false;
    for entry in snap.entries.iter() {
        if !name_matches(&entry.name, &needle) {
            continue;
        }
        let parent = parent_of(&entry.path);
        let locked = match locked_by_parent.get(&parent) {
            Some(locked) => *locked,
            None => {
                let locked = active
                    && crate::web::guard::locked_at(&parent, &settings.protected_folders, unlocked)
                        .is_some();
                locked_by_parent.insert(parent, locked);
                locked
            }
        };
        let allowed = if entry.kind == ItemKind::Folder {
            lock_allows_folder(entry, locked)
        } else {
            lock_allows_file(entry, locked)
        };
        if allowed {
            matched.push(entry.clone());
            if matched.len() > SEARCH_MAX_RESULTS {
                truncated = true;
                break;
            }
        }
    }
    // The root may have changed while the (now short) probe loop ran:
    // never answer from the previous root's table.
    let now_root = root_path(&state).await;
    if now_root != root {
        index.kick(
            Arc::clone(&state.graph),
            Arc::clone(&state.caches),
            now_root,
        );
        return Ok(HttpResponse::Ok().json(SearchResponse {
            ready: false,
            building: true,
            error: None,
            items: Vec::new(),
            truncated: false,
            index_complete: false,
        }));
    }
    matched.truncate(SEARCH_MAX_RESULTS);

    // Playback positions ride along for the admin, exactly as `listed`.
    let progress = if is_admin {
        let as_items: Vec<Item> = matched
            .iter()
            .map(|entry| Item {
                id: entry.id.clone(),
                name: entry.name.clone(),
                kind: entry.kind,
                size: entry.size,
                modified: entry.modified.clone(),
            })
            .collect();
        page_progress(&state.store, &as_items)?
    } else {
        HashMap::new()
    };
    let items = matched
        .into_iter()
        .map(|entry| {
            let item_progress = if is_media(entry.kind) {
                progress.get(&entry.id).copied().map(ProgressDto::from)
            } else {
                None
            };
            SearchItemDto {
                id: entry.id.clone(),
                name: entry.name.clone(),
                kind: entry.kind,
                size: entry.size,
                modified: entry.modified.clone(),
                path: entry.path.clone(),
                progress: item_progress,
            }
        })
        .collect();

    Ok(HttpResponse::Ok().json(SearchResponse {
        ready: true,
        building: snap.building,
        error: snap.failed.clone(),
        items,
        truncated,
        index_complete: snap.complete,
    }))
}

/// `POST /api/search/refresh`: force the next index build now (the
/// ten-minute loop merged into any build already running) and report
/// the state the UI should poll against.
#[post("/api/search/refresh")]
pub async fn search_refresh(
    req: HttpRequest,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    require_read(&req, &state)?;
    let root = root_path(&state).await;
    state.search_index.kick(
        Arc::clone(&state.graph),
        Arc::clone(&state.caches),
        root.clone(),
    );
    let snap = state.search_index.snapshot();
    let building = snap.building || snap.root != root || !snap.ready || snap.failed.is_none();
    Ok(HttpResponse::Ok().json(SearchResponse {
        ready: snap.ready && snap.root == root,
        building,
        error: snap.failed.clone(),
        items: Vec::new(),
        truncated: false,
        index_complete: snap.complete,
    }))
}

/// The path of a single file, resolved for every content endpoint.
///
/// The order is fixed and security-relevant: session, then normalization, then the lock check.
/// The (pure, in-memory) lock check runs before any Graph content call.
///
/// The return value is the real, root-joined path: callers use it only for Graph requests, the
/// extension (mime) and the basename, and must never echo it to the frontend — response paths
/// always use the normalized virtual value.
async fn file_path(
    req: &HttpRequest,
    state: &AppState,
    query_path: &str,
) -> Result<String, ApiError> {
    require_read(req, state)?;
    let requested = if query_path.is_empty() {
        "/"
    } else {
        query_path
    };
    let path = normalize_path(requested)
        .map_err(|error| ApiError::bad_request(format!("路径无效：{error}")))?;
    // One settings snapshot serves both the root and the lock decision.
    let settings = settings_snapshot(state).await;
    let root = settings.root_path.clone();

    if let Some(locked_at) = locked_ancestor(req, state, &settings, &path) {
        return Err(ApiError::locked(locked_at));
    }
    Ok(join_root(&root, &path))
}

/// The presigned download URL of `path`, cached for 45 minutes as the CDN URLs stay valid for
/// about an hour. Concurrent callers share one Graph request. `path` is a real, root-joined path
/// and is itself the cache key, so the previous root's URLs are never served after a root change.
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
        // The saved name comes from the raw query path: `path` is the real, root-joined path
        // (lowercased), so using it here would rename `MyVideo.MP4` to `myvideo.mp4`. An attachment
        // is never rendered, so the CDN's own type is left alone and no policy is attached.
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
    require_admin(&req, &state)?;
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

    /// A corrupt `meta:admin_session_version` must reject every cookie, including an unexpired
    /// `ver: 0` one: no version can match a value we cannot read.
    #[actix_web::test]
    async fn a_corrupt_session_version_rejects_a_version_zero_cookie() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path());
        state
            .store
            .set_str("meta:admin_session_version", "not-a-number")
            .expect("corrupt the version");

        let token = sign_session(&state.secret, unix_now() + 60, 0);
        assert!(
            !admin_authenticated(&session_request(&token), &state),
            "a ver:0 cookie authenticated against a corrupt version"
        );

        // Not any other version either, and the gate agrees with the raw check — and both answer 500,
        // not 401: "we cannot say which version is current" is a server fault, so the admin gate says
        // so rather than pretending the caller simply is not logged in.
        for ver in [1, 7] {
            let token = sign_session(&state.secret, unix_now() + 60, ver);
            let req = session_request(&token);
            assert!(
                !admin_authenticated(&req, &state),
                "a ver:{ver} cookie authenticated against a corrupt version"
            );
            assert!(!session_cookie_valid(&req, &state));
            let error = require_admin(&req, &state).expect_err("a corrupt version must refuse");
            assert_eq!(
                error.status_code(),
                actix_web::http::StatusCode::INTERNAL_SERVER_ERROR
            );
            // A read on a *public* instance still succeeds: `publicAccess` needs no session at all,
            // so a broken counter cannot take a public site's reads down with it.
            assert!(!require_read(&req, &state).unwrap());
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

        // The request only supplies the cookie flags for minting; its own cookie is irrelevant.
        let req = actix_web::test::TestRequest::post()
            .uri("/api/login")
            .to_http_request();
        let cookie =
            session_cookie(&state, &req).expect("a virgin instance mints a session cookie");
        let req = session_request(cookie.value());
        assert!(session_cookie_valid(&req, &state));
        assert_eq!(admin_session_version(&req, &state).unwrap(), 0);
        assert!(admin_authenticated(&req, &state));
        assert_eq!(require_admin(&req, &state).unwrap(), 0);
    }

    /// `require_read` fails closed while a settings write is in flight: a half-applied write must not
    /// be read as "public", and the very next request after the publish sees the committed value.
    #[actix_web::test]
    async fn public_access_fails_closed_during_a_settings_write() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path());
        state.settings.write().await.public_access = true;
        let req = session_request("no-such-cookie");
        assert!(!require_read(&req, &state).unwrap());

        let guard = state.settings.write().await;
        assert!(
            !public_access(&state),
            "a held write lock must not read as an open site"
        );
        // And the gate agrees: closed, and the caller is not the admin, so it refuses.
        assert_eq!(
            require_read(&req, &state).unwrap_err().status_code(),
            actix_web::http::StatusCode::UNAUTHORIZED
        );
        drop(guard);
        assert!(!require_read(&req, &state).unwrap());
    }

    /// A private instance refuses an anonymous read; an admin session opens it. The switch is only
    /// consulted when the session is absent, so a public instance's admin still counts as the admin.
    #[actix_web::test]
    async fn require_read_reports_whether_the_caller_is_the_admin() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path());
        let anonymous = session_request("no-such-cookie");
        let admin = session_request(&sign_session(&state.secret, unix_now() + 60, 0));

        state.settings.write().await.public_access = false;
        assert!(require_read(&anonymous, &state).is_err());
        assert!(require_read(&admin, &state).unwrap());

        state.settings.write().await.public_access = true;
        assert!(!require_read(&anonymous, &state).unwrap());
        assert!(require_read(&admin, &state).unwrap());
    }

    #[test]
    fn redirect_uri_validation_accepts_https_and_loopback_http_urls() {
        for good in [
            "https://drive.example/api/auth/callback",
            "https://drive.example:8443/cb?x=1#frag",
            "http://localhost:8080/api/auth/callback",
            "http://127.0.0.1:3000/cb",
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
            "http://localhost.example/cb",
            "http://127.0.0.1.example/cb",
            "http://[::1]:8080/cb",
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

    /// `graph_error` is the single place a `GraphError` becomes a wire answer, and its two 5xx-ish arms
    /// must stay distinguishable: `NotConfigured` means "no OneDrive token has ever been stored" and gets
    /// its own 503 `unconfigured` (the SPA sends the visitor to the admin), while `Upstream` is a real
    /// Graph failure and stays 502 `upstream` (the SPA offers a retry). Collapsing them told a visitor
    /// with a merely throttled drive that no OneDrive was connected, and offered no way to retry.
    #[test]
    fn graph_error_keeps_an_unconfigured_drive_apart_from_an_upstream_failure() {
        let unconfigured = graph_error(GraphError::NotConfigured);
        assert_eq!(
            unconfigured.status_code(),
            actix_web::http::StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(unconfigured.code, "unconfigured");
        // 502 would collide with `upstream`; 403/409 would be rewritten by the SPA's status map.
        assert_ne!(
            unconfigured.status_code(),
            actix_web::http::StatusCode::BAD_GATEWAY
        );

        let upstream = graph_error(GraphError::Upstream(
            "graph returned 429: TooManyRequests".to_string(),
        ));
        assert_eq!(
            upstream.status_code(),
            actix_web::http::StatusCode::BAD_GATEWAY
        );
        assert_eq!(upstream.code, "upstream");
        // The Graph detail is passed through, which is what makes 502 the retryable arm.
        assert!(upstream.message.contains("429"));
    }
}
