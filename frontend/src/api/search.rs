//! Whole-drive search — the two calls behind the topbar search box.
//!
//! `GET /api/search?q=…` answers from the backend's background index
//! (rebuilt from Graph every ten minutes); while that index builds the
//! answer is `ready: false` and the caller polls. `POST
//! /api/search/refresh` kicks a rebuild now and answers with the same
//! status shape, items empty.

use crate::types::SearchResponse;

use super::client::{api_url, request, ApiError, Method};

/// `GET /api/search?q=…` — name search over the whole drive index.
pub async fn search_path(q: &str) -> Result<SearchResponse, ApiError> {
    let url = api_url("/api/search", &[("q", Some(q.to_string()))]);
    request(Method::Get, &url, None).await
}

/// `POST /api/search/refresh` — rebuild the index now (merged into a
/// build already in flight); poll `search_path` for the result.
pub async fn refresh_search() -> Result<SearchResponse, ApiError> {
    request(Method::Post, "/api/search/refresh", None).await
}
