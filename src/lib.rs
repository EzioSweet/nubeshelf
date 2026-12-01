pub mod cache;
pub mod cli;
pub mod graph;
pub mod store;
pub mod util;
pub mod web;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use actix_web::{get, HttpResponse, Responder, ResponseError};
use anyhow::{Context, Result};
use tokio::sync::RwLock;

use crate::cache::Caches;
use crate::graph::{Graph, OAuthEndpoints, TokenManager, DEFAULT_MAX_ITEMS, GRAPH_BASE};
use crate::store::{Settings, Store};
use crate::web::api::ApiError;
use crate::web::guard::Guard;

/// Everything the HTTP handlers share: local state, the OAuth client and the in-process caches.
pub struct AppState {
    pub settings: Arc<RwLock<Settings>>,
    pub store: Arc<Store>,
    pub secret: Vec<u8>,
    pub http: reqwest::Client,
    /// Used only to fetch presigned URLs for streaming. It carries no total deadline — see
    /// `STREAM_READ_TIMEOUT` — because a video transfer legitimately outlives any request budget.
    pub stream_http: reqwest::Client,
    pub tokens: Arc<TokenManager>,
    pub graph: Arc<Graph>,
    pub guard: Arc<Guard>,
    pub caches: Arc<Caches>,
}

const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

/// A stream is bounded per read, not in total: a stalled CDN still aborts after 30 s of silence,
/// while a long transfer stays alive for as long as bytes keep arriving. A total timeout here would
/// truncate every download larger than 30 s of bandwidth.
const STREAM_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a proxied request may take to produce response headers, so an unresponsive host does not
/// hold a connection open forever before the body starts.
const STREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// The largest JSON request body any handler accepts. Every payload here is a handful of short
/// strings, so 1 MiB is generous and keeps a hostile caller from buffering arbitrarily much.
const JSON_BODY_LIMIT: usize = 1024 * 1024;

#[get("/api/health")]
async fn health() -> impl Responder {
    HttpResponse::Ok()
        .content_type("application/json")
        .body(r#"{"ok":true}"#)
}

/// Fallback for any route or method the router did not match, so a wrong URL still answers in the
/// shared `{"error":{…}}` envelope instead of actix's empty-body default.
async fn not_found_fallback(req: actix_web::HttpRequest) -> actix_web::HttpResponse {
    ApiError::not_found(format!("未找到接口：{} {}", req.method(), req.path())).error_response()
}

/// Turns every `Json` extractor rejection (malformed syntax, wrong `Content-Type`, oversized body)
/// into the shared error envelope, with the status actix itself would have used.
fn json_error_handler(
    error: actix_web::error::JsonPayloadError,
    _req: &actix_web::HttpRequest,
) -> actix_web::Error {
    use actix_web::error::JsonPayloadError;

    let detail = error.to_string();
    let api_error = match error {
        JsonPayloadError::OverflowKnownLength { .. } | JsonPayloadError::Overflow { .. } => {
            ApiError::too_large(format!("请求体过大：{detail}"))
        }
        JsonPayloadError::Serialize(_) => ApiError::internal(format!("响应体序列化失败：{detail}")),
        // Deserialize, ContentType and Payload are all the caller's mistake; anything actix adds
        // later is treated as one too, since a `Json` rejection is never a server fault.
        _ => ApiError::bad_request(format!("请求体无效：{detail}")),
    };
    api_error.into()
}

pub fn build_app_state(data_dir: &Path) -> Result<AppState> {
    build_app_state_with(
        data_dir,
        OAuthEndpoints::microsoft(),
        GRAPH_BASE.to_string(),
        DEFAULT_MAX_ITEMS,
    )
}

pub fn build_app_state_with(
    data_dir: &Path,
    endpoints: OAuthEndpoints,
    graph_base: String,
    max_items: usize,
) -> Result<AppState> {
    let http = reqwest::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .build()
        .context("build http client")?;
    let stream_http = reqwest::Client::builder()
        .connect_timeout(STREAM_CONNECT_TIMEOUT)
        .read_timeout(STREAM_READ_TIMEOUT)
        .build()
        .context("build streaming http client")?;
    let store = Arc::new(Store::open(data_dir)?);
    let secret = store.ensure_session_secret()?;
    let settings = Settings::load(&store)?;
    let settings = Arc::new(RwLock::new(settings));
    let tokens = Arc::new(TokenManager::new(
        http.clone(),
        Arc::clone(&store),
        Arc::clone(&settings),
        endpoints,
    ));
    let graph = Arc::new(Graph::new(
        http.clone(),
        Arc::clone(&tokens),
        graph_base,
        max_items,
    ));
    let guard = Arc::new(Guard::new(Arc::clone(&graph)));
    Ok(AppState {
        settings,
        store,
        secret,
        http,
        stream_http,
        tokens,
        graph,
        guard,
        caches: Arc::new(Caches::new()),
    })
}

pub fn configure_app(
    cfg: &mut actix_web::web::ServiceConfig,
    state: actix_web::web::Data<AppState>,
) {
    cfg.app_data(state);
    cfg.app_data(
        actix_web::web::JsonConfig::default()
            .limit(JSON_BODY_LIMIT)
            .error_handler(json_error_handler),
    );
    cfg.service(health);
    web::configure_routes(cfg);
    // Registered last so the router gets first refusal on every real route.
    cfg.default_service(actix_web::web::to(not_found_fallback));
}
