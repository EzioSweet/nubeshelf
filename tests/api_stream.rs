use actix_web::cookie::Cookie;
use actix_web::http::header::HeaderMap;
use actix_web::http::StatusCode;
use actix_web::web::Data;
use actix_web::{test, App};
use nubeshelf::store::{Settings, StreamMode};
use nubeshelf::util::graph_escape;
use nubeshelf::{build_app_state_with, AppState};
use serde_json::{json, Value};
use wiremock::matchers::{header, method, path as request_path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TENANT: &str = "contoso-tenant";
const TOKEN_PATH: &str = "/contoso-tenant/oauth2/v2.0/token";
const DOWNLOAD_SELECT: &str = "@microsoft.graph.downloadUrl,size";
/// Where the presigned download URL points, inside the mock server.
const CDN: &str = "/cdn/file";
const FULL_BODY: &[u8] = b"0123456789";
/// The CSP a downgraded (scriptable) preview must carry, so its bytes can never run.
const PREVIEW_CSP: &str = "default-src 'none'; sandbox";
/// The CSP every other preview carries: script and subresources still forbidden, but no `sandbox`,
/// which browsers implement by disallowing plugin content (i.e. Chrome's PDF viewer).
const PREVIEW_CSP_UNSANDBOXED: &str = "default-src 'none'";

struct Fixture {
    state: Data<AppState>,
    server: MockServer,
    _dir: tempfile::TempDir,
}

impl Fixture {
    async fn new() -> Self {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().expect("temp dir");
        let state = build_app_state_with(
            dir.path(),
            nubeshelf::graph::OAuthEndpoints { base: server.uri() },
            format!("{}/v1.0", server.uri()),
            100,
        )
        .expect("build app state");
        Mock::given(method("POST"))
            .and(request_path(TOKEN_PATH))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "at",
                "expires_in": 3600,
            })))
            .mount(&server)
            .await;
        Self {
            state: Data::new(state),
            server,
            _dir: dir,
        }
    }

    /// Seeds an authorized OneDrive (refresh token + credentials) and the public-access switch.
    async fn authorized(&self, public_access: bool, stream_mode: StreamMode) {
        self.state
            .store
            .set_str("meta:refresh_token", "rt1")
            .expect("seed refresh token");
        let settings = Settings {
            tenant: TENANT.to_string(),
            client_id: "client-id".to_string(),
            client_secret: "client-secret".to_string(),
            public_access,
            stream_mode,
            ..Settings::default()
        };
        *self.state.settings.write().await = settings.clone();
        self.state.tokens.update_settings(&settings);
    }

    /// 如 authorized，但把根设为 `root`（直接写内存设置，镜像 put_settings 发布后的状态）。
    async fn authorized_rooted(&self, public_access: bool, stream_mode: StreamMode, root: &str) {
        let settings = Settings {
            tenant: TENANT.to_string(),
            client_id: "client-id".to_string(),
            client_secret: "client-secret".to_string(),
            public_access,
            stream_mode,
            root_path: root.to_string(),
            ..Settings::default()
        };
        self.state
            .store
            .set_str("meta:refresh_token", "rt1")
            .expect("seed refresh token");
        *self.state.settings.write().await = settings.clone();
        self.state.tokens.update_settings(&settings);
    }

    fn cdn_url(&self) -> String {
        format!("{}{}", self.server.uri(), CDN)
    }

    async fn mount_download_url(&self, path: &str, times: u64) {
        let url = self.cdn_url();
        Mock::given(method("GET"))
            .and(request_path(item(path)))
            .and(query_param("$select", DOWNLOAD_SELECT))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "@microsoft.graph.downloadUrl": url,
                "size": FULL_BODY.len(),
            })))
            .expect(times)
            .mount(&self.server)
            .await;
    }

    /// The file's metadata endpoint must never be reached (404 `locked`, session failure, …).
    async fn forbid_download_url(&self, path: &str) {
        Mock::given(method("GET"))
            .and(request_path(item(path)))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&self.server)
            .await;
    }

    async fn forbid_content(&self, path: &str) {
        Mock::given(method("GET"))
            .and(request_path(content(path)))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&self.server)
            .await;
    }

    async fn forbid_thumbnails(&self, path: &str) {
        Mock::given(method("GET"))
            .and(request_path(thumbnails(path)))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&self.server)
            .await;
    }

    async fn forbid_cdn(&self) {
        Mock::given(method("GET"))
            .and(request_path(CDN))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&self.server)
            .await;
    }

    /// The presigned endpoint, answering with a fixed template whatever the requested range.
    async fn mount_cdn(&self, template: ResponseTemplate, times: u64) {
        Mock::given(method("GET"))
            .and(request_path(CDN))
            .respond_with(template)
            .expect(times)
            .mount(&self.server)
            .await;
    }

    /// The presigned endpoint, reachable only with exactly this `Range` header.
    async fn mount_cdn_range(&self, range: &str, template: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(request_path(CDN))
            .and(header("range", range))
            .respond_with(template)
            .expect(1)
            .mount(&self.server)
            .await;
    }

    async fn mount_locked(&self, dir: &str) {
        Mock::given(method("GET"))
            .and(request_path(probe(dir)))
            .and(query_param("$select", "id"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "pwd"})))
            .mount(&self.server)
            .await;
    }

    /// A lock probe against `target` itself that fails upstream (the walk self-includes files).
    async fn mount_probe_failure(&self, target: &str) {
        Mock::given(method("GET"))
            .and(request_path(probe(target)))
            .and(query_param("$select", "id"))
            .respond_with(ResponseTemplate::new(503).set_body_string("boom"))
            .mount(&self.server)
            .await;
    }

    async fn mount_content(&self, path: &str, body: Vec<u8>, times: u64) {
        Mock::given(method("GET"))
            .and(request_path(content(path)))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .expect(times)
            .mount(&self.server)
            .await;
    }

    async fn mount_thumbnails(&self, path: &str, template: ResponseTemplate, times: u64) {
        Mock::given(method("GET"))
            .and(request_path(thumbnails(path)))
            .respond_with(template)
            .expect(times)
            .mount(&self.server)
            .await;
    }

    /// The `Range` headers the presigned endpoint actually received, newest last.
    async fn received_ranges(&self) -> Vec<String> {
        self.server
            .received_requests()
            .await
            .expect("request recording")
            .iter()
            .filter(|request| request.url.path() == CDN)
            .map(|request| {
                request
                    .headers
                    .get("range")
                    .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
                    .unwrap_or_default()
            })
            .collect()
    }

    async fn get(&self, uri: &str) -> Res {
        send(&self.state, test::TestRequest::get().uri(uri)).await
    }

    async fn get_with_session(&self, uri: &str, token: &str) -> Res {
        send(
            &self.state,
            test::TestRequest::get()
                .uri(uri)
                .cookie(Cookie::new("session", token.to_string())),
        )
        .await
    }
}

struct Res {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Res {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("json body")
    }

    fn error_code(&self) -> String {
        self.json()["error"]["code"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    fn header(&self, name: &str) -> String {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string()
    }
}

async fn send(state: &Data<AppState>, req: test::TestRequest) -> Res {
    let state = state.clone();
    let app = test::init_service(
        App::new().configure(move |cfg| nubeshelf::configure_app(cfg, state.clone())),
    )
    .await;
    let resp = test::call_service(&app, req.to_request()).await;
    let status = resp.status();
    let headers = resp.headers().clone();
    let body = test::read_body(resp).await.to_vec();
    Res {
        status,
        headers,
        body,
    }
}

fn drive(path: &str) -> String {
    if path == "/" {
        "/v1.0/me/drive/root".to_string()
    } else {
        format!("/v1.0/me/drive/root:{}:", graph_escape(path))
    }
}

/// The URL that addresses the item itself (no trailing colon), used for the `downloadUrl` metadata read.
///
/// `drive()`'s trailing colon means "this folder, then a navigation property"; `downloadUrl` is a
/// property of the item, so the colon must not be there.
fn item(path: &str) -> String {
    if path == "/" {
        "/v1.0/me/drive/root".to_string()
    } else {
        format!("/v1.0/me/drive/root:{}", graph_escape(path))
    }
}

fn content(path: &str) -> String {
    format!("{}/content", drive(path))
}

fn thumbnails(path: &str) -> String {
    format!("{}/thumbnails", drive(path))
}

/// The `.password` probe URL for `dir`.
///
/// Not `drive(dir) + "/.password"`: the trailing colon in that form addresses the folder and then
/// follows a *navigation property*, and `.password` is a sibling file. The live service rejects it with
/// `invalidRequest`, so the marker is addressed as a path expression instead.
fn probe(dir: &str) -> String {
    if dir == "/" {
        "/v1.0/me/drive/root:/.password".to_string()
    } else {
        format!("/v1.0/me/drive/root:{}/.password", graph_escape(dir))
    }
}

fn partial(content_range: &str, body: &[u8]) -> ResponseTemplate {
    ResponseTemplate::new(206)
        .insert_header("content-range", content_range)
        .insert_header("accept-ranges", "bytes")
        .insert_header("content-type", "video/mp4")
        .set_body_bytes(body.to_vec())
}

#[actix_web::test]
async fn redirect_mode_answers_with_the_presigned_url_and_never_proxies() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Redirect).await;
    f.mount_download_url("/movie.mp4", 1).await;
    f.forbid_cdn().await;

    let first = f.get("/api/stream?path=/movie.mp4").await;
    assert_eq!(first.status, StatusCode::FOUND);
    assert_eq!(first.header("location"), f.cdn_url());

    // The presigned URL is cached for 45 minutes, so a second view costs no Graph call either.
    let second = f.get("/api/stream?path=/movie.mp4").await;
    assert_eq!(second.status, StatusCode::FOUND);
    assert_eq!(second.header("location"), f.cdn_url());
}

#[actix_web::test]
async fn proxy_mode_forwards_the_range_header_and_relays_206() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    f.mount_download_url("/movie.mp4", 1).await;
    f.mount_cdn_range("bytes=0-1", partial("bytes 0-1/10", b"01"))
        .await;

    let res = send(
        &f.state,
        test::TestRequest::get()
            .uri("/api/stream?path=/movie.mp4")
            .insert_header(("Range", "bytes=0-1")),
    )
    .await;

    assert_eq!(res.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(res.header("content-range"), "bytes 0-1/10");
    assert_eq!(res.header("content-length"), "2");
    assert_eq!(res.header("accept-ranges"), "bytes");
    assert_eq!(res.header("content-type"), "video/mp4");
    assert_eq!(res.body, b"01");
    assert_eq!(f.received_ranges().await, ["bytes=0-1".to_string()]);
}

#[actix_web::test]
async fn proxy_mode_without_a_range_returns_the_full_body() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    f.mount_download_url("/movie.mp4", 1).await;
    f.mount_cdn(
        ResponseTemplate::new(200)
            .insert_header("content-type", "video/mp4")
            .insert_header("accept-ranges", "bytes")
            .set_body_bytes(FULL_BODY.to_vec()),
        1,
    )
    .await;

    let res = f.get("/api/stream?path=/movie.mp4").await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.body, FULL_BODY);
    assert_eq!(res.header("content-length"), "10");
    assert_eq!(res.header("accept-ranges"), "bytes");
    assert_eq!(res.header("content-type"), "video/mp4");
    // No client Range, so the upstream saw none.
    assert_eq!(f.received_ranges().await, [String::new()]);
}

#[actix_web::test]
async fn proxied_responses_forbid_content_sniffing() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    f.mount_download_url("/clip.mp4", 1).await;
    f.mount_cdn(
        ResponseTemplate::new(200)
            .insert_header("content-type", "video/mp4")
            .set_body_bytes(FULL_BODY.to_vec()),
        1,
    )
    .await;

    let res = f.get("/api/stream?path=/clip.mp4").await;

    // Same-origin inline previews must not let a browser re-interpret the declared type.
    assert_eq!(res.header("x-content-type-options"), "nosniff");
}

#[actix_web::test]
async fn a_non_http_presigned_url_is_refused_not_redirected_to() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Redirect).await;
    Mock::given(method("GET"))
        .and(request_path(item("/evil.mp4")))
        .and(query_param("$select", DOWNLOAD_SELECT))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "@microsoft.graph.downloadUrl": "javascript:alert(1)",
            "size": 1,
        })))
        .expect(1)
        .mount(&f.server)
        .await;
    f.forbid_cdn().await;

    let res = f.get("/api/stream?path=/evil.mp4").await;

    assert_eq!(res.status, StatusCode::BAD_GATEWAY);
    assert_eq!(res.error_code(), "upstream");
    assert!(res.headers.get("location").is_none());
}

#[actix_web::test]
async fn open_ended_and_suffix_ranges_are_forwarded_verbatim() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    f.mount_download_url("/movie.mp4", 1).await;
    f.mount_cdn_range("bytes=0-", partial("bytes 0-9/10", FULL_BODY))
        .await;
    f.mount_cdn_range("bytes=-2", partial("bytes 8-9/10", b"89"))
        .await;

    let open_ended = send(
        &f.state,
        test::TestRequest::get()
            .uri("/api/stream?path=/movie.mp4")
            .insert_header(("Range", "bytes=0-")),
    )
    .await;
    assert_eq!(open_ended.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(open_ended.header("content-range"), "bytes 0-9/10");
    assert_eq!(open_ended.body, FULL_BODY);

    let suffix = send(
        &f.state,
        test::TestRequest::get()
            .uri("/api/stream?path=/movie.mp4")
            .insert_header(("Range", "bytes=-2")),
    )
    .await;
    assert_eq!(suffix.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(suffix.header("content-range"), "bytes 8-9/10");
    assert_eq!(suffix.body, b"89");

    assert_eq!(
        f.received_ranges().await,
        ["bytes=0-".to_string(), "bytes=-2".to_string()]
    );
}

#[actix_web::test]
async fn an_unsatisfiable_range_is_passed_through_as_416() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    f.mount_download_url("/movie.mp4", 1).await;
    f.mount_cdn_range(
        "bytes=99-",
        ResponseTemplate::new(416).insert_header("content-range", "bytes */10"),
    )
    .await;

    let res = send(
        &f.state,
        test::TestRequest::get()
            .uri("/api/stream?path=/movie.mp4")
            .insert_header(("Range", "bytes=99-")),
    )
    .await;

    assert_eq!(res.status, StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(res.header("content-range"), "bytes */10");
    assert!(res.body.is_empty());
}

#[actix_web::test]
async fn download_always_proxies_with_an_attachment_disposition() {
    let f = Fixture::new().await;
    // Redirect mode must not leak into downloads: the browser would save the presigned name.
    f.authorized(true, StreamMode::Redirect).await;
    f.mount_download_url("/a/\"\r\nb.mp4", 1).await;
    f.mount_cdn(
        ResponseTemplate::new(200)
            .insert_header("content-type", "video/mp4")
            .set_body_bytes(FULL_BODY.to_vec()),
        1,
    )
    .await;

    let res = f.get("/api/stream?path=/a/%22%0D%0Ab.mp4&download=1").await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.body, FULL_BODY);
    let disposition = res.header("content-disposition");
    assert!(
        disposition.starts_with("attachment; filename*=UTF-8''"),
        "{disposition}"
    );
    assert!(disposition.ends_with("b.mp4"), "{disposition}");
    assert!(!disposition.contains('"'), "{disposition}");
    assert!(!disposition.contains('\r'), "{disposition}");
    assert!(!disposition.contains('\n'), "{disposition}");
}

#[actix_web::test]
async fn download_percent_encodes_a_non_ascii_filename() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    f.mount_download_url("/视频/电影 1.mp4", 1).await;
    f.mount_cdn(
        ResponseTemplate::new(200)
            .insert_header("content-type", "video/mp4")
            .set_body_bytes(FULL_BODY.to_vec()),
        1,
    )
    .await;

    let res = f
        .get("/api/stream?path=/%E8%A7%86%E9%A2%91/%E7%94%B5%E5%BD%B1%201.mp4&download=1")
        .await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(
        res.header("content-disposition"),
        "attachment; filename*=UTF-8''%E7%94%B5%E5%BD%B1%201.mp4"
    );
}

#[actix_web::test]
async fn preview_forces_the_pdf_content_type_and_an_inline_disposition() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Redirect).await;
    f.mount_download_url("/docs/report.pdf", 1).await;
    // Upstream declares something else; the extension wins, because Microsoft's headers are not
    // trusted for inline rendering.
    f.mount_cdn(
        ResponseTemplate::new(200)
            .insert_header("content-type", "application/octet-stream")
            .set_body_bytes(b"%PDF-1.4".to_vec()),
        1,
    )
    .await;

    let res = f.get("/api/preview?path=/docs/report.pdf").await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.body, b"%PDF-1.4");
    assert_eq!(res.header("content-type"), "application/pdf");
    assert_eq!(
        res.header("content-disposition"),
        "inline; filename*=UTF-8''report.pdf"
    );
}

#[actix_web::test]
async fn preview_downgrades_every_scriptable_type_to_plain_text() {
    // One fixture per type keeps the CDN mock unambiguous: wiremock serves the first matching mock.
    for name in ["x.html", "x.xhtml", "x.svg", "x.xml"] {
        let f = Fixture::new().await;
        f.authorized(true, StreamMode::Proxy).await;
        f.mount_download_url(&format!("/docs/{name}"), 1).await;
        // Upstream claims to be a real document; the extension decides, and the answer is "text".
        f.mount_cdn(
            ResponseTemplate::new(200).set_body_bytes(b"<script>alert(1)</script>".to_vec()),
            1,
        )
        .await;

        let res = f.get(&format!("/api/preview?path=/docs/{name}")).await;

        assert_eq!(res.status, StatusCode::OK, "{name}");
        // Same-origin, so the declared type must never be one a browser will execute.
        assert_eq!(
            res.header("content-type"),
            "text/plain; charset=utf-8",
            "{name}"
        );
        assert_eq!(res.header("content-security-policy"), PREVIEW_CSP, "{name}");
        assert_eq!(res.header("x-content-type-options"), "nosniff", "{name}");
        // The bytes still reach the user, just as source rather than as a document.
        assert_eq!(res.body, b"<script>alert(1)</script>", "{name}");
    }
}

#[actix_web::test]
async fn preview_keeps_the_pdf_type_and_does_not_sandbox_away_the_viewer() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    f.mount_download_url("/docs/report.pdf", 1).await;
    f.mount_cdn(
        ResponseTemplate::new(200).set_body_bytes(b"%PDF-1.4".to_vec()),
        1,
    )
    .await;

    let res = f.get("/api/preview?path=/docs/report.pdf").await;

    // A PDF is not scriptable, so it keeps its type and remains renderable inline.
    assert_eq!(res.header("content-type"), "application/pdf");
    let csp = res.header("content-security-policy");
    // `sandbox` makes browsers disallow plugin content, which is how Chrome renders a PDF: a
    // sandboxed PDF can fail to display at all. Everything else is still forbidden.
    assert!(!csp.contains("sandbox"), "{csp}");
    assert_eq!(csp, PREVIEW_CSP_UNSANDBOXED);
    assert_eq!(res.header("x-content-type-options"), "nosniff");
}

#[actix_web::test]
async fn download_of_a_scriptable_file_is_untouched_by_the_preview_downgrade() {
    // An attachment is never rendered, so neither the downgrade nor the preview CSP may leak in.
    for name in ["x.html", "x.xhtml", "x.svg", "x.xml"] {
        let f = Fixture::new().await;
        f.authorized(true, StreamMode::Proxy).await;
        f.mount_download_url(&format!("/docs/{name}"), 1).await;
        f.mount_cdn(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/html")
                .set_body_bytes(b"<h1>hi</h1>".to_vec()),
            1,
        )
        .await;

        let res = f
            .get(&format!("/api/stream?path=/docs/{name}&download=1"))
            .await;

        assert_eq!(res.status, StatusCode::OK, "{name}");
        assert_eq!(res.header("content-type"), "text/html", "{name}");
        assert!(
            res.headers.get("content-security-policy").is_none(),
            "{name}"
        );
        assert!(
            res.header("content-disposition")
                .starts_with("attachment; filename*=UTF-8''"),
            "{name}"
        );
    }
}

#[actix_web::test]
async fn proxy_mode_streaming_a_scriptable_file_is_downgraded_to_plain_text() {
    // Playback is inline too, so `/api/stream` needs the same neutralisation `/api/preview` has:
    // otherwise a `.html` file in the drive renders as attacker markup at the app origin.
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    f.mount_download_url("/docs/x.html", 1).await;
    f.mount_cdn(
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/html")
            .set_body_bytes(b"<script>alert(1)</script>".to_vec()),
        1,
    )
    .await;

    let res = f.get("/api/stream?path=/docs/x.html").await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.header("content-type"), "text/plain; charset=utf-8");
    assert_eq!(res.header("content-security-policy"), PREVIEW_CSP);
    assert_eq!(res.header("x-content-type-options"), "nosniff");
    // The bytes still arrive, just as source rather than as a document.
    assert_eq!(res.body, b"<script>alert(1)</script>");
}

#[actix_web::test]
async fn an_upstream_scriptable_type_is_downgraded_even_for_a_harmless_extension() {
    // The extension says "not a document"; the CDN says `text/html`. Either one being scriptable is
    // enough, so a mislabelled or extensionless file cannot be rendered as markup.
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    f.mount_download_url("/docs/no-extension", 1).await;
    f.mount_cdn(
        ResponseTemplate::new(200)
            .insert_header("content-type", "application/xhtml+xml")
            .set_body_bytes(b"<script>alert(1)</script>".to_vec()),
        1,
    )
    .await;

    let res = f.get("/api/stream?path=/docs/no-extension").await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.header("content-type"), "text/plain; charset=utf-8");
    assert_eq!(res.header("content-security-policy"), PREVIEW_CSP);
}

#[actix_web::test]
async fn proxy_mode_streaming_a_video_keeps_its_type_and_carries_no_csp() {
    // A player needs the real type and must not inherit a policy meant for documents.
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    f.mount_download_url("/clip.mp4", 1).await;
    f.mount_cdn(
        ResponseTemplate::new(200)
            .insert_header("content-type", "video/mp4")
            .set_body_bytes(FULL_BODY.to_vec()),
        1,
    )
    .await;

    let res = f.get("/api/stream?path=/clip.mp4").await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.header("content-type"), "video/mp4");
    assert!(
        res.headers.get("content-security-policy").is_none(),
        "{}",
        res.header("content-security-policy")
    );
}

#[actix_web::test]
async fn a_download_keeps_the_filename_case_that_the_path_normalization_loses() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    // The Graph call uses the lowercased path; only the saved name keeps the original case.
    f.mount_download_url("/videos/myvideo.mp4", 1).await;
    f.mount_cdn(
        ResponseTemplate::new(200)
            .insert_header("content-type", "video/mp4")
            .set_body_bytes(FULL_BODY.to_vec()),
        1,
    )
    .await;

    let res = f
        .get("/api/stream?path=/Videos/MyVideo.MP4&download=1")
        .await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(
        res.header("content-disposition"),
        "attachment; filename*=UTF-8''MyVideo.MP4"
    );
}

#[actix_web::test]
async fn a_download_filename_with_quotes_cr_and_lf_still_yields_a_clean_header() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    // The Graph path is normalized (lowercased); the saved name keeps the raw segment's `B`.
    f.mount_download_url("/a/\"\r\nb.mp4", 1).await;
    f.mount_cdn(
        ResponseTemplate::new(200)
            .insert_header("content-type", "video/mp4")
            .set_body_bytes(FULL_BODY.to_vec()),
        1,
    )
    .await;

    let res = f.get("/api/stream?path=/a/%22%0D%0AB.mp4&download=1").await;

    assert_eq!(res.status, StatusCode::OK);
    let disposition = res.header("content-disposition");
    assert_eq!(disposition, "attachment; filename*=UTF-8''B.mp4");
    assert!(!disposition.contains('"'), "{disposition}");
    assert!(!disposition.contains('\r'), "{disposition}");
    assert!(!disposition.contains('\n'), "{disposition}");
}

#[actix_web::test]
async fn raw_returns_utf8_text() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    f.mount_content("/notes.txt", b"hello".to_vec(), 1).await;

    let res = f.get("/api/raw?path=/notes.txt").await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.header("content-type"), "text/plain; charset=utf-8");
    assert_eq!(res.body, b"hello");
}

#[actix_web::test]
async fn raw_declares_binary_bytes_as_binary_and_refuses_sniffing() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    // A PNG header: not text, however it got routed here (the frontend sends unknown types to the
    // text viewer by default, so this is reachable by clicking a file the drive did not classify).
    f.mount_content(
        "/mystery",
        vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a],
        1,
    )
    .await;

    let res = f.get("/api/raw?path=/mystery").await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.header("content-type"), "application/octet-stream");
    assert_eq!(res.header("x-content-type-options"), "nosniff");

    // The text case keeps its charset, and gets the same refusal — the proxy path has always set
    // `nosniff`; the raw path building its own response used to skip both.
    f.mount_content("/notes2.txt", b"hello".to_vec(), 1).await;
    let text = f.get("/api/raw?path=/notes2.txt").await;
    assert_eq!(text.header("content-type"), "text/plain; charset=utf-8");
    assert_eq!(text.header("x-content-type-options"), "nosniff");
}

#[actix_web::test]
async fn raw_over_one_mebibyte_is_413_too_large() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    f.mount_content("/big.txt", vec![b'x'; 1024 * 1024 + 1], 1)
        .await;

    let res = f.get("/api/raw?path=/big.txt").await;

    assert_eq!(res.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(res.error_code(), "too_large");
}

#[actix_web::test]
async fn thumb_redirects_to_the_presigned_url_and_caches_it() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    f.mount_thumbnails(
        "/photos/a.png",
        ResponseTemplate::new(200).set_body_json(json!({
            "value": [{"id": "0", "large": {"url": format!("{}{}", f.server.uri(), "/cdn/thumb")}}],
        })),
        1,
    )
    .await;

    let first = f.get("/api/thumb?path=/photos/a.png").await;
    assert_eq!(first.status, StatusCode::FOUND);
    assert_eq!(
        first.header("location"),
        format!("{}/cdn/thumb", f.server.uri())
    );

    // Cached for 30 minutes: the second call costs no Graph request.
    let second = f.get("/api/thumb?path=/photos/a.png").await;
    assert_eq!(second.status, StatusCode::FOUND);
    assert_eq!(
        second.header("location"),
        format!("{}/cdn/thumb", f.server.uri())
    );
}

#[actix_web::test]
async fn thumb_without_an_upstream_thumbnail_is_404() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    f.mount_thumbnails(
        "/doc.txt",
        ResponseTemplate::new(404).set_body_json(json!({"error": {"code": "itemNotFound"}})),
        1,
    )
    .await;

    let res = f.get("/api/thumb?path=/doc.txt").await;

    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(res.error_code(), "not_found");
}

#[actix_web::test]
async fn a_locked_path_is_403_locked_and_never_reaches_graph_content() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    f.mount_locked("/secret").await;
    f.forbid_download_url("/secret/file.mp4").await;
    f.forbid_content("/secret/file.mp4").await;
    f.forbid_thumbnails("/secret/file.mp4").await;

    for uri in [
        "/api/stream?path=/secret/file.mp4",
        "/api/stream?path=/secret/file.mp4&download=1",
        "/api/preview?path=/secret/file.mp4",
        "/api/raw?path=/secret/file.mp4",
        "/api/thumb?path=/secret/file.mp4",
    ] {
        let res = f.get(uri).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{uri}");
        assert_eq!(res.error_code(), "locked", "{uri}");
        assert_eq!(res.json()["error"]["lockedAt"], "/secret", "{uri}");
    }
}

#[actix_web::test]
async fn an_unlocked_cookie_opens_the_locked_subtree() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Redirect).await;
    f.mount_locked("/secret").await;
    f.mount_download_url("/secret/file.mp4", 1).await;
    f.forbid_cdn().await;

    let token = nubeshelf::web::cookies::sign_unlock(
        &f.state.secret,
        nubeshelf::web::api::unix_now() + 60,
        &["/secret".to_string()],
    );
    let res = send(
        &f.state,
        test::TestRequest::get()
            .uri("/api/stream?path=/secret/file.mp4")
            .cookie(Cookie::new("unlocked", token)),
    )
    .await;

    assert_eq!(res.status, StatusCode::FOUND);
    assert_eq!(res.header("location"), f.cdn_url());
}

/// The read gate is `publicAccess || adminAuthenticated`, and it covers all four content endpoints
/// (they share `file_path`), not only the one that streams bytes.
#[actix_web::test]
async fn streaming_follows_the_public_access_switch() {
    let f = Fixture::new().await;
    f.authorized(false, StreamMode::Redirect).await;
    f.mount_download_url("/movie.mp4", 1).await;
    f.forbid_cdn().await;

    for uri in [
        "/api/stream?path=/movie.mp4",
        "/api/preview?path=/movie.mp4",
        "/api/raw?path=/movie.mp4",
        "/api/thumb?path=/movie.mp4",
    ] {
        let res = f.get(uri).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{uri}");
        assert_eq!(res.error_code(), "unauthorized", "{uri}");
    }

    let session = nubeshelf::web::cookies::sign_session(
        &f.state.secret,
        nubeshelf::web::api::unix_now() + 60,
        f.state.store.session_version().unwrap(),
    );
    let authenticated = f
        .get_with_session("/api/stream?path=/movie.mp4", &session)
        .await;
    assert_eq!(authenticated.status, StatusCode::FOUND);

    // Opened, the same anonymous request is served — the gate, not the mock, was what refused it.
    f.state.settings.write().await.public_access = true;
    let anonymous = f.get("/api/stream?path=/movie.mp4").await;
    assert_eq!(anonymous.status, StatusCode::FOUND, "{}", anonymous.status);
}

#[actix_web::test]
async fn a_dot_segment_in_the_path_is_rejected() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    f.forbid_download_url("/a/b.mp4").await;

    let res = f.get("/api/stream?path=/a/%2e%2e/b.mp4").await;

    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.error_code(), "bad_request");
}

#[actix_web::test]
async fn a_missing_download_url_is_a_404_not_found() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    Mock::given(method("GET"))
        .and(request_path(item("/gone.mp4")))
        .and(query_param("$select", DOWNLOAD_SELECT))
        .respond_with(
            ResponseTemplate::new(404).set_body_json(json!({"error": {"code": "itemNotFound"}})),
        )
        .expect(1)
        .mount(&f.server)
        .await;

    let res = f.get("/api/stream?path=/gone.mp4").await;

    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(res.error_code(), "not_found");
}

#[actix_web::test]
async fn the_lock_walk_probes_the_file_itself_and_never_fails_open() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    // The self-inclusive walk probes the file path too; a 404 there means "no lock", anything else
    // means we do not know — and "do not know" must not be read as unlocked.
    f.mount_probe_failure("/movie.mp4").await;
    f.forbid_download_url("/movie.mp4").await;
    f.forbid_cdn().await;

    let res = f.get("/api/stream?path=/movie.mp4").await;

    assert_eq!(res.status, StatusCode::BAD_GATEWAY);
    assert_eq!(res.error_code(), "upstream");
}

#[actix_web::test]
async fn the_presigned_request_carries_only_the_range_header() {
    let f = Fixture::new().await;
    f.authorized(true, StreamMode::Proxy).await;
    f.mount_download_url("/movie.mp4", 1).await;
    f.mount_cdn_range("bytes=0-1", partial("bytes 0-1/10", b"01"))
        .await;

    let session = nubeshelf::web::cookies::sign_session(
        &f.state.secret,
        nubeshelf::web::api::unix_now() + 60,
        f.state.store.session_version().unwrap(),
    );
    let res = send(
        &f.state,
        test::TestRequest::get()
            .uri("/api/stream?path=/movie.mp4")
            .cookie(Cookie::new("session", session))
            .insert_header(("Range", "bytes=0-1")),
    )
    .await;
    assert_eq!(res.status, StatusCode::PARTIAL_CONTENT);

    let requests = f
        .server
        .received_requests()
        .await
        .expect("request recording");
    let cdn = requests
        .iter()
        .find(|request| request.url.path() == "/cdn/file" && request.headers.contains_key("range"))
        .expect("presigned request");
    // The CDN URL carries its own signature; our session, cookies and bearer token stay home.
    for name in ["cookie", "authorization", "x-forwarded-proto"] {
        assert!(!cdn.headers.contains_key(name), "{name} leaked upstream");
    }
}

#[actix_web::test]
async fn file_queries_are_joined_under_the_root() {
    let f = Fixture::new().await;
    f.authorized_rooted(true, StreamMode::Redirect, "/media")
        .await;
    f.mount_download_url("/media/movie.mp4", 1).await;
    f.forbid_download_url("/movie.mp4").await;
    let res = f.get("/api/stream?path=/movie.mp4").await;
    assert_eq!(res.status, StatusCode::FOUND);
    assert_eq!(res.header("location"), f.cdn_url());
}
