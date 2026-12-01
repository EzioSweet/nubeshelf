use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use actix_web::cookie::{time, Cookie, CookieBuilder, SameSite};
use actix_web::{get, post, web, HttpRequest, HttpResponse, ResponseError};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::RwLockReadGuard;

use crate::graph::REFRESH_TOKEN_KEY;
use crate::store::{Settings, StreamMode};
use crate::web::cookies::{sign_session, verify_session, COOKIE_TTL_SECS, SESSION_COOKIE};
use crate::AppState;

const DEFAULT_TENANT: &str = "organizations";

#[derive(Debug)]
pub struct ApiError {
    status: actix_web::http::StatusCode,
    code: &'static str,
    message: String,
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

    /// 400 has no dedicated code in the shared vocabulary, so it reports as `internal`.
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(
            actix_web::http::StatusCode::BAD_REQUEST,
            "internal",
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
        HttpResponse::build(self.status).json(json!({
            "error": { "code": self.code, "message": self.message }
        }))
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

fn session_cookie(state: &AppState, req: &HttpRequest) -> Cookie<'static> {
    CookieBuilder::new(
        SESSION_COOKIE,
        sign_session(&state.secret, unix_now().saturating_add(COOKIE_TTL_SECS)),
    )
    .path("/")
    .http_only(true)
    .same_site(SameSite::Lax)
    .secure(connection_is_https(req))
    .max_age(time::Duration::seconds(COOKIE_TTL_SECS))
    .finish()
}

fn cleared_session_cookie(req: &HttpRequest) -> Cookie<'static> {
    CookieBuilder::new(SESSION_COOKIE, "")
        .path("/")
        .http_only(true)
        .same_site(SameSite::Lax)
        .secure(connection_is_https(req))
        .max_age(time::Duration::seconds(0))
        .finish()
}

/// An empty site password opens the site; otherwise the signed `session` cookie must be valid.
pub fn session_ok(req: &HttpRequest, state: &AppState) -> bool {
    let settings: RwLockReadGuard<'_, Settings> = match state.settings.try_read() {
        Ok(settings) => settings,
        // A write is in flight: fail closed rather than read a half-applied password.
        Err(_) => return false,
    };
    if settings.site_password.is_empty() {
        return true;
    }
    req.cookie(SESSION_COOKIE)
        .and_then(|cookie| verify_session(&state.secret, cookie.value(), unix_now()).map(|_| ()))
        .is_some()
}

/// Length-independent comparison so a wrong site password cannot be narrowed down by timing.
fn constant_time_eq(left: &str, right: &str) -> bool {
    let left = left.as_bytes();
    let right = right.as_bytes();
    let mut diff = left.len() ^ right.len();
    for index in 0..left.len().max(right.len()) {
        let a = left.get(index).copied().unwrap_or_default();
        let b = right.get(index).copied().unwrap_or_default();
        diff |= usize::from(a ^ b);
    }
    diff == 0
}

async fn settings_snapshot(state: &AppState) -> Settings {
    state.settings.read().await.clone()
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
        setup_required: !authorized,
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
    pub tenant: String,
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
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
    // `session_ok` is already true whenever no site password is configured, so this single check
    // both keeps a fresh install open and refuses to let anyone but the logged-in site owner
    // replace a password that is already set while the site is still unauthorized.
    if !session_ok(&req, &state) {
        return Err(ApiError::forbidden("请先登录后再修改初始化设置"));
    }
    if body.client_id.trim().is_empty() {
        return Err(ApiError::bad_request("Client ID 不能为空"));
    }

    let stream_mode = StreamMode::parse(&body.stream_mode).unwrap_or(StreamMode::Redirect);
    let settings = Settings {
        site_title: body.site_title,
        site_password: body.site_password,
        stream_mode,
        site_logo: body.site_logo,
        tenant: if body.tenant.is_empty() {
            DEFAULT_TENANT.to_string()
        } else {
            body.tenant
        },
        client_id: body.client_id,
        client_secret: body.client_secret,
        redirect_uri: body.redirect_uri,
    };
    settings
        .save(&state.store)
        .map_err(|error| ApiError::internal(format!("保存设置失败：{error}")))?;
    *state.settings.write().await = settings.clone();
    state.tokens.update_settings(&settings);

    let mut response = HttpResponse::Ok();
    if !settings.site_password.is_empty() {
        response.cookie(session_cookie(&state, &req));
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
    if !constant_time_eq(&body.password, &settings.site_password) {
        return Err(ApiError::unauthorized("口令错误"));
    }
    Ok(HttpResponse::Ok()
        .cookie(session_cookie(&state, &req))
        .json(json!({ "ok": true })))
}

#[post("/api/logout")]
pub async fn logout(req: HttpRequest) -> Result<HttpResponse, ApiError> {
    Ok(HttpResponse::Ok()
        .cookie(cleared_session_cookie(&req))
        .json(json!({ "ok": true })))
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
