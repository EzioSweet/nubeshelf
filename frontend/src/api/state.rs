//! 播放进度 — the one surviving state endpoint's transport.
//!
//! Transport only — a URL, a body, and whatever `request` decides an error means. The id is a
//! OneDrive item id, never a path, which is what makes a rename keep its progress attached to
//! the file rather than to its name. (收藏与最近访问已在全盘搜索改版中整删，前后端均无残留。）

use serde::Serialize;

use super::client::{json_body, request, ApiError, Method, OkResponse};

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
