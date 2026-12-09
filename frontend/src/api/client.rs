//! The only place the frontend talks HTTP.
//!
//! Everything is same-origin: the SPA is served by the same binary that answers these calls, so
//! there is no base URL to configure and no CORS. Every failure — envelope, transport, body
//! parsing — leaves here as an [`ApiError`], so no caller learns a second failure shape.

use std::fmt;

use gloo_net::http::Response;
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::types::{Config, MeResponse};

/// The HTTP methods the API uses. `HEAD`/`PATCH` have no endpoint, so they are not offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Delete,
}

impl Method {
    fn to_gloo(self) -> gloo_net::http::Method {
        match self {
            Method::Get => gloo_net::http::Method::GET,
            Method::Post => gloo_net::http::Method::POST,
            Method::Put => gloo_net::http::Method::PUT,
            Method::Delete => gloo_net::http::Method::DELETE,
        }
    }
}

/// An API failure: the backend's stable `code`, its human-readable `message`, and the HTTP
/// `status` (`0` when no response ever arrived). Branch on `code`, never on the message: a 401
/// and a 403 both mean "not allowed" and share `unauthorized`, while a locked directory is a
/// 403 whose code is `locked`. Unknown codes are carried verbatim — a backend that adds one
/// must reach this build's UI as itself, not collapsed to a status guess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    pub code: String,
    pub message: String,
    pub status: u16,
}

impl ApiError {
    fn new(code: impl Into<String>, message: impl Into<String>, status: u16) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            status,
        }
    }

    /// A transport failure: no response arrived, so there is no status to report.
    fn network(message: String) -> Self {
        Self::new("upstream", message, 0)
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

/// Builds a same-origin API URL with an encoded query.
///
/// Encoding is the WHATWG `application/x-www-form-urlencoded` serializer (what JS
/// `URLSearchParams` does): space becomes `+`, and `#`, `%`, `+`, `/` and non-ASCII are
/// percent-encoded, so a name like `相册/100% #1.mp4` survives the trip and reaches the
/// backend's query decoder intact. A `None` value — or an empty one, matching the old client's
/// treatment of `""` — leaves the parameter out entirely. Order follows the slice.
pub fn api_url(path: &str, params: &[(&str, Option<String>)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in params {
        if let Some(value) = value {
            if !value.is_empty() {
                serializer.append_pair(key, value);
            }
        }
    }
    let query = serializer.finish();
    if query.is_empty() {
        path.to_string()
    } else {
        format!("{path}?{query}")
    }
}

/// The fallback `code` for a status whose body carried none — byte-for-byte the old client's
/// `CODE_BY_STATUS`, including the codeless-503 reading (`upstream`: a reverse proxy's error
/// page says nothing about OneDrive, and retry is the right advice for it; the backend's own
/// 503 carries `unconfigured` in its envelope, which [`parse_error_body`] prefers).
fn code_for_status(status: u16) -> &'static str {
    match status {
        400 => "bad_request",
        401 | 403 => "unauthorized",
        404 => "not_found",
        413 => "too_large",
        500 => "internal",
        502 | 503 => "upstream",
        _ if (400..500).contains(&status) => "bad_request",
        _ => "internal",
    }
}

/// Reads an error response body into an [`ApiError`], whatever the body happens to contain.
///
/// The server envelope (`{"error":{"code":…,"message":…}}`) wins per field: a non-empty
/// `code`/`message` is taken verbatim, including codes this build has never heard of. Anything
/// else — an HTML proxy page, an empty body, JSON of another shape — falls back to the
/// status-derived code and a generic message. No parse error ever escapes from here.
pub fn parse_error_body(status: u16, body: &str) -> ApiError {
    let mut code = code_for_status(status).to_string();
    let mut message = format!("请求失败（{status}）");
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(body) {
        if let Some(error) = value.get("error").filter(|error| error.is_object()) {
            if let Some(server_code) = error
                .get("code")
                .and_then(serde_json::Value::as_str)
                .filter(|code| !code.is_empty())
            {
                code = server_code.to_string();
            }
            if let Some(server_message) = error
                .get("message")
                .and_then(serde_json::Value::as_str)
                .filter(|message| !message.is_empty())
            {
                message = server_message.to_string();
            }
        }
    }
    ApiError {
        code,
        message,
        status,
    }
}

/// Serializes a request body. The one place body-serialization failure becomes an `ApiError`
/// (`internal`, status 500) instead of a panic in a call site.
pub(crate) fn json_body<T: Serialize>(value: &T) -> Result<String, ApiError> {
    serde_json::to_string(value)
        .map_err(|error| ApiError::new("internal", format!("请求序列化失败：{error}"), 500))
}

fn parse_failed(status: u16, error: serde_json::Error) -> ApiError {
    ApiError::new("internal", format!("响应解析失败：{error}"), status)
}

/// Decodes a successful body. A 204 — or any empty body — is the `null` case, mirroring the old
/// client: it decodes as `None` for an `Option<T>` target and as an `internal` parse failure
/// for a concrete one (no endpoint in this API answers empty today). A malformed JSON body is
/// also `internal`, but keeps the response's own status.
pub(crate) fn decode_success<T: DeserializeOwned>(status: u16, text: &str) -> Result<T, ApiError> {
    if status == 204 || text.is_empty() {
        return serde_json::from_str::<T>("null").map_err(|error| parse_failed(status, error));
    }
    serde_json::from_str::<T>(text).map_err(|error| parse_failed(status, error))
}

/// The transport half of every call: issue the request with `credentials: same-origin`, and
/// turn any failure into an [`ApiError`]. A non-2xx answer is read as text and handed to
/// [`parse_error_body`]; a network failure is `upstream` with status `0`.
async fn send(method: Method, path: &str, body: Option<String>) -> Result<Response, ApiError> {
    let builder = gloo_net::http::RequestBuilder::new(path)
        .method(method.to_gloo())
        .credentials(web_sys::RequestCredentials::SameOrigin);
    let request = match body {
        Some(body) => builder
            .header("Content-Type", "application/json")
            .body(body),
        None => builder.build(),
    }
    .map_err(|error| ApiError::network(format!("网络请求失败：{error}")))?;
    let response = request
        .send()
        .await
        .map_err(|error| ApiError::network(format!("网络请求失败：{error}")))?;
    if !response.ok() {
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|error| ApiError::network(format!("网络请求失败：{error}")))?;
        return Err(parse_error_body(status, &text));
    }
    Ok(response)
}

/// Issues a request and parses the JSON body. `body` is the already-serialized JSON text
/// (see [`json_body`]); `None` sends no body and no content type.
pub async fn request<T: DeserializeOwned>(
    method: Method,
    path: &str,
    body: Option<String>,
) -> Result<T, ApiError> {
    let response = send(method, path, body).await?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| ApiError::network(format!("网络请求失败：{error}")))?;
    decode_success(status, &text)
}

/// Issues a request and returns the body as text — for `/api/raw`, whose answer is a file's
/// bytes rather than JSON. Shares [`send`] with [`request`], so the cookie policy and the
/// error envelope are literally the same code.
pub async fn request_text(method: Method, path: &str) -> Result<String, ApiError> {
    let response = send(method, path, None).await?;
    response
        .text()
        .await
        .map_err(|error| ApiError::network(format!("网络请求失败：{error}")))
}

/// The `{"ok":true}` answer of the endpoints that have nothing else to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct OkResponse {
    pub ok: bool,
}

/// `GET /api/config`: the site's public shape, and the input to the landing decision.
pub async fn get_config() -> Result<Config, ApiError> {
    request(Method::Get, "/api/config", None).await
}

/// `GET /api/me`: whether this browser holds a valid session, and whether one is needed.
/// Public like `/api/config` — it answers 200 rather than 401, so the landing guard can call
/// it before anyone has credentials.
pub async fn get_me() -> Result<MeResponse, ApiError> {
    request(Method::Get, "/api/me", None).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_url_encodes_special_characters() {
        // Brief-verbatim case.
        let url = api_url("/api/list", &[("path", Some("/相册/100% #1.mp4".into()))]);
        assert_eq!(
            url,
            "/api/list?path=%2F%E7%9B%B8%E5%86%8C%2F100%25+%231.mp4"
        );
        // `+` is data, not a space: it must be escaped, while a real space becomes `+`.
        assert_eq!(
            api_url("/api/stream", &[("path", Some("a+b c#d%e".into()))]),
            "/api/stream?path=a%2Bb+c%23d%25e"
        );
    }

    #[test]
    fn api_url_omits_absent_and_empty_params() {
        assert_eq!(api_url("/api/config", &[]), "/api/config");
        assert_eq!(
            api_url(
                "/api/list",
                &[("path", Some("/a".into())), ("download", None)]
            ),
            "/api/list?path=%2Fa"
        );
        assert_eq!(
            api_url(
                "/api/list",
                &[
                    ("path", Some("/a".into())),
                    ("download", Some(String::new()))
                ]
            ),
            "/api/list?path=%2Fa"
        );
        assert_eq!(
            api_url("/api/list", &[("download", Some(String::new()))]),
            "/api/list"
        );
        // Order is the slice's order, and both halves are encoded.
        assert_eq!(
            api_url(
                "/api/raw",
                &[
                    ("path", Some("/a.txt".into())),
                    ("download", Some("1".into()))
                ]
            ),
            "/api/raw?path=%2Fa.txt&download=1"
        );
    }

    #[test]
    fn parse_error_body_prefers_the_server_envelope() {
        // Brief-verbatim cases: a code this build has never heard of survives verbatim, and a
        // proxy's HTML page falls back to the status map.
        let error = parse_error_body(
            409,
            r#"{"error":{"code":"future_code","message":"新错误"}}"#,
        );
        assert_eq!((error.code.as_str(), error.status), ("future_code", 409));
        assert_eq!(error.message, "新错误");
        let proxy = parse_error_body(502, "<html>Bad Gateway</html>");
        assert_eq!((proxy.code.as_str(), proxy.status), ("upstream", 502));
        // A coded 503 keeps the backend's `unconfigured` over the codeless-503 fallback.
        let unconfigured = parse_error_body(
            503,
            r#"{"error":{"code":"unconfigured","message":"OneDrive 尚未授权"}}"#,
        );
        assert_eq!(unconfigured.code, "unconfigured");
        // Envelope fields fall back independently: each empty or missing half keeps its fallback.
        let no_code = parse_error_body(404, r#"{"error":{"code":"","message":"没找到"}}"#);
        assert_eq!(
            (no_code.code.as_str(), no_code.message.as_str()),
            ("not_found", "没找到")
        );
        let no_message = parse_error_body(500, r#"{"error":{"code":"reauthorize","message":""}}"#);
        assert_eq!(no_message.code, "reauthorize");
        assert_eq!(no_message.message, "请求失败（500）");
    }

    #[test]
    fn parse_error_body_status_fallback_matches_code_by_status() {
        // The exact map the old client carried: 400/401/403/404/413/500/502/503.
        for (status, code) in [
            (400, "bad_request"),
            (401, "unauthorized"),
            (403, "unauthorized"),
            (404, "not_found"),
            (413, "too_large"),
            (500, "internal"),
            (502, "upstream"),
            (503, "upstream"),
        ] {
            let error = parse_error_body(status, "");
            assert_eq!(error.code, code, "status {status}");
            assert_eq!(error.status, status);
            assert_eq!(error.message, format!("请求失败（{status}）"));
        }
        // Statuses the backend never sends: 4xx reads as the caller's fault, the rest internal.
        assert_eq!(parse_error_body(418, "").code, "bad_request");
        assert_eq!(parse_error_body(429, "").code, "bad_request");
        assert_eq!(parse_error_body(501, "").code, "internal");
        // Wrong-shaped JSON and non-object errors fall back the same way, and never leak the body.
        assert_eq!(
            parse_error_body(404, r#"{"detail":"nope"}"#).code,
            "not_found"
        );
        assert_eq!(
            parse_error_body(404, r#"{"error":"nope"}"#).code,
            "not_found"
        );
        assert_eq!(parse_error_body(404, r#"{"error":null}"#).code, "not_found");
        let html = parse_error_body(502, "<html>Bad Gateway</html>");
        assert!(!html.message.contains("<html>"));
    }

    #[test]
    fn decode_success_handles_empty_and_bad_bodies() {
        let ok: OkResponse = decode_success(200, r#"{"ok":true}"#).unwrap();
        assert!(ok.ok);
        // 204 / empty body is the null case: `None` for an Option target…
        let none: Option<OkResponse> = decode_success(204, "").unwrap();
        assert_eq!(none, None);
        let none: Option<OkResponse> = decode_success(200, "").unwrap();
        assert_eq!(none, None);
        // …and an internal parse failure for a concrete one.
        let empty = decode_success::<OkResponse>(204, "").unwrap_err();
        assert_eq!((empty.code.as_str(), empty.status), ("internal", 204));
        // Malformed JSON keeps the response status and reads as internal, never as a panic.
        let bad = decode_success::<OkResponse>(200, "{oops").unwrap_err();
        assert_eq!((bad.code.as_str(), bad.status), ("internal", 200));
        assert!(bad.message.starts_with("响应解析失败："));
        let wrong_shape = decode_success::<OkResponse>(200, r#"{"ok":"yes"}"#).unwrap_err();
        assert_eq!(wrong_shape.code, "internal");
    }

    #[test]
    fn json_body_serialization_failure_is_internal() {
        struct Unserializable;
        impl Serialize for Unserializable {
            fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
                Err(serde::ser::Error::custom("boom"))
            }
        }
        let error = json_body(&Unserializable).unwrap_err();
        assert_eq!((error.code.as_str(), error.status), ("internal", 500));
        assert!(
            error.message.starts_with("请求序列化失败："),
            "{}",
            error.message
        );
        assert_eq!(
            json_body(&OkResponse { ok: true }).unwrap(),
            r#"{"ok":true}"#
        );
    }
}
