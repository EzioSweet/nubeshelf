//! The three state endpoints: 播放进度, 收藏, 最近访问.
//!
//! Transport only — a URL, a body, and whatever `request` decides an error means. What a
//! *response* implies for the UI lives in the stores, which are the only callers of most of
//! these. The ids are OneDrive item ids — never paths — which is what makes a rename keep its
//! progress and its favourite attached to the file rather than to its name.

use serde::Serialize;

use crate::types::{Favorite, ItemSnapshot, Recent};

use super::client::{api_url, json_body, request, ApiError, Method, OkResponse};

/// The body of `PUT /api/progress`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProgressBody<'a> {
    item_id: &'a str,
    position_ms: u64,
    duration_ms: u64,
}

/// `PUT /api/progress {itemId, positionMs, durationMs}` — store a position, or clear one.
///
/// The server deletes the row when `durationMs > 0 && positionMs >= durationMs` and stores it
/// otherwise, so `durationMs: 0` means "no completion signal" (a live stream) and *keeps*
/// whatever was there. It is sent unchanged: rewriting a `0` here would silently turn a
/// pause into "finished".
///
/// There is no matching `GET` on purpose: the listing already carries `progress` on every
/// media item, and a deep link has no item id to ask by.
pub async fn put_progress(
    item_id: &str,
    position_ms: u64,
    duration_ms: u64,
) -> Result<OkResponse, ApiError> {
    let body = json_body(&ProgressBody {
        item_id,
        position_ms,
        duration_ms,
    })?;
    request(Method::Put, "/api/progress", Some(body)).await
}

/// `GET /api/favorites` — newest first; re-adding an item keeps its original `addedAt`.
pub async fn list_favorites() -> Result<Vec<Favorite>, ApiError> {
    request(Method::Get, "/api/favorites", None).await
}

/// `POST /api/favorites` — idempotent: the snapshot is refreshed, the order is not.
pub async fn add_favorite(snapshot: &ItemSnapshot) -> Result<OkResponse, ApiError> {
    let body = json_body(snapshot)?;
    request(Method::Post, "/api/favorites", Some(body)).await
}

fn remove_favorite_url(item_id: &str) -> String {
    // The id is a query parameter rather than a path segment, so an id carrying anything
    // unusual is escaped by `api_url` like every other query in this app.
    api_url("/api/favorites", &[("itemId", Some(item_id.to_string()))])
}

/// `DELETE /api/favorites?itemId=…`.
pub async fn remove_favorite(item_id: &str) -> Result<OkResponse, ApiError> {
    request(Method::Delete, &remove_favorite_url(item_id), None).await
}

/// `GET /api/recent` — newest first, trimmed to the 200 newest by the server.
pub async fn list_recent() -> Result<Vec<Recent>, ApiError> {
    request(Method::Get, "/api/recent", None).await
}

/// `POST /api/recent` — upserts on the item id, so a revisit moves the entry rather than
/// adding one. Answers with the stored row.
pub async fn add_recent(snapshot: &ItemSnapshot) -> Result<Recent, ApiError> {
    let body = json_body(snapshot)?;
    request(Method::Post, "/api/recent", Some(body)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> ItemSnapshot {
        ItemSnapshot {
            item_id: "a".to_string(),
            name: "a.mp4".to_string(),
            path: "/相册/a.mp4".to_string(),
            kind: "video".to_string(),
        }
    }

    #[test]
    fn progress_body_sends_the_three_fields_the_backend_decodes() {
        let body = ProgressBody {
            item_id: "01ABC",
            position_ms: 1000,
            duration_ms: 5000,
        };
        assert_eq!(
            serde_json::to_string(&body).unwrap(),
            r#"{"itemId":"01ABC","positionMs":1000,"durationMs":5000}"#
        );
        // A zero duration goes unchanged: the server reads it as "no completion signal".
        let body = ProgressBody {
            item_id: "01ABC",
            position_ms: 1000,
            duration_ms: 0,
        };
        assert_eq!(
            serde_json::to_string(&body).unwrap(),
            r#"{"itemId":"01ABC","positionMs":1000,"durationMs":0}"#
        );
    }

    #[test]
    fn snapshot_body_is_the_four_field_item_body() {
        // Favorites and recent share one backend body shape.
        assert_eq!(
            json_body(&snapshot()).unwrap(),
            r#"{"itemId":"a","name":"a.mp4","path":"/相册/a.mp4","kind":"video"}"#
        );
    }

    #[test]
    fn remove_favorite_url_encodes_the_item_id() {
        assert_eq!(
            remove_favorite_url("01 中文/#x"),
            "/api/favorites?itemId=01+%E4%B8%AD%E6%96%87%2F%23x"
        );
    }
}
