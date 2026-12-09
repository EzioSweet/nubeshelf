//! The file browser's two calls: list a directory, and unlock one.
//!
//! Fetching stays in `api/` — these build a URL or a body and hand it to `request`, so the error
//! envelope, the session cookie and the content type are shared. The store decides what an answer
//! *means*; this module only asks for it.

use serde::{Deserialize, Serialize};

use crate::lib::path::normalize_drive_path;
use crate::types::ListResponse;

use super::client::{api_url, json_body, request, ApiError, Method};

fn list_url(path: &str) -> String {
    let normalized = normalize_drive_path(path);
    // The root sends no `path` at all rather than `path=/`: the backend's `ListQuery` defaults
    // an absent parameter to the root, so the shorter URL is also the one that cannot disagree.
    let param = if normalized == "/" {
        None
    } else {
        Some(normalized)
    };
    api_url("/api/list", &[("path", param)])
}

/// `GET /api/list?path=…`: one directory's children, with the lock answer included.
///
/// The path rides in the **query**, not the request path, so the form-urlencoder does the
/// escaping. A locked directory is **not** an error here: the response is a 200 whose `locked`
/// is true and whose `lockedAt` names the ancestor that wants a password.
pub async fn list_path(path: &str) -> Result<ListResponse, ApiError> {
    request(Method::Get, &list_url(path), None).await
}

/// The body of `POST /api/unlock`.
#[derive(Debug, Serialize)]
struct UnlockPayload {
    path: String,
    password: String,
}

/// `POST /api/unlock`'s answer: the directory the server actually unlocked.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UnlockResponse {
    pub path: String,
}

fn unlock_payload(path: &str, password: &str) -> UnlockPayload {
    UnlockPayload {
        path: normalize_drive_path(path),
        // Verbatim: a password is opaque bytes, and trimming it would submit a different one.
        password: password.to_string(),
    }
}

/// `POST /api/unlock {path, password}` → `{path}`.
///
/// The server resolves the nearest protected ancestor itself and answers with the directory it
/// actually unlocked, so a caller cannot unlock a directory that is not protected. A wrong
/// password is 403 `unauthorized`, and a path under no protected folder (or with no folder
/// password set) is 404 `not_found`. Unlocking is global: one correct password opens every
/// protected folder for 7 days — all `ApiError`s carry the backend's own message.
pub async fn post_unlock(path: &str, password: &str) -> Result<UnlockResponse, ApiError> {
    let body = json_body(&unlock_payload(path, password))?;
    request(Method::Post, "/api/unlock", Some(body)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_url_sends_no_path_for_the_root() {
        assert_eq!(list_url(""), "/api/list");
        assert_eq!(list_url("/"), "/api/list");
        assert_eq!(list_url("/相册"), "/api/list?path=%2F%E7%9B%B8%E5%86%8C");
        assert_eq!(
            list_url("/相册/100% #1.mp4"),
            "/api/list?path=%2F%E7%9B%B8%E5%86%8C%2F100%25+%231.mp4"
        );
    }

    #[test]
    fn unlock_payload_normalizes_the_path_and_keeps_the_password_verbatim() {
        let payload = unlock_payload("/a/b/", " pw ");
        assert_eq!(
            serde_json::to_string(&payload).unwrap(),
            r#"{"path":"/a/b","password":" pw "}"#
        );
    }
}
