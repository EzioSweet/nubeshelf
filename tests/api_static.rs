use actix_web::http::{header, Method, StatusCode};
use actix_web::web::Data;
use actix_web::{test, App};
use one_go::build_app_state;
use serde_json::Value;

/// The shell every page route must answer with, as Rsbuild emits it (Task 14).
const SHELL_MARKER: &str = "<div id=\"app\">";

const IMMUTABLE: &str = "public, max-age=31536000, immutable";

struct Res {
    status: StatusCode,
    content_type: String,
    body: String,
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
        App::new().configure(move |cfg| one_go::configure_app(cfg, state.clone())),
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
    let body = String::from_utf8_lossy(&test::read_body(resp).await).into_owned();
    Res {
        status,
        content_type,
        body,
        headers,
    }
}

async fn get(uri: &str) -> Res {
    request(Method::GET, uri).await
}

/// The first `/static/...` reference in the built shell, e.g. `/static/js/index.f58d553c74.js`.
///
/// Read from the shell rather than hardcoded: the name carries a content hash that changes whenever
/// the frontend is rebuilt.
fn first_static_asset(shell: &str) -> String {
    let start = shell
        .find("\"/static/")
        .expect("the built shell references at least one /static/ asset");
    let rest = &shell[start + 1..];
    let end = rest.find('"').expect("asset reference is quoted");
    rest[..end].to_string()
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

    assert!(
        res.content_type().contains("javascript"),
        "{asset} declared {:?}",
        res.content_type()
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
