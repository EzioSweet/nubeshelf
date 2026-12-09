//! The endpoints a preview and a listing read, and what each is for.
//!
//! - `/api/stream` is playback: a 302 to Microsoft's CDN in `redirect` mode, relayed bytes with
//!   `Range` support in `proxy` mode.
//! - `/api/stream?download=1` is a download: always proxied, always an attachment with the file's
//!   own name.
//! - `/api/preview` is always proxied and forces inline rendering — the only endpoint an
//!   `<iframe>` preview may use, since a redirect cannot render a PDF inline.
//! - `/api/raw` returns the file body as UTF-8 text, capped at 1 MiB; over the cap it is 413
//!   `too_large`.
//! - `/api/thumb` is a card thumbnail: a 302 to a presigned thumbnail, or 404 when there is none.
//!
//! Every URL here is built by [`api_url`](super::client::api_url), never by concatenation: a
//! drive path carries `#`, `%`, `+` and Chinese, and an unescaped `#` would silently truncate it.

use super::client::{api_url, request_text, ApiError, Method};

fn path_param(path: &str) -> (&'static str, Option<String>) {
    ("path", Some(path.to_string()))
}

/// `GET /api/stream?path=…` — the playback URL, for a video, an audio file or an image.
pub fn stream_url(path: &str) -> String {
    api_url("/api/stream", &[path_param(path)])
}

/// `GET /api/stream?path=…&download=1` — the save-this-file URL.
///
/// A plain href, not a fetch: the browser keeps the original file name because the backend sets
/// `Content-Disposition: attachment` from the un-normalised path it was given. Redirect mode is
/// bypassed on purpose — the presigned CDN URL's own disposition is not ours to set.
pub fn download_url(path: &str) -> String {
    api_url(
        "/api/stream",
        &[path_param(path), ("download", Some("1".to_string()))],
    )
}

/// The download URL made absolute against `origin`, for copying into a
/// clipboard or another tool. An empty origin (no `window.location`
/// reachable) leaves the relative URL as-is rather than inventing a host.
pub fn absolute_download_url(origin: &str, path: &str) -> String {
    let relative = download_url(path);
    if origin.is_empty() {
        relative
    } else {
        format!("{}{relative}", origin.trim_end_matches('/'))
    }
}

/// `GET /api/preview?path=…` — inline rendering, always proxied. The PDF goes here.
pub fn preview_url(path: &str) -> String {
    api_url("/api/preview", &[path_param(path)])
}

/// `GET /api/thumb?path=…` — a card thumbnail.
///
/// Used as an `<img>` src, never fetched: the endpoint answers 302 to a presigned URL, or 404
/// when the drive has no thumbnail — the case the caller degrades to an icon by handling `onerror`.
pub fn thumb_url(path: &str) -> String {
    api_url("/api/thumb", &[path_param(path)])
}

/// `GET /api/raw?path=…` — a text file's body, at most 1 MiB.
///
/// Rejects with the backend's `ApiError`, so a 413 arrives as code `too_large` and a locked
/// subtree as `locked`.
pub async fn raw_text(path: &str) -> Result<String, ApiError> {
    request_text(Method::Get, &api_url("/api/raw", &[path_param(path)])).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The path carries `#`, `%`, `+` and Chinese, so every URL must go through the encoder.
    const NASTY: &str = "/相册/100% #1.mp4";
    const ENCODED: &str = "path=%2F%E7%9B%B8%E5%86%8C%2F100%25+%231.mp4";

    #[test]
    fn preview_urls_encode_special_characters() {
        assert_eq!(stream_url(NASTY), format!("/api/stream?{ENCODED}"));
        assert_eq!(preview_url(NASTY), format!("/api/preview?{ENCODED}"));
        assert_eq!(thumb_url(NASTY), format!("/api/thumb?{ENCODED}"));
    }

    #[test]
    fn absolute_download_url_joins_origin_and_keeps_encoding() {
        assert_eq!(
            absolute_download_url("https://drive.example", NASTY),
            format!("https://drive.example/api/stream?{ENCODED}&download=1")
        );
        // Trailing slash on the origin must not double up.
        assert_eq!(
            absolute_download_url("https://drive.example/", NASTY),
            format!("https://drive.example/api/stream?{ENCODED}&download=1")
        );
        assert_eq!(
            absolute_download_url("", NASTY),
            format!("/api/stream?{ENCODED}&download=1")
        );
    }

    #[test]
    fn download_url_adds_download_1() {
        assert_eq!(
            download_url(NASTY),
            format!("/api/stream?{ENCODED}&download=1")
        );
    }
}
