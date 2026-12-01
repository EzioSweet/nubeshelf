use actix_web::http::header::{self, HeaderValue};
use actix_web::http::StatusCode;
use actix_web::{web, HttpResponse};
use futures_util::TryStreamExt;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};

use crate::web::api::ApiError;

/// Everything outside RFC 3986's unreserved set is escaped, so a filename can never smuggle a
/// delimiter, a quote or a CR/LF into the header (RFC 5987 `attr-char` would also allow a few
/// punctuation characters; the narrower set is valid and leaves nothing to reason about).
const FILENAME_UNRESERVED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// The last path segment, i.e. the file name the browser should save or display.
///
/// A trailing slash is ignored, so `/a/b/` names `b` rather than nothing.
pub fn basename(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or("")
}

/// The name to advertise in `Content-Disposition`: the last segment of the **raw** query path.
///
/// `normalize_path` lowercases, so taking the name from the normalized path would save
/// `MyVideo.MP4` as `myvideo.mp4`. The raw form is safe to use because that same normalization has
/// already validated it (no dot segments) and because `content_disposition` re-encodes whatever it
/// is handed. Falls back to the normalized name only when the raw path names nothing (`""`, `/`).
pub fn download_name<'a>(raw: &'a str, normalized: &'a str) -> &'a str {
    match basename(raw) {
        "" => basename(normalized),
        name => name,
    }
}

/// `Content-Type` from the file extension, `application/octet-stream` when unknown.
///
/// The extension, not the upstream header, decides for previews: the presigned CDN reports what it
/// likes (`application/octet-stream` for PDFs is common), and a browser refuses to render inline
/// what it cannot type.
pub fn mime_for(path: &str) -> String {
    mime_guess::from_path(basename(path))
        .first_or_octet_stream()
        .to_string()
}

/// The type a **preview** may declare, which is never one a browser would execute.
///
/// Previews are served inline from the app's own origin, so a scriptable type would run attacker
/// script with the viewer's session cookie attached (and could then enumerate the drive, exfiltrate
/// any file body and rewrite the credentials through `POST /api/setup`). The spec scopes preview to
/// PDF and text, so markup and script are downgraded to `text/plain`: the user still sees the
/// source, nothing executes. `+xml` covers `application/xhtml+xml` and `image/svg+xml` as well as
/// any future XML dialect, all of which can carry script.
pub fn preview_mime(path: &str) -> String {
    let mime = mime_for(path);
    let scriptable = matches!(
        mime.as_str(),
        "text/html" | "text/xml" | "application/xml" | "text/javascript" | "application/javascript"
    ) || mime.ends_with("+xml");
    if scriptable {
        "text/plain; charset=utf-8".to_string()
    } else {
        mime
    }
}

/// `Content-Security-Policy` for every preview response: nothing may load and nothing may run.
///
/// `sandbox` alone already denies same-origin privileges to the document; `default-src 'none'`
/// additionally stops subresource loads. It is defence in depth behind `preview_mime`, so a preview
/// stays inert even if a downgrade is ever missed.
pub const PREVIEW_CSP: &str = "default-src 'none'; sandbox";

/// Builds `Content-Disposition` with an RFC 5987 encoded filename.
///
/// `kind` is `attachment` or `inline`. `"`, CR and LF are dropped before encoding: they are what a
/// header split would need, and the encoding below would escape them anyway, so this is the belt to
/// that suspenders. Percent-encoding alone is what keeps a filename from terminating the header.
pub fn content_disposition(kind: &str, name: &str) -> String {
    let sanitized: String = name
        .chars()
        .filter(|character| !matches!(character, '"' | '\r' | '\n'))
        .collect();
    format!(
        "{kind}; filename*=UTF-8''{}",
        utf8_percent_encode(&sanitized, FILENAME_UNRESERVED)
    )
}

/// Fetches the presigned URL, copying the client's `Range` verbatim.
///
/// Only `Range` is forwarded: the URL carries its own signature, and the caller's cookies and
/// authorization have no business reaching the CDN. A non-success status (`416`, `404`) is returned
/// as-is rather than mapped to an error, so the client sees exactly what the CDN said.
pub async fn fetch(
    http: &reqwest::Client,
    url: &str,
    range: Option<&str>,
) -> Result<reqwest::Response, ApiError> {
    let mut request = http.get(url);
    if let Some(range) = range {
        request = request.header(reqwest::header::RANGE, range);
    }
    request
        .send()
        .await
        .map_err(|error| ApiError::upstream(format!("直链请求失败：{error}")))
}

/// Relays an upstream response: status, `Content-Range`/`Content-Length`/`Accept-Ranges`/
/// `Content-Type`, plus an optional disposition and CSP, with the body streamed chunk by chunk.
///
/// Nothing is buffered: the reqwest body is handed to actix as a byte stream, so a multi-gigabyte
/// video costs the same memory as a small one. Relaying `Content-Length` lets actix mark the
/// response non-chunked, which is what keeps a range request's length honest to the player.
///
/// Headers are looked up by name because reqwest and actix use different major versions of the
/// `http` crate; only these four are relayed, never the whole upstream map.
pub fn proxy(
    upstream: reqwest::Response,
    disposition: Option<&str>,
    content_type: Option<&str>,
    csp: Option<&str>,
) -> HttpResponse {
    let status =
        StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let headers = upstream.headers();

    let mut builder = HttpResponse::build(status);
    for name in ["content-range", "accept-ranges", "content-length"] {
        if let Some(value) = headers.get(name).and_then(|value| value.to_str().ok()) {
            builder.insert_header((name, value));
        }
    }
    // The forced type wins over whatever the CDN claimed; when nothing is forced, the upstream's
    // own type is passed through.
    if let Some(value) = content_type
        .or_else(|| {
            headers
                .get("content-type")
                .and_then(|value| value.to_str().ok())
        })
        .filter(|value| HeaderValue::from_str(value).is_ok())
    {
        builder.insert_header((header::CONTENT_TYPE, value));
    }
    if let Some(value) = disposition.filter(|value| HeaderValue::from_str(value).is_ok()) {
        builder.insert_header((header::CONTENT_DISPOSITION, value));
    }
    // Inline previews are served from the app's own origin, so the declared type must be believed
    // verbatim: without `nosniff` a browser may sniff a mislabelled body into something executable.
    builder.insert_header((header::X_CONTENT_TYPE_OPTIONS, "nosniff"));
    if let Some(value) = csp.filter(|value| HeaderValue::from_str(value).is_ok()) {
        builder.insert_header((header::CONTENT_SECURITY_POLICY, value));
    }

    builder.streaming(
        upstream
            .bytes_stream()
            .map_ok(web::Bytes::from)
            .map_err(|error| -> Box<dyn std::error::Error> { Box::new(error) }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::body::{BodySize, MessageBody};

    /// A reqwest response whose body is an unbounded two-chunk stream, built without a server.
    fn upstream(status: u16, headers: &[(&str, &str)]) -> reqwest::Response {
        let body = futures_util::stream::iter(vec![
            Ok::<_, std::io::Error>(b"ab".to_vec()),
            Ok::<_, std::io::Error>(b"cd".to_vec()),
        ]);
        let mut builder = http::Response::builder().status(status);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        reqwest::Response::from(
            builder
                .body(reqwest::Body::wrap_stream(body))
                .expect("upstream response"),
        )
    }

    fn header(response: &HttpResponse, name: &str) -> String {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string()
    }

    #[actix_web::test]
    async fn proxy_streams_the_body_instead_of_buffering_it() {
        let response = proxy(
            upstream(200, &[("content-type", "video/mp4")]),
            None,
            None,
            None,
        );

        // An unknown-length body stays a stream: had `proxy` collected the body it would be sized.
        assert_eq!(response.body().size(), BodySize::Stream);
        let body = actix_web::body::to_bytes(response.into_body())
            .await
            .expect("body bytes");
        assert_eq!(body.as_ref(), b"abcd");
    }

    #[actix_web::test]
    async fn proxy_relays_the_range_headers_and_the_status() {
        let response = proxy(
            upstream(
                206,
                &[
                    ("content-range", "bytes 0-1/10"),
                    ("content-length", "4"),
                    ("accept-ranges", "bytes"),
                    ("content-type", "video/mp4"),
                ],
            ),
            None,
            None,
            None,
        );

        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(header(&response, "content-range"), "bytes 0-1/10");
        assert_eq!(header(&response, "content-length"), "4");
        assert_eq!(header(&response, "accept-ranges"), "bytes");
        assert_eq!(header(&response, "content-type"), "video/mp4");
        // A relayed length keeps the response non-chunked, so the player sees an exact size.
        assert_eq!(response.body().size(), BodySize::Sized(4));
    }

    #[actix_web::test]
    async fn proxy_forces_the_disposition_and_the_content_type_when_asked() {
        let response = proxy(
            upstream(200, &[("content-type", "application/octet-stream")]),
            Some("attachment; filename*=UTF-8''a.mp4"),
            Some("application/pdf"),
            Some(PREVIEW_CSP),
        );

        assert_eq!(header(&response, "content-type"), "application/pdf");
        assert_eq!(
            header(&response, "content-disposition"),
            "attachment; filename*=UTF-8''a.mp4"
        );
    }

    #[actix_web::test]
    async fn proxy_passes_an_error_status_through_with_its_headers() {
        let response = proxy(
            upstream(416, &[("content-range", "bytes */10")]),
            None,
            None,
            None,
        );

        assert_eq!(response.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(header(&response, "content-range"), "bytes */10");
    }

    #[actix_web::test]
    async fn proxy_carries_the_csp_only_when_it_is_given_one() {
        let preview = proxy(
            upstream(200, &[("content-type", "application/pdf")]),
            None,
            None,
            Some(PREVIEW_CSP),
        );
        assert_eq!(header(&preview, "content-security-policy"), PREVIEW_CSP);

        // Downloads and playback must not inherit a policy that would break a PDF viewer or a player.
        let download = proxy(
            upstream(200, &[("content-type", "video/mp4")]),
            None,
            None,
            None,
        );
        assert!(download.headers().get("content-security-policy").is_none());
    }

    #[test]
    fn basename_is_the_last_segment() {
        assert_eq!(basename("/a/b/c.mp4"), "c.mp4");
        assert_eq!(basename("/c.mp4"), "c.mp4");
        // A trailing slash names the directory, not nothing.
        assert_eq!(basename("/a/b/"), "b");
        assert_eq!(basename("/"), "");
        assert_eq!(basename(""), "");
    }

    #[test]
    fn download_name_prefers_the_raw_segment_and_keeps_its_case() {
        // The normalized path is lowercased; the raw one still spells the file as the user does.
        assert_eq!(
            download_name("/Videos/MyVideo.MP4", "/videos/myvideo.mp4"),
            "MyVideo.MP4"
        );
        // A raw path with nothing to name falls back to the normalized form rather than to "".
        assert_eq!(download_name("", "/"), "");
        assert_eq!(download_name("/", "/a/b.mp4"), "b.mp4");
    }

    #[test]
    fn preview_mime_downgrades_every_scriptable_type() {
        for name in [
            "x.html", "x.htm", "x.xhtml", "x.svg", "x.xml", "x.js", "x.mjs",
        ] {
            assert_eq!(
                preview_mime(&format!("/docs/{name}")),
                "text/plain; charset=utf-8",
                "{name}"
            );
        }
    }

    #[test]
    fn preview_mime_keeps_harmless_types() {
        assert_eq!(preview_mime("/docs/report.pdf"), "application/pdf");
        assert_eq!(preview_mime("/notes.txt"), "text/plain");
        assert_eq!(preview_mime("/a/photo.png"), "image/png");
        assert_eq!(preview_mime("/a/clip.mp4"), "video/mp4");
        assert_eq!(preview_mime("/a/unknown.zzz"), "application/octet-stream");
    }

    #[test]
    fn mime_comes_from_the_extension() {
        assert_eq!(mime_for("/docs/report.pdf"), "application/pdf");
        assert_eq!(mime_for("/a/B.MP4"), "video/mp4");
        assert_eq!(mime_for("/a/photo.png"), "image/png");
        assert_eq!(mime_for("/a/unknown.zzz"), "application/octet-stream");
        assert_eq!(mime_for("/a/no-extension"), "application/octet-stream");
    }

    #[test]
    fn disposition_escapes_non_ascii_and_spaces() {
        assert_eq!(
            content_disposition("attachment", "电影 1.mp4"),
            "attachment; filename*=UTF-8''%E7%94%B5%E5%BD%B1%201.mp4"
        );
        assert_eq!(
            content_disposition("inline", "report.pdf"),
            "inline; filename*=UTF-8''report.pdf"
        );
    }

    #[test]
    fn disposition_drops_quote_cr_and_lf() {
        let header = content_disposition("attachment", "a\"\r\nb.mp4");
        assert_eq!(header, "attachment; filename*=UTF-8''ab.mp4");
        assert!(!header.contains('"'));
        assert!(!header.contains('\r'));
        assert!(!header.contains('\n'));
    }

    #[test]
    fn disposition_escapes_characters_that_would_break_the_header() {
        // A semicolon or backslash in a name must not be able to end the filename parameter.
        let header = content_disposition("attachment", "a;b\\c'd.mp4");
        assert_eq!(header, "attachment; filename*=UTF-8''a%3Bb%5Cc%27d.mp4");
    }
}
