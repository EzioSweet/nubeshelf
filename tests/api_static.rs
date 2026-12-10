use actix_web::http::{Method, StatusCode, header};
use actix_web::web::Data;
use actix_web::{App, test};
use nubeshelf::build_app_state;
use serde_json::Value;

/// The shell every page route must answer with, as Trunk emits it.
const SHELL_MARKER: &str = "<div id=\"app\">";

const IMMUTABLE: &str = "public, max-age=31536000, immutable";

struct Res {
    status: StatusCode,
    content_type: String,
    body: String,
    /// The raw bytes, for the binary WASM asset whose lossy `body` cannot prove it is not the shell.
    bytes: Vec<u8>,
    headers: Vec<(String, String)>,
}

impl Res {
    fn content_type(&self) -> &str {
        &self.content_type
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn error_code(&self) -> String {
        let body: Value = serde_json::from_str(&self.body).expect("json body");
        body["error"]["code"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }
}

async fn request(method: Method, uri: &str) -> Res {
    let dir = tempfile::tempdir().expect("temp dir");
    let state = Data::new(build_app_state(dir.path()).expect("build app state"));
    // Built exactly as the binary builds it, so the static wiring sits where it sits in production.
    let app = test::init_service(
        App::new().configure(move |cfg| nubeshelf::configure_app(cfg, state.clone())),
    )
    .await;
    let resp = test::call_service(
        &app,
        test::TestRequest::default()
            .method(method)
            .uri(uri)
            .to_request(),
    )
    .await;
    let status = resp.status();
    let headers: Vec<(String, String)> = resp
        .headers()
        .iter()
        .map(|(key, value)| {
            (
                key.to_string(),
                value.to_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    let content_type = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let raw = test::read_body(resp).await;
    let body = String::from_utf8_lossy(&raw).into_owned();
    Res {
        status,
        content_type,
        body,
        bytes: raw.to_vec(),
        headers,
    }
}

async fn get(uri: &str) -> Res {
    request(Method::GET, uri).await
}

/// Every `/static/...` reference in the built shell, in order of appearance.
///
/// Trunk names its assets flat under `static/` with a content hash — e.g.
/// `/static/nubeshelf_frontend-1c84f8ea45a3dd6.js` and
/// `/static/nubeshelf_frontend-b4258c14b05e5e33_bg.wasm` — and quotes them two ways: single quotes in
/// the inline module script (`import init from '/static/….js'`, `module_or_path: '/static/….wasm'`)
/// and double quotes in the `href` attributes. Both are accepted here.
/// Read from the shell rather than hardcoded: the names carry content hashes that change whenever
/// the frontend is rebuilt.
fn static_asset_urls(shell: &str) -> Vec<String> {
    let mut urls: Vec<String> = Vec::new();
    let mut rest = shell;
    while let Some(start) = rest.find("/static/") {
        let tail = &rest[start..];
        let end = tail
            .find(|c| c == '"' || c == '\'')
            .expect("asset reference is quoted");
        let url = tail[..end].to_string();
        if !urls.contains(&url) {
            urls.push(url);
        }
        rest = &tail[end..];
    }
    urls
}

/// The first `/static/…` reference with the given suffix (`.js` or `.wasm`), extracted separately
/// so the JS and WASM contracts are each pinned against their own asset.
fn asset_with_suffix(shell: &str, suffix: &str) -> String {
    static_asset_urls(shell)
        .into_iter()
        .find(|url| url.ends_with(suffix))
        .unwrap_or_else(|| {
            panic!("the built shell references at least one /static/…{suffix} asset")
        })
}

/// The Trunk JS glue/wrapper asset, e.g. `/static/nubeshelf_frontend-1c84f8ea45a3dd6.js`.
fn first_static_asset(shell: &str) -> String {
    asset_with_suffix(shell, ".js")
}

/// The Trunk WASM binary, e.g. `/static/nubeshelf_frontend-b4258c14b05e5e33_bg.wasm`.
fn first_wasm_asset(shell: &str) -> String {
    asset_with_suffix(shell, ".wasm")
}

// --- the SPA shell -------------------------------------------------------------

#[actix_web::test]
async fn root_serves_the_spa_shell_as_html() {
    let res = get("/").await;

    assert_eq!(res.status, StatusCode::OK);
    assert!(
        res.content_type().starts_with("text/html"),
        "content type was {:?}",
        res.content_type()
    );
    assert!(res.body.contains(SHELL_MARKER), "body was {:?}", res.body);
}

#[actix_web::test]
async fn a_deep_spa_route_falls_back_to_the_shell() {
    let res = get("/some/deep/route").await;

    assert_eq!(res.status, StatusCode::OK);
    assert!(
        res.content_type().starts_with("text/html"),
        "content type was {:?}",
        res.content_type()
    );
    assert!(res.body.contains(SHELL_MARKER), "body was {:?}", res.body);
}

#[actix_web::test]
async fn a_missing_file_like_path_falls_back_to_the_shell() {
    // The router cannot tell a client-side route from a typo'd asset, so both get the shell.
    let res = get("/no-such-file.png").await;

    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains(SHELL_MARKER), "body was {:?}", res.body);
}

#[actix_web::test]
async fn head_is_answered_like_get() {
    let res = request(Method::HEAD, "/").await;

    assert_eq!(res.status, StatusCode::OK);
    assert!(
        res.content_type().starts_with("text/html"),
        "content type was {:?}",
        res.content_type()
    );
}

// --- cache headers -------------------------------------------------------------

#[actix_web::test]
async fn the_shell_is_never_cached() {
    for uri in ["/", "/some/deep/route"] {
        let res = get(uri).await;

        assert_eq!(
            res.header(header::CACHE_CONTROL.as_str()),
            Some("no-cache"),
            "{uri} must be revalidated so a redeploy is picked up"
        );
    }
}

#[actix_web::test]
async fn a_content_hashed_asset_is_served_immutable() {
    let shell = get("/").await;
    let asset = first_static_asset(&shell.body);
    let res = get(&asset).await;

    assert_eq!(res.status, StatusCode::OK, "asset {asset} missing");
    assert_eq!(
        res.header(header::CACHE_CONTROL.as_str()),
        Some(IMMUTABLE),
        "{asset} is content-hashed and may be cached forever"
    );
    assert!(
        !res.content_type().starts_with("text/html"),
        "asset {asset} was served the shell instead of itself"
    );
    assert!(!res.body.is_empty(), "asset {asset} came back empty");
    assert!(
        !res.body.contains(SHELL_MARKER),
        "asset {asset} was served the shell"
    );
}

#[actix_web::test]
async fn a_hashed_script_declares_a_script_content_type() {
    let shell = get("/").await;
    let asset = first_static_asset(&shell.body);
    let res = get(&asset).await;

    assert_eq!(res.status, StatusCode::OK, "asset {asset} missing");
    assert!(
        res.content_type().contains("javascript"),
        "{asset} declared {:?}",
        res.content_type()
    );
    assert_eq!(
        res.header(header::CACHE_CONTROL.as_str()),
        Some(IMMUTABLE),
        "{asset} is content-hashed and may be cached forever"
    );
    assert!(!res.body.is_empty(), "asset {asset} came back empty");
    assert!(
        !res.body.contains(SHELL_MARKER),
        "asset {asset} was served the shell instead of itself"
    );
}

#[actix_web::test]
async fn a_hashed_wasm_asset_is_application_wasm_and_immutable() {
    let shell = get("/").await;
    let asset = first_wasm_asset(&shell.body);
    let res = get(&asset).await;

    assert_eq!(res.status, StatusCode::OK, "asset {asset} missing");
    assert_eq!(
        res.content_type()
            .split(';')
            .next()
            .unwrap_or_default()
            .trim(),
        "application/wasm",
        "{asset} declared {:?}",
        res.content_type()
    );
    assert_eq!(
        res.header(header::CACHE_CONTROL.as_str()),
        Some(IMMUTABLE),
        "{asset} is content-hashed and may be cached forever"
    );
    assert!(!res.bytes.is_empty(), "asset {asset} came back empty");
    // The wasm magic number, so passing cannot be the shell served by mistake.
    assert_eq!(
        &res.bytes[..4],
        b"\0asm",
        "{asset} was served something that is not a wasm binary"
    );
    assert!(
        !res.body.contains(SHELL_MARKER),
        "asset {asset} was served the shell instead of itself"
    );
}

// --- the API stays JSON --------------------------------------------------------

#[actix_web::test]
async fn an_unknown_api_path_is_a_json_not_found() {
    let res = get("/api/nope").await;

    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert!(
        res.content_type().starts_with("application/json"),
        "content type was {:?}",
        res.content_type()
    );
    assert_eq!(res.error_code(), "not_found");
    assert!(
        !res.body.contains(SHELL_MARKER),
        "an API miss must never be the SPA shell: {:?}",
        res.body
    );
}

#[actix_web::test]
async fn an_unknown_api_path_is_json_for_every_method() {
    // The API branch runs before the method rule, so a POST keeps the shared envelope too.
    for method in [Method::POST, Method::PUT, Method::DELETE] {
        let res = request(method.clone(), "/api/nope").await;

        assert_eq!(res.status, StatusCode::NOT_FOUND, "{method} /api/nope");
        assert_eq!(res.error_code(), "not_found", "{method} /api/nope");
    }
}

#[actix_web::test]
async fn the_api_prefix_itself_is_a_json_not_found() {
    let res = get("/api").await;

    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(res.error_code(), "not_found");
}

#[actix_web::test]
async fn health_is_untouched_by_the_static_wiring() {
    let res = get("/api/health").await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.body, "{\"ok\":true}");
}

// --- methods -------------------------------------------------------------------

#[actix_web::test]
async fn a_post_to_a_page_route_is_method_not_allowed() {
    // Pinned: the shell is a document, so a POST to a page route is a wrong method, not a miss.
    let res = request(Method::POST, "/some/deep/route").await;

    assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED);
    let allowed = res.header(header::ALLOW.as_str()).unwrap_or_default();
    assert!(
        allowed.contains("GET"),
        "Allow should name GET, was {allowed:?}"
    );
    assert!(
        !res.body.contains(SHELL_MARKER),
        "a POST must never be served the shell: {:?}",
        res.body
    );
}

// --- path safety ---------------------------------------------------------------

#[actix_web::test]
async fn traversal_cannot_escape_the_asset_folder() {
    // Nothing here may read a file outside frontend/dist: the answer is always the shell, never the
    // file's contents.
    for uri in [
        "/../secret",
        "/%2e%2e/%2e%2e/etc/passwd",
        "/..%2f..%2fetc%2fpasswd",
        "/static/../../../etc/passwd",
        "/static/js/../../../../etc/passwd",
        "/%2e%2e%2f%2e%2e%2fetc%2fpasswd",
        "/./../etc/passwd",
        r"/..\..\etc\passwd",
    ] {
        let res = get(uri).await;

        assert_eq!(res.status, StatusCode::OK, "{uri} answered {}", res.status);
        assert!(
            !res.body.contains("root:"),
            "{uri} leaked file contents: {:?}",
            res.body
        );
        assert!(
            !res.body.contains("secret"),
            "{uri} leaked file contents: {:?}",
            res.body
        );
        assert!(
            res.body.contains(SHELL_MARKER),
            "{uri} returned neither the shell nor an error"
        );
    }
}

#[actix_web::test]
async fn a_dotfile_is_never_served() {
    // frontend/dist holds a committed .gitkeep; it is embedded but must not be reachable.
    let res = get("/.gitkeep").await;

    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains(SHELL_MARKER), "body was {:?}", res.body);
}

#[actix_web::test]
async fn a_directory_is_never_listed() {
    // Only exact asset keys hit; a prefix falls through to the shell instead of listing children.
    for uri in ["/static", "/static/", "/static/js", "/static/js/"] {
        let res = get(uri).await;

        assert_eq!(res.status, StatusCode::OK, "{uri}");
        assert!(
            res.body.contains(SHELL_MARKER),
            "{uri} was not the shell: {:?}",
            res.body
        );
    }
}

#[actix_web::test]
async fn a_query_string_does_not_reach_the_asset_lookup() {
    let shell = get("/").await;
    let asset = first_static_asset(&shell.body);
    let res = get(&format!("{asset}?v=2")).await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.header(header::CACHE_CONTROL.as_str()), Some(IMMUTABLE));
}

// The unbuilt-frontend 503 cannot be produced from an integration test: `frontend/dist/index.html`
// is present for the whole test run, and rust-embed resolves the same folder for every test binary.
// `src/web/static.rs` covers that branch as a unit test instead.
