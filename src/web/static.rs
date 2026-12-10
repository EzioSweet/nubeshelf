//! The built frontend, embedded in the binary, and the fallback that serves it.
//!
//! Every path the API router does not claim lands in [`fallback`], which has to answer three
//! different questions depending on what was asked for:
//!
//! - an unknown `/api/…` path stays a JSON `not_found`, because a browser tab is not the only client
//!   and an API caller must never receive an HTML document where it parses an error envelope;
//! - a real bundle file (`/static/nubeshelf_frontend-<hash>.js`, its `<hash>_bg.wasm` sibling) is
//!   served from the embed, cached forever because its name changes with its content;
//! - anything else is a client-side route, so the shell (`index.html`) is served and the router in
//!   the browser decides what the path means.
//!
//! The bundle is embedded at compile time, so a binary built without a frontend has no shell at all.
//! Such a binary still starts and still serves the API; page routes answer 503 with a hint to build
//! the frontend (spec §8) rather than pretending to be an empty site.

use std::borrow::Cow;

use actix_web::http::Method;
use actix_web::http::header;
use actix_web::{HttpRequest, HttpResponse, Responder, ResponseError, web};
use rust_embed::RustEmbed;

use crate::web::api::ApiError;
use crate::web::stream::mime_for;

/// Trunk's output directory, read at compile time.
///
/// The folder must exist when the crate is compiled, which is why `frontend/dist/.gitkeep` is
/// committed: a fresh clone builds without anyone having run `trunk build`. The bundle itself is
/// not committed, so the only asset in that state is the placeholder — hence "was the frontend
/// built?" is answered by looking for `index.html`, never by counting assets.
#[derive(RustEmbed)]
#[folder = "frontend/dist/"]
struct Assets;

/// The shell every page route falls back to.
const INDEX: &str = "index.html";

/// What a content-hashed file may be cached for: a year, and `immutable` so the browser does not
/// even revalidate. Safe only because the name changes when the bytes do.
const IMMUTABLE: &str = "public, max-age=31536000, immutable";

/// What the shell is cached for: nothing. A redeploy replaces the shell, and the shell is the only
/// file that names the hashed bundles, so caching it would pin a browser to an old bundle.
const NO_CACHE: &str = "no-cache";

/// Shown when the binary was built without a frontend.
const UNBUILT_HINT: &str =
    "尚未构建前端资源。请先在 frontend/ 目录运行 trunk build --release，再重新构建二进制。\n";

/// Where page routes read their files from.
///
/// Production reads the embed; a test reads a fixed set, which is the only way the "frontend was
/// never built" branch can be exercised at all — an integration test always runs against a `dist`
/// that either has a shell or fails to compile.
trait Bundle {
    /// The bytes stored under `key`, exactly as stored: no path joining, no decoding.
    fn get(&self, key: &str) -> Option<Cow<'static, [u8]>>;
}

struct Embedded;

impl Bundle for Embedded {
    fn get(&self, key: &str) -> Option<Cow<'static, [u8]>> {
        Assets::get(key).map(|file| file.data)
    }
}

/// The app's default service: everything the router did not match, for any method.
///
/// Registered as the default service rather than as a `/{tail:.*}` resource so the router keeps first
/// refusal on every real route by construction — a catch-all resource registered after the API routes
/// behaves the same, but only until someone registers one before them.
pub async fn fallback(req: HttpRequest) -> impl Responder {
    let path = req.path();

    // The API keeps its own contract: an unknown endpoint is a JSON envelope for every method, which
    // is what it was before the SPA existed and what every existing API test asserts.
    if is_api(path) {
        return ApiError::not_found(format!("未找到接口：{} {}", req.method(), path))
            .error_response();
    }

    // A document is fetched, not posted. Serving the shell to a `POST /some/route` would answer a
    // wrong method with a page, so the method is refused instead — with the body left empty rather
    // than wrapped in the API envelope, which is reserved for `/api/`.
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return HttpResponse::MethodNotAllowed()
            .insert_header((header::ALLOW, "GET, HEAD"))
            .finish();
    }

    page_response(asset_key(path), &Embedded)
}

/// Whether a path belongs to the API namespace, and so must never be answered with HTML.
///
/// `/api` itself counts: it is not a page route anyone can navigate to, and a bare `/api` is far more
/// likely a probe than a typo for a client-side route.
fn is_api(path: &str) -> bool {
    path == "/api" || path.starts_with("/api/")
}

/// The bundle key a path names, if it can name one at all.
///
/// The path is used **as it arrived** — percent-decoding it would hand `..` and `/` to the lookup from
/// a request that never contained them. Keys are matched literally against the list of embedded files,
/// so a key that is not in that list resolves to nothing; the checks below make that boundary explicit
/// instead of relying on it, and reject the shapes that could never be an asset anyway: the empty
/// path, a directory (a trailing or doubled slash), dot segments, backslashes, and dotfiles
/// (`frontend/dist` holds a committed `.gitkeep`, which no browser should be able to fetch).
fn asset_key(path: &str) -> Option<&str> {
    let key = path.strip_prefix('/')?;
    if key.is_empty() || key.contains('\\') {
        return None;
    }
    if key
        .split('/')
        .any(|segment| segment.is_empty() || segment.starts_with('.'))
    {
        return None;
    }
    Some(key)
}

/// The response for a page request: the file it names, else the shell, else a hint to build it.
///
/// Split out from [`fallback`] so the unbuilt branch is reachable from a unit test.
fn page_response(key: Option<&str>, bundle: &dyn Bundle) -> HttpResponse {
    if let Some(key) = key {
        if let Some(data) = bundle.get(key) {
            return HttpResponse::Ok()
                .content_type(mime_for(key))
                .insert_header((header::CACHE_CONTROL, cache_control(key)))
                .body(data);
        }
    }

    match bundle.get(INDEX) {
        Some(shell) => HttpResponse::Ok()
            .content_type("text/html; charset=utf-8")
            .insert_header((header::CACHE_CONTROL, NO_CACHE))
            .body(shell),
        None => HttpResponse::ServiceUnavailable()
            .content_type("text/plain; charset=utf-8")
            .insert_header((header::CACHE_CONTROL, "no-store"))
            .body(UNBUILT_HINT),
    }
}

/// The `Cache-Control` for an asset that was found.
///
/// Keyed on the `static/` prefix, because that is where Trunk puts every content-hashed output
/// (`data-target-path="static"` in `frontend/index.html`): flat files named
/// `static/<name>-<hash>.js` and `static/<name>-<hash>_bg.wasm`. There is deliberately no
/// hash-shape or extension check on top of the prefix — the immutable rule follows the directory
/// Trunk is configured to hash into, and the MIME type comes from the extension via `mime_for`
/// (pinned for both `.js` and `.wasm` by `tests/api_static.rs`). Anything outside `static/`
/// (today only the shell) keeps the conservative `no-cache`.
fn cache_control(key: &str) -> &'static str {
    if key.starts_with("static/") {
        IMMUTABLE
    } else {
        NO_CACHE
    }
}

/// Registers the fallback as the app's default service.
///
/// actix allows exactly one default service, so this replaces the JSON-only 404 that stood here
/// before the SPA existed; the API branch of [`fallback`] keeps that answer identical.
pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.default_service(web::to(fallback));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bundle whose contents the test decides, including the empty one no integration test can build.
    struct Fixed(Vec<(&'static str, &'static [u8])>);

    impl Bundle for Fixed {
        fn get(&self, key: &str) -> Option<Cow<'static, [u8]>> {
            self.0
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, data)| Cow::Borrowed(*data))
        }
    }

    const SHELL: &[u8] = b"<!doctype html><div id=\"app\"></div>";
    const BUNDLE: &[u8] = b"console.log(1)";

    fn built() -> Fixed {
        Fixed(vec![
            (INDEX, SHELL),
            ("static/nubeshelf_frontend-abc12345.js", BUNDLE),
            ("static/nubeshelf_frontend-def67890_bg.wasm", BUNDLE),
            (".gitkeep", b""),
        ])
    }

    fn header_of(response: &HttpResponse, name: &str) -> Option<String> {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    }

    async fn body_of(response: HttpResponse) -> String {
        let body = actix_web::body::to_bytes(response.into_body())
            .await
            .expect("body reads");
        String::from_utf8_lossy(&body).into_owned()
    }

    // --- which path names an asset ------------------------------------------------

    #[test]
    fn a_plain_path_names_its_asset() {
        assert_eq!(
            asset_key("/static/nubeshelf_frontend-abc12345.js"),
            Some("static/nubeshelf_frontend-abc12345.js")
        );
        assert_eq!(
            asset_key("/static/nubeshelf_frontend-def67890_bg.wasm"),
            Some("static/nubeshelf_frontend-def67890_bg.wasm")
        );
        assert_eq!(asset_key("/logo.png"), Some("logo.png"));
    }

    #[test]
    fn the_root_and_a_trailing_slash_name_no_asset() {
        for path in ["/", "", "/static/", "/static//js", "/static/js/"] {
            assert_eq!(asset_key(path), None, "{path} must not name an asset");
        }
        // A bare `/static` cannot be told apart from a file called `static`, so it does name a key —
        // one no bundle contains, which is what keeps a directory from being listed.
        assert_eq!(asset_key("/static"), Some("static"));
        assert!(built().get("static").is_none());
    }

    #[test]
    fn dot_segments_and_dotfiles_name_no_asset() {
        for path in [
            "/../secret",
            "/..",
            "/.",
            "/./etc/passwd",
            "/static/../../../etc/passwd",
            "/.gitkeep",
            "/.env",
            "/static/.hidden.js",
        ] {
            assert_eq!(asset_key(path), None, "{path} must not name an asset");
        }
    }

    #[test]
    fn backslashes_name_no_asset() {
        assert_eq!(asset_key(r"/..\..\etc\passwd"), None);
        assert_eq!(asset_key(r"/static\js\index.js"), None);
    }

    #[test]
    fn an_encoded_traversal_is_left_encoded_and_matches_nothing() {
        // The key is never decoded, so `%2e%2e` stays text that cannot match a `..` path at all.
        assert_eq!(
            asset_key("/%2e%2e/%2e%2e/etc/passwd"),
            Some("%2e%2e/%2e%2e/etc/passwd")
        );
        assert!(asset_key("/%2e%2e/%2e%2e/etc/passwd").is_some());
        // It names a key, but no such key exists, so the lookup finds nothing and the shell answers.
        assert!(built().get("%2e%2e/%2e%2e/etc/passwd").is_none());
    }

    // --- the unbuilt frontend ------------------------------------------------------

    #[actix_web::test]
    async fn a_binary_without_a_frontend_answers_503_with_a_hint() {
        let response = page_response(Some("some/deep/route"), &Fixed(vec![]));

        assert_eq!(
            response.status(),
            actix_web::http::StatusCode::SERVICE_UNAVAILABLE
        );
        let content_type = header_of(&response, header::CONTENT_TYPE.as_str()).unwrap();
        assert!(content_type.starts_with("text/plain"), "{content_type}");
        assert!(
            body_of(response).await.contains("trunk build --release"),
            "the hint must say how to fix it"
        );
    }

    #[test]
    fn an_empty_bundle_serves_no_asset_even_when_one_is_asked_for() {
        let response = page_response(
            Some("static/nubeshelf_frontend-abc12345.js"),
            &Fixed(vec![]),
        );

        assert_eq!(
            response.status(),
            actix_web::http::StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[actix_web::test]
    async fn a_bundle_without_a_shell_is_still_unbuilt() {
        // The placeholder alone must not read as a built frontend: index.html is the test, not the
        // asset count.
        let only_placeholder = Fixed(vec![(".gitkeep", b"")]);
        let response = page_response(None, &only_placeholder);

        assert_eq!(
            response.status(),
            actix_web::http::StatusCode::SERVICE_UNAVAILABLE
        );
    }

    // --- cache headers -------------------------------------------------------------

    #[actix_web::test]
    async fn hashed_assets_are_immutable_and_the_shell_is_not() {
        let built = built();

        let asset = page_response(Some("static/nubeshelf_frontend-abc12345.js"), &built);
        assert_eq!(
            header_of(&asset, header::CACHE_CONTROL.as_str()).as_deref(),
            Some(IMMUTABLE)
        );
        assert_eq!(
            header_of(&asset, header::CONTENT_TYPE.as_str())
                .unwrap()
                .as_str(),
            "text/javascript"
        );
        assert_eq!(body_of(asset).await, "console.log(1)");

        let wasm = page_response(Some("static/nubeshelf_frontend-def67890_bg.wasm"), &built);
        assert_eq!(
            header_of(&wasm, header::CACHE_CONTROL.as_str()).as_deref(),
            Some(IMMUTABLE)
        );
        assert_eq!(
            header_of(&wasm, header::CONTENT_TYPE.as_str())
                .unwrap()
                .as_str(),
            "application/wasm"
        );

        let shell = page_response(None, &built);
        assert_eq!(
            header_of(&shell, header::CACHE_CONTROL.as_str()).as_deref(),
            Some(NO_CACHE)
        );
        assert!(
            header_of(&shell, header::CONTENT_TYPE.as_str())
                .unwrap()
                .starts_with("text/html")
        );
        assert_eq!(
            body_of(shell).await,
            "<!doctype html><div id=\"app\"></div>"
        );
    }

    #[test]
    fn only_the_hashed_prefix_is_immutable() {
        assert_eq!(
            cache_control("static/nubeshelf_frontend-abc12345.js"),
            IMMUTABLE
        );
        assert_eq!(
            cache_control("static/nubeshelf_frontend-def67890_bg.wasm"),
            IMMUTABLE
        );
        assert_eq!(cache_control("index.html"), NO_CACHE);
        assert_eq!(cache_control("favicon.ico"), NO_CACHE);
    }

    #[actix_web::test]
    async fn a_missing_asset_falls_back_to_the_shell_not_to_a_404() {
        let response = page_response(Some("some/deep/route"), &built());

        assert_eq!(response.status(), actix_web::http::StatusCode::OK);
        assert_eq!(
            body_of(response).await,
            "<!doctype html><div id=\"app\"></div>"
        );
    }

    #[actix_web::test]
    async fn a_dotfile_in_the_bundle_is_never_reachable() {
        // `.gitkeep` really is embedded; the key rule is what keeps it private.
        let response = page_response(asset_key("/.gitkeep"), &built());

        assert_eq!(
            body_of(response).await,
            "<!doctype html><div id=\"app\"></div>"
        );
    }

    // --- the api namespace ---------------------------------------------------------

    #[test]
    fn only_api_paths_take_the_json_branch() {
        assert!(is_api("/api"));
        assert!(is_api("/api/nope"));
        assert!(is_api("/api/list"));
        assert!(!is_api("/apiary"));
        assert!(!is_api("/"));
        assert!(!is_api("/some/api/route"));
    }
}
