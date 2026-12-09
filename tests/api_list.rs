use actix_web::cookie::Cookie;
use actix_web::http::StatusCode;
use actix_web::web::Data;
use actix_web::{test, App};
use nubeshelf::store::Settings;
use nubeshelf::util::graph_escape;
use nubeshelf::{build_app_state_with, AppState};
use serde_json::{json, Value};
use wiremock::matchers::{method, path as request_path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TENANT: &str = "contoso-tenant";
const TOKEN_PATH: &str = "/contoso-tenant/oauth2/v2.0/token";
const LIST_SELECT: &str = "id,name,size,folder,file,image,video,audio,lastModifiedDateTime";

struct Fixture {
    state: Data<AppState>,
    server: MockServer,
    _dir: tempfile::TempDir,
}

impl Fixture {
    async fn new() -> Self {
        Self::with_max_items(100).await
    }

    async fn with_max_items(max_items: usize) -> Self {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().expect("temp dir");
        let state = build_app_state_with(
            dir.path(),
            nubeshelf::graph::OAuthEndpoints { base: server.uri() },
            format!("{}/v1.0", server.uri()),
            max_items,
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
    async fn authorized(&self, public_access: bool) {
        self.state
            .store
            .set_str("meta:refresh_token", "rt1")
            .expect("seed refresh token");
        let settings = Settings {
            tenant: TENANT.to_string(),
            client_id: "client-id".to_string(),
            client_secret: "client-secret".to_string(),
            public_access,
            ..Settings::default()
        };
        *self.state.settings.write().await = settings.clone();
        self.state.tokens.update_settings(&settings);
    }

    /// 如 authorized，但把根设为 `root`（直接写内存设置，镜像 put_settings 发布后的状态）。
    async fn authorized_rooted(&self, root: &str) {
        let settings = Settings {
            tenant: TENANT.to_string(),
            client_id: "client-id".to_string(),
            client_secret: "client-secret".to_string(),
            public_access: true,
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

    async fn mount_children(&self, dir: &str, body: Value, times: u64) {
        Mock::given(method("GET"))
            .and(request_path(children_path(dir)))
            .and(query_param("$select", LIST_SELECT))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .expect(times)
            .mount(&self.server)
            .await;
    }

    /// Fails the test if the children endpoint is reached at all.
    async fn forbid_children(&self, dir: &str) {
        Mock::given(method("GET"))
            .and(request_path(children_path(dir)))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&self.server)
            .await;
    }

    async fn mount_locked(&self, dir: &str) {
        self.mount_probe(
            dir,
            ResponseTemplate::new(200).set_body_json(json!({"id": "pwd"})),
        )
        .await;
    }

    async fn mount_probe(&self, dir: &str, template: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(request_path(probe_path(dir)))
            .and(query_param("$select", "id"))
            .respond_with(template)
            .mount(&self.server)
            .await;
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
    body: Vec<u8>,
}

impl Res {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("json body")
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    fn error_code(&self) -> String {
        self.json()["error"]["code"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    fn names(&self) -> Vec<String> {
        self.json()["items"]
            .as_array()
            .expect("items array")
            .iter()
            .map(|item| item["name"].as_str().unwrap_or_default().to_string())
            .collect()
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
    let body = test::read_body(resp).await.to_vec();
    Res { status, body }
}

fn probe_path(dir: &str) -> String {
    if dir == "/" {
        "/v1.0/me/drive/root:/.password".to_string()
    } else {
        format!("/v1.0/me/drive/root:{}/.password", graph_escape(dir))
    }
}

fn children_path(dir: &str) -> String {
    if dir == "/" {
        "/v1.0/me/drive/root/children".to_string()
    } else {
        format!("/v1.0/me/drive/root:{}:/children", graph_escape(dir))
    }
}

fn file(id: &str, name: &str) -> Value {
    json!({"id": id, "name": name, "file": {"mimeType": "text/plain"}, "size": 10})
}

fn folder(id: &str, name: &str) -> Value {
    json!({"id": id, "name": name, "folder": {"childCount": 0}})
}

#[actix_web::test]
async fn normal_listing_filters_hidden_entries() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_children(
        "/",
        json!({"value": [
            {"id": "1", "name": ".password", "file": {}, "size": 3},
            {"id": "2", "name": ".hidden", "file": {}, "size": 1},
            folder("3", "文件夹"),
            {"id": "4", "name": "a.txt", "file": {}, "size": 10,
             "lastModifiedDateTime": "2025-01-01T00:00:00Z"},
        ]}),
        1,
    )
    .await;

    let res = f.get("/api/list?path=/").await;
    assert_eq!(res.status, StatusCode::OK);
    let body = res.json();
    assert_eq!(body["path"], "/");
    assert_eq!(body["locked"], false);
    assert!(body["lockedAt"].is_null());
    assert_eq!(body["truncated"], false);
    assert_eq!(res.names(), ["文件夹".to_string(), "a.txt".to_string()]);

    let items = body["items"].as_array().expect("items array");
    assert_eq!(items[0]["id"], "3");
    assert_eq!(items[0]["kind"], "folder");
    assert!(items[0]["size"].is_null());
    assert!(items[0]["progress"].is_null());
    assert_eq!(items[1]["id"], "4");
    assert_eq!(items[1]["kind"], "file");
    assert_eq!(items[1]["size"], 10);
    assert_eq!(items[1]["modified"], "2025-01-01T00:00:00Z");
}

#[actix_web::test]
async fn a_locked_ancestor_hides_the_listing_with_http_200() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_locked("/a").await;
    f.forbid_children("/a/b").await;

    let res = f.get("/api/list?path=/a/b").await;
    assert_eq!(res.status, StatusCode::OK);
    let body = res.json();
    assert_eq!(body["path"], "/a/b");
    assert_eq!(body["locked"], true);
    assert_eq!(body["lockedAt"], "/a");
    assert_eq!(body["truncated"], false);
    assert_eq!(body["items"].as_array().expect("items array").len(), 0);
}

#[actix_web::test]
async fn a_directory_with_its_own_password_is_locked() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_locked("/a").await;
    f.forbid_children("/a").await;

    let res = f.get("/api/list?path=/a").await;
    assert_eq!(res.status, StatusCode::OK);
    let body = res.json();
    assert_eq!(body["locked"], true);
    assert_eq!(body["lockedAt"], "/a");
    assert_eq!(body["items"].as_array().expect("items array").len(), 0);
}

#[actix_web::test]
async fn folders_come_first_then_names_case_insensitively() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_children(
        "/",
        json!({"value": [
            file("1", "b.TXT"),
            folder("2", "Photos"),
            file("3", "apple.txt"),
            folder("4", "docs"),
            folder("5", "report"),
            file("6", "report"),
        ]}),
        1,
    )
    .await;

    let res = f.get("/api/list?path=/").await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(
        res.names(),
        [
            "docs".to_string(),
            "Photos".to_string(),
            "report".to_string(),
            "apple.txt".to_string(),
            "b.TXT".to_string(),
            "report".to_string(),
        ]
    );
    let kinds: Vec<String> = res.json()["items"]
        .as_array()
        .expect("items array")
        .iter()
        .map(|item| item["kind"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        kinds,
        ["folder", "folder", "folder", "file", "file", "file"]
    );
}

#[actix_web::test]
async fn two_identical_requests_hit_the_graph_once() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_children(
        "/",
        json!({"value": [file("1", "a.txt"), {"id": "2", "name": ".hidden", "file": {}}]}),
        1,
    )
    .await;

    let first = f.get("/api/list?path=/").await;
    let second = f.get("/api/list?path=/").await;

    assert_eq!(first.status, StatusCode::OK);
    assert_eq!(second.status, StatusCode::OK);
    assert_eq!(first.names(), ["a.txt".to_string()]);
    assert_eq!(second.names(), ["a.txt".to_string()]);
}

#[actix_web::test]
async fn case_and_trailing_slash_variants_share_the_cache_entry() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_children("/a/b", json!({"value": [file("1", "a.txt")]}), 1)
        .await;

    let first = f.get("/api/list?path=/a/b").await;
    let second = f.get("/api/list?path=/A/B/").await;

    assert_eq!(first.status, StatusCode::OK);
    assert_eq!(second.status, StatusCode::OK);
    assert_eq!(second.json()["path"], "/a/b");
    assert_eq!(second.names(), ["a.txt".to_string()]);
}

#[actix_web::test]
async fn truncated_is_passed_through() {
    let f = Fixture::with_max_items(2).await;
    f.authorized(true).await;
    f.mount_children(
        "/",
        json!({"value": [file("1", "a.txt"), file("2", "b.txt"), file("3", "c.txt")]}),
        1,
    )
    .await;

    let res = f.get("/api/list?path=/").await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["truncated"], true);
    assert_eq!(res.names().len(), 2);
}

#[actix_web::test]
async fn a_dot_segment_in_the_path_is_rejected() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.forbid_children("/").await;

    let res = f.get("/api/list?path=/a/%2e%2e/b").await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.error_code(), "bad_request");
}

/// The read gate is `publicAccess || adminAuthenticated`: open by default, closed by the switch, and
/// an admin session satisfies it either way. The directory lock is independent of both.
#[actix_web::test]
async fn listing_follows_the_public_access_switch() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_children("/", json!({"value": [file("1", "a.txt")]}), 1)
        .await;

    // Open: no cookie needed at all.
    let anonymous = f.get("/api/list?path=/").await;
    assert_eq!(anonymous.status, StatusCode::OK, "{}", anonymous.text());
    assert_eq!(anonymous.names(), ["a.txt".to_string()]);

    // Closed: the same request is refused, and the admin session is what satisfies it.
    f.state.settings.write().await.public_access = false;
    let anonymous = f.get("/api/list?path=/").await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    assert_eq!(anonymous.error_code(), "unauthorized");

    let session = nubeshelf::web::cookies::sign_session(
        &f.state.secret,
        nubeshelf::web::api::unix_now() + 60,
        f.state.store.session_version().unwrap(),
    );
    let authenticated = f.get_with_session("/api/list?path=/", &session).await;
    assert_eq!(
        authenticated.status,
        StatusCode::OK,
        "{}",
        authenticated.text()
    );
    assert_eq!(authenticated.names(), ["a.txt".to_string()]);
}

/// A locked directory answers 200 `locked` to whoever may read at all, and a 401 to whoever may not:
/// the gate comes before the lock walk, and public access never bypasses a lock.
#[actix_web::test]
async fn a_directory_lock_behaves_the_same_in_both_access_modes() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_locked("/a").await;
    f.forbid_children("/a").await;

    let public = f.get("/api/list?path=/a").await;
    assert_eq!(public.status, StatusCode::OK, "{}", public.text());
    assert_eq!(public.json()["locked"], true);
    assert_eq!(public.json()["lockedAt"], "/a");
    assert_eq!(public.json()["items"].as_array().unwrap().len(), 0);

    f.state.settings.write().await.public_access = false;
    let refused = f.get("/api/list?path=/a").await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);

    let session = nubeshelf::web::cookies::sign_session(
        &f.state.secret,
        nubeshelf::web::api::unix_now() + 60,
        f.state.store.session_version().unwrap(),
    );
    let locked = f.get_with_session("/api/list?path=/a", &session).await;
    assert_eq!(locked.status, StatusCode::OK, "{}", locked.text());
    assert_eq!(locked.json()["locked"], true);
    assert_eq!(locked.json()["lockedAt"], "/a");
}

/// The public listing never carries the admin's playback positions; the admin listing does.
#[actix_web::test]
async fn a_public_listing_reports_no_progress() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_children(
        "/",
        json!({"value": [
            {"id": "vid", "name": "v.mp4", "file": {"mimeType": "video/mp4"}, "size": 10,
             "video": {"height": 1}},
        ]}),
        1,
    )
    .await;

    let session = nubeshelf::web::cookies::sign_session(
        &f.state.secret,
        nubeshelf::web::api::unix_now() + 60,
        f.state.store.session_version().unwrap(),
    );
    let put = send(
        &f.state,
        test::TestRequest::put()
            .uri("/api/progress")
            .cookie(Cookie::new("session", session.clone()))
            .set_json(json!({"itemId": "vid", "positionMs": 500, "durationMs": 1_000})),
    )
    .await;
    assert_eq!(put.status, StatusCode::OK);

    // The admin's own read populated the cache; the anonymous read of that same page must not see
    // the position, and the admin's next read must still see it.
    let admin = f.get_with_session("/api/list?path=/", &session).await;
    assert_eq!(
        admin.json()["items"][0]["progress"],
        json!({"positionMs": 500, "durationMs": 1_000})
    );

    let public = f.get("/api/list?path=/").await;
    assert_eq!(public.status, StatusCode::OK);
    assert!(public.json()["items"][0]["progress"].is_null());

    let admin = f.get_with_session("/api/list?path=/", &session).await;
    assert_eq!(
        admin.json()["items"][0]["progress"],
        json!({"positionMs": 500, "durationMs": 1_000})
    );
}

#[actix_web::test]
async fn a_missing_refresh_token_is_a_503_unconfigured() {
    let f = Fixture::new().await;
    // No refresh token in sled: the token manager reports `NotConfigured`. That is *not* an upstream
    // failure — nothing was asked of Graph — so it gets its own code: a visitor seeing `upstream` would
    // be told to retry a request that cannot succeed until an admin connects the drive, and a client
    // that treats every 502 as "no drive connected" would say the same to a merely throttled one.
    let res = f.get("/api/list?path=/").await;
    assert_eq!(res.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(res.error_code(), "unconfigured");
    assert!(res.json()["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .contains("授权"));
}

#[actix_web::test]
async fn a_rejected_refresh_token_asks_for_reauthorization_without_a_401() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    // The token endpoint refuses the stored refresh token, so the drive is unreachable.
    Mock::given(method("POST"))
        .and(request_path(TOKEN_PATH))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({"error": "invalid_grant"})))
        .with_priority(1)
        .mount(&f.server)
        .await;
    f.forbid_children("/").await;

    let res = f.get("/api/list?path=/").await;
    // 401 would send the browser to the site-password screen, which cannot fix a dead token.
    assert_ne!(res.status, StatusCode::UNAUTHORIZED);
    assert_eq!(res.status, StatusCode::INTERNAL_SERVER_ERROR);
    // The code, not only the status, has to say "re-authorize": a routine token expiry must stay
    // distinguishable from a genuine server bug (`internal`).
    assert_eq!(res.error_code(), "reauthorize");
    assert!(res.json()["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .contains("重新授权"));
}

#[actix_web::test]
async fn an_unlocked_cookie_lifts_the_lock_on_that_directory() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_locked("/a").await;
    f.mount_children("/a", json!({"value": [file("1", "a.txt")]}), 1)
        .await;

    let token = nubeshelf::web::cookies::sign_unlock(
        &f.state.secret,
        nubeshelf::web::api::unix_now() + 60,
        &["/a".to_string()],
    );
    let res = send(
        &f.state,
        test::TestRequest::get()
            .uri("/api/list?path=/a")
            .cookie(Cookie::new("unlocked", token)),
    )
    .await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["locked"], false);
    assert_eq!(res.names(), ["a.txt".to_string()]);
}

#[actix_web::test]
async fn an_unlocked_ancestor_lifts_the_lock_for_its_descendants() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_locked("/a").await;
    f.mount_children("/a/b", json!({"value": [file("1", "b.txt")]}), 1)
        .await;

    // The cookie names the locked ancestor, not the request path: unlocking `/a` must also open
    // everything reachable through it, otherwise the UI would have to unlock each child in turn.
    let token = nubeshelf::web::cookies::sign_unlock(
        &f.state.secret,
        nubeshelf::web::api::unix_now() + 60,
        &["/a".to_string()],
    );
    let res = send(
        &f.state,
        test::TestRequest::get()
            .uri("/api/list?path=/a/b")
            .cookie(Cookie::new("unlocked", token)),
    )
    .await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["locked"], false);
    assert!(res.json()["lockedAt"].is_null());
    assert_eq!(res.names(), ["b.txt".to_string()]);
}

#[actix_web::test]
async fn a_forged_unlocked_cookie_does_not_lift_the_lock() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_locked("/a").await;
    f.forbid_children("/a").await;

    let token = nubeshelf::web::cookies::sign_unlock(
        b"other-secret",
        nubeshelf::web::api::unix_now() + 60,
        &["/a".to_string()],
    );
    let res = send(
        &f.state,
        test::TestRequest::get()
            .uri("/api/list?path=/a")
            .cookie(Cookie::new("unlocked", token)),
    )
    .await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["locked"], true);
    assert_eq!(res.json()["lockedAt"], "/a");
}

#[actix_web::test]
async fn a_locked_response_is_not_written_to_the_list_cache() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_locked("/a").await;
    f.mount_children("/a", json!({"value": [file("1", "a.txt")]}), 1)
        .await;

    let locked = f.get("/api/list?path=/a").await;
    assert_eq!(locked.json()["locked"], true);

    let token = nubeshelf::web::cookies::sign_unlock(
        &f.state.secret,
        nubeshelf::web::api::unix_now() + 60,
        &["/a".to_string()],
    );
    let unlocked = send(
        &f.state,
        test::TestRequest::get()
            .uri("/api/list?path=/a")
            .cookie(Cookie::new("unlocked", token)),
    )
    .await;

    assert_eq!(unlocked.json()["locked"], false);
    assert_eq!(unlocked.names(), ["a.txt".to_string()]);
}

#[actix_web::test]
async fn a_cached_listing_never_bypasses_a_lock() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    let cached = nubeshelf::graph::ListResult {
        items: vec![nubeshelf::graph::Item {
            id: "1".to_string(),
            name: "a.txt".to_string(),
            kind: nubeshelf::graph::ItemKind::File,
            size: None,
            modified: None,
        }],
        truncated: false,
    };
    f.state
        .caches
        .lists
        .insert("/a".to_string(), std::sync::Arc::new(cached))
        .await;
    f.mount_locked("/a").await;
    f.forbid_children("/a").await;

    let res = f.get("/api/list?path=/a").await;
    assert_eq!(res.json()["locked"], true);
    assert_eq!(res.json()["lockedAt"], "/a");
    assert_eq!(
        res.json()["items"].as_array().expect("items array").len(),
        0
    );
}

#[actix_web::test]
async fn hidden_entries_are_filtered_out_of_cached_listings() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    let cached = nubeshelf::graph::ListResult {
        items: vec![
            nubeshelf::graph::Item {
                id: "1".to_string(),
                name: ".password".to_string(),
                kind: nubeshelf::graph::ItemKind::File,
                size: None,
                modified: None,
            },
            nubeshelf::graph::Item {
                id: "2".to_string(),
                name: "a.txt".to_string(),
                kind: nubeshelf::graph::ItemKind::File,
                size: None,
                modified: None,
            },
        ],
        truncated: false,
    };
    f.state
        .caches
        .lists
        .insert("/".to_string(), std::sync::Arc::new(cached))
        .await;
    f.forbid_children("/").await;

    let res = f.get("/api/list?path=/").await;
    assert_eq!(res.names(), ["a.txt".to_string()]);
}

#[actix_web::test]
async fn a_missing_path_defaults_to_the_root() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_children("/", json!({"value": [file("1", "a.txt")]}), 1)
        .await;

    let res = f.get("/api/list").await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["path"], "/");
    assert_eq!(res.names(), ["a.txt".to_string()]);
}

#[actix_web::test]
async fn an_upstream_listing_failure_is_a_502_upstream() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    Mock::given(method("GET"))
        .and(request_path(children_path("/")))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .expect(1)
        .mount(&f.server)
        .await;

    let res = f.get("/api/list?path=/").await;
    assert_eq!(res.status, StatusCode::BAD_GATEWAY);
    assert_eq!(res.error_code(), "upstream");
}

#[actix_web::test]
async fn a_throttled_listing_stays_a_retryable_502_upstream() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    // Graph throttling is the case the *client* must not mistake for "no drive connected": a 429 is
    // transient and a retry really does fix it, so it keeps the shared `upstream` code rather than the
    // `unconfigured` one the SPA sends a visitor to the admin for.
    Mock::given(method("GET"))
        .and(request_path(children_path("/")))
        .respond_with(ResponseTemplate::new(429).set_body_string("TooManyRequests"))
        .expect(1)
        .mount(&f.server)
        .await;

    let res = f.get("/api/list?path=/").await;
    assert_eq!(res.status, StatusCode::BAD_GATEWAY);
    assert_eq!(res.error_code(), "upstream");
    assert!(res.json()["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .contains("429"));
}

#[actix_web::test]
async fn a_failed_listing_is_not_cached() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    Mock::given(method("GET"))
        .and(request_path(children_path("/")))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .mount(&f.server)
        .await;

    assert_eq!(
        f.get("/api/list?path=/").await.status,
        StatusCode::BAD_GATEWAY
    );
    assert_eq!(
        f.get("/api/list?path=/").await.status,
        StatusCode::BAD_GATEWAY
    );
    assert!(f.state.caches.lists.get("/").await.is_none());
}

#[actix_web::test]
async fn a_failed_lock_probe_never_serves_the_listing() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_probe("/", ResponseTemplate::new(503).set_body_string("boom"))
        .await;
    f.forbid_children("/").await;

    let res = f.get("/api/list?path=/").await;
    assert_eq!(res.status, StatusCode::BAD_GATEWAY);
    assert_eq!(res.error_code(), "upstream");
}

#[actix_web::test]
async fn the_virtual_root_lists_the_configured_folder() {
    let f = Fixture::new().await;
    f.authorized_rooted("/media").await;
    f.mount_children(
        "/media",
        json!({"value": [folder("1", "sub"), file("2", "a.txt")]}),
        1,
    )
    .await;
    let res = f.get("/api/list").await; // 前端根目录的发法：不带 path
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["path"], "/");
    assert_eq!(res.names(), ["sub".to_string(), "a.txt".to_string()]);

    f.mount_children("/media/sub", json!({"value": [file("3", "b.txt")]}), 1)
        .await;
    let res = f.get("/api/list?path=/sub").await;
    assert_eq!(res.json()["path"], "/sub");
    assert_eq!(res.names(), ["b.txt".to_string()]);
}

#[actix_web::test]
async fn a_virtual_path_cannot_name_a_sibling_of_the_root() {
    let f = Fixture::new().await;
    f.authorized_rooted("/media").await;
    // 虚拟 "/media" 被拼到根之下，成为 /media/media；兄弟目录 /media-other 不可达
    f.mount_children("/media/media", json!({"value": [file("1", "x.txt")]}), 1)
        .await;
    f.forbid_children("/media-other").await;
    let res = f.get("/api/list?path=/media").await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["path"], "/media");
    assert_eq!(res.names(), ["x.txt".to_string()]);
}

#[actix_web::test]
async fn listing_after_root_change_is_not_served_from_the_old_root_cache() {
    let f = Fixture::new().await;
    f.authorized_rooted("/a").await;
    f.mount_children("/a", json!({"value": [file("1", "old.txt")]}), 1)
        .await;
    assert_eq!(f.get("/api/list").await.names(), ["old.txt".to_string()]);
    // 管理员在 /admin 改根（内存发布即 put_settings 发布的那一步；落盘已在 Task 4 测）
    f.state.settings.write().await.root_path = "/b".to_string();
    f.mount_children("/b", json!({"value": [file("2", "new.txt")]}), 1)
        .await;
    let res = f.get("/api/list").await;
    assert_eq!(res.names(), ["new.txt".to_string()]);
}
