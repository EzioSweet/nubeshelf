pub mod admin;
pub mod cache;
pub mod cli;
pub mod graph;
pub mod search_index;
pub mod store;
pub mod util;
pub mod web;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use actix_web::{get, HttpResponse, Responder};
use anyhow::{Context, Result};
use tokio::sync::RwLock;

use crate::cache::Caches;
use crate::graph::{Graph, OAuthEndpoints, TokenManager, DEFAULT_MAX_ITEMS, GRAPH_BASE};
use crate::search_index::SearchIndex;
use crate::store::{Settings, Store};
use crate::web::api::ApiError;
use crate::web::guard::Guard;

/// Everything the HTTP handlers share: local state, the OAuth client and the in-process caches.
pub struct AppState {
    pub settings: Arc<RwLock<Settings>>,
    /// Serialises every settings mutation *and* every write that has to agree with it — read the
    /// snapshot, write sled, publish the in-memory copy — so two concurrent callers cannot
    /// interleave.
    ///
    /// `Settings::save` applies its ten keys as one sled batch, so a reader can no longer see a
    /// title from this write next to credentials from the last one. The lock is still needed because
    /// the writer computes `credentials_changed` from a snapshot taken *before* it writes: two writes
    /// that overlap can still decide the refresh-token delete from a stale view — the worst failure
    /// mode in the app, since it leaves credentials and token out of step.
    ///
    /// Held by `put_settings`, `setup` (whose virgin gate must not be read across a commit),
    /// `setup_confirm` (whose check-and-commit must be one writer, or one TOTP step is spent twice),
    /// and `login` (same reason, plus it must not verify against a secret being replaced).
    pub settings_write: tokio::sync::Mutex<()>,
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
    /// The whole-drive search index, rebuilt by a background loop every
    /// ten minutes and answered from memory by `/api/search`.
    pub search_index: Arc<SearchIndex>,
    /// Sliding-window limiter for the authentication endpoints (Tasks 3–5 gate on it). One instance
    /// per process, shared by every worker thread.
    pub auth_rate_limiter: web::rate_limit::RateLimiter,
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

/// Turns every `Query` extractor rejection into the shared error envelope.
///
/// Without this, actix answers a query it cannot deserialize — a repeated `path=` key from a
/// hand-typed or bookmarked URL is the reachable case — as `text/plain` "Query deserialize error",
/// which is the one hole left in the envelope contract: the frontend would then show a status-derived
/// 请求失败（400） instead of the reason. A rejected query is always the caller's mistake, so every
/// variant is a 400 `bad_request`.
fn query_error_handler(
    error: actix_web::error::QueryPayloadError,
    _req: &actix_web::HttpRequest,
) -> actix_web::Error {
    ApiError::bad_request(format!("查询参数无效：{error}")).into()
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
    let caches = Arc::new(Caches::new());
    let search_index = Arc::new(SearchIndex::new());
    // The ten-minute search-index refresh loop. Outside a runtime (plain
    // unit construction) there is nothing to spawn onto and the first
    // search request kicks the build instead.
    search_index.spawn_refresh_loop(
        Arc::downgrade(&graph),
        Arc::downgrade(&caches),
        Arc::downgrade(&settings),
    );
    Ok(AppState {
        settings,
        settings_write: tokio::sync::Mutex::new(()),
        store,
        secret,
        http,
        stream_http,
        tokens,
        graph,
        guard,
        caches,
        search_index,
        auth_rate_limiter: web::rate_limit::RateLimiter::new(),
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
    cfg.app_data(actix_web::web::QueryConfig::default().error_handler(query_error_handler));
    cfg.service(health);
    web::configure_routes(cfg);
    // Registered last so the router gets first refusal on every real route; whatever it does not
    // match is a bundle file, a client-side route, or an unknown API path, and `web::r#static`
    // answers all three (the API still gets the shared JSON `not_found` envelope).
    web::r#static::configure(cfg);
}
