pub mod cache;
pub mod cli;
pub mod graph;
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
use crate::store::{Settings, Store};
use crate::web::guard::Guard;

/// Everything the HTTP handlers share: local state, the OAuth client and the in-process caches.
pub struct AppState {
    pub settings: Arc<RwLock<Settings>>,
    pub store: Arc<Store>,
    pub secret: Vec<u8>,
    pub http: reqwest::Client,
    pub tokens: Arc<TokenManager>,
    pub graph: Arc<Graph>,
    pub guard: Arc<Guard>,
    pub caches: Arc<Caches>,
}

const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

#[get("/api/health")]
async fn health() -> impl Responder {
    HttpResponse::Ok()
        .content_type("application/json")
        .body(r#"{"ok":true}"#)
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
    cfg.service(health);
    web::configure_routes(cfg);
}
