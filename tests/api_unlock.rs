use actix_web::cookie::Cookie;
use actix_web::http::{header, StatusCode};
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

    async fn mount_locked(&self, dir: &str, password: &str) {
        self.mount_probe(
            dir,
            ResponseTemplate::new(200).set_body_json(json!({"id": "pwd"})),
        )
        .await;
        self.mount_content(dir, ResponseTemplate::new(200).set_body_string(password))
            .await;
    }

    /// The `.password` download alone, so a test can answer it differently from the probe.
    async fn mount_content(&self, dir: &str, template: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(request_path(content_path(dir)))
            .respond_with(template)
            .mount(&self.server)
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

    async fn mount_unlocked_probe(&self, dir: &str) {
        self.mount_probe(
            dir,
            ResponseTemplate::new(404).set_body_json(json!({"error": {"code": "itemNotFound"}})),
        )
        .await;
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

    async fn unlock(&self, path: &str, password: &str) -> Res {
        send(
            &self.state,
            test::TestRequest::post()
                .uri("/api/unlock")
                .set_json(json!({"path": path, "password": password})),
        )
        .await
    }

    async fn unlock_with_cookie(&self, path: &str, password: &str, cookie: &str) -> Res {
        send(
            &self.state,
            test::TestRequest::post()
                .uri("/api/unlock")
                .cookie(Cookie::new("unlocked", cookie.to_string()))
                .set_json(json!({"path": path, "password": password})),
        )
        .await
    }

    async fn list_with_cookie(&self, path: &str, cookie: &str) -> Res {
        send(
            &self.state,
            test::TestRequest::get()
                .uri(&format!("/api/list?path={path}"))
                .cookie(Cookie::new("unlocked", cookie.to_string())),
        )
        .await
    }
}

struct Res {
    status: StatusCode,
    body: Vec<u8>,
    cookies: Vec<Cookie<'static>>,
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

    fn names(&self) -> Vec<String> {
        self.json()["items"]
            .as_array()
            .expect("items array")
            .iter()
            .map(|item| item["name"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    fn unlock_cookie(&self) -> Option<&Cookie<'static>> {
        self.cookies
            .iter()
            .find(|cookie| cookie.name() == nubeshelf::web::cookies::UNLOCK_COOKIE)
    }

    fn unlock_token(&self) -> String {
        self.unlock_cookie()
            .filter(|cookie| !cookie.value().is_empty())
            .expect("unlocked cookie must be set and non-empty")
            .value()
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
    let cookies = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .map(|value| {
            Cookie::parse(value.to_str().expect("set-cookie header").to_string())
                .expect("parsable cookie")
                .into_owned()
        })
        .collect();
    let body = test::read_body(resp).await.to_vec();
    Res {
        status,
        body,
        cookies,
    }
}

fn probe_path(dir: &str) -> String {
    if dir == "/" {
        "/v1.0/me/drive/root:/.password".to_string()
    } else {
        format!("/v1.0/me/drive/root:{}/.password", graph_escape(dir))
    }
}

/// `fetch_content` addresses the whole file path at once, so the colons wrap `{dir}/.password`.
fn content_path(dir: &str) -> String {
    let file = if dir == "/" {
        "/.password".to_string()
    } else {
        format!("{dir}/.password")
    };
    format!("/v1.0/me/drive/root:{}:/content", graph_escape(&file))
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

#[actix_web::test]
async fn a_wrong_password_is_403_and_sets_no_unlock_cookie() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_locked("/a", "pw").await;

    let res = f.unlock("/a", "wrong").await;

    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(res.error_code(), "unauthorized");
    assert!(res.unlock_cookie().is_none(), "no unlock cookie on failure");
    assert_eq!(res.json()["error"]["message"], "密码错误");
}

#[actix_web::test]
async fn a_correct_password_unlocks_the_directory_for_the_next_listing() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_locked("/a", "pw").await;
    f.mount_children("/a", json!({"value": [file("1", "a.txt")]}), 1)
        .await;

    let unlocked = f.unlock("/a", "pw").await;

    assert_eq!(unlocked.status, StatusCode::OK);
    assert_eq!(unlocked.json(), json!({"path": "/a"}));
    let cookie = unlocked.unlock_cookie().expect("unlocked cookie");
    assert_eq!(cookie.path(), Some("/"));
    assert_eq!(cookie.http_only(), Some(true));
    assert_eq!(cookie.same_site(), Some(actix_web::cookie::SameSite::Lax));
    assert_eq!(
        cookie.max_age(),
        Some(actix_web::cookie::time::Duration::seconds(
            nubeshelf::web::cookies::COOKIE_TTL_SECS
        ))
    );

    let listed = f.list_with_cookie("/a", &unlocked.unlock_token()).await;
    assert_eq!(listed.status, StatusCode::OK);
    assert_eq!(listed.json()["locked"], false);
    assert!(listed.json()["lockedAt"].is_null());
    assert_eq!(listed.names(), ["a.txt".to_string()]);
}

#[actix_web::test]
async fn unlocking_a_child_does_not_unlock_its_parent() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_locked("/a/b", "pw").await;
    // `/a` is locked by its own `.password`, which the `/a/b` unlock says nothing about.
    f.mount_probe(
        "/a",
        ResponseTemplate::new(200).set_body_json(json!({"id": "parent-pwd"})),
    )
    .await;
    f.forbid_children("/a").await;

    let unlocked = f.unlock("/a/b", "pw").await;
    assert_eq!(unlocked.status, StatusCode::OK);
    assert_eq!(unlocked.json(), json!({"path": "/a/b"}));

    let listed = f.list_with_cookie("/a", &unlocked.unlock_token()).await;
    assert_eq!(listed.status, StatusCode::OK);
    assert_eq!(listed.json()["locked"], true);
    assert_eq!(listed.json()["lockedAt"], "/a");
}

#[actix_web::test]
async fn a_password_file_with_trailing_line_endings_still_matches() {
    for content in ["pw\n", "pw\r\n"] {
        let f = Fixture::new().await;
        f.authorized(true).await;
        f.mount_locked("/a", content).await;

        let res = f.unlock("/a", "pw").await;

        assert_eq!(res.status, StatusCode::OK, "content: {content:?}");
        assert_eq!(res.json(), json!({"path": "/a"}));
    }
}

#[actix_web::test]
async fn a_non_utf8_password_file_is_an_upstream_error() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_probe(
        "/a",
        ResponseTemplate::new(200).set_body_json(json!({"id": "pwd"})),
    )
    .await;
    f.mount_content(
        "/a",
        ResponseTemplate::new(200).set_body_bytes(vec![0xff, 0xfe, b'\n']),
    )
    .await;

    let res = f.unlock("/a", "pw").await;

    // A corrupt file is a data fault, not a wrong password: 502, never 403.
    assert_eq!(res.status, StatusCode::BAD_GATEWAY);
    assert_eq!(res.error_code(), "upstream");
    assert_eq!(res.json()["error"]["message"], "口令文件编码无效");
    assert!(res.unlock_cookie().is_none());

    // U+FFFD is what a lossy decode would have produced; that must never be accepted either.
    let lossy = f.unlock("/a", "\u{fffd}").await;
    assert_eq!(lossy.status, StatusCode::BAD_GATEWAY);
    assert!(lossy.unlock_cookie().is_none());
}

#[actix_web::test]
async fn an_empty_password_file_is_never_satisfiable() {
    for content in [Vec::new(), b"\n\n".to_vec(), b"\r\n".to_vec()] {
        let f = Fixture::new().await;
        f.authorized(true).await;
        f.mount_content(
            "/a",
            ResponseTemplate::new(200).set_body_bytes(content.clone()),
        )
        .await;
        f.mount_probe(
            "/a",
            ResponseTemplate::new(200).set_body_json(json!({"id": "pwd"})),
        )
        .await;
        f.forbid_children("/a").await;

        // The default `password` is `""`, so an empty lock file would otherwise be a fail-open.
        let res = f.unlock("/a", "").await;

        assert_eq!(res.status, StatusCode::BAD_GATEWAY, "content: {content:?}");
        assert_eq!(res.error_code(), "upstream");
        assert_eq!(res.json()["error"]["message"], "口令文件为空");
        assert!(res.unlock_cookie().is_none(), "content: {content:?}");
    }
}

#[actix_web::test]
async fn an_oversized_password_file_says_so_in_chinese() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_probe(
        "/a",
        ResponseTemplate::new(200).set_body_json(json!({"id": "pwd"})),
    )
    .await;
    // One byte past the 4096 limit, so `fetch_content` refuses with its internal `too_large` marker.
    f.mount_content(
        "/a",
        ResponseTemplate::new(200).set_body_bytes(vec![b'p'; 4097]),
    )
    .await;

    let res = f.unlock("/a", "pw").await;

    assert_eq!(res.status, StatusCode::BAD_GATEWAY);
    assert_eq!(res.error_code(), "upstream");
    // The internal sentinel must never reach the user: it is the one place a marker string used to leak
    // into Chinese copy as `上游请求失败：too_large`.
    let body = res.json();
    let message = body["error"]["message"].as_str().unwrap_or_default();
    assert!(
        !message.contains("too_large"),
        "the internal sentinel leaked into the message: {message}"
    );
    assert_eq!(message, "口令文件过大，无法读取");
    assert!(res.unlock_cookie().is_none());
}

#[actix_web::test]
async fn a_missing_password_file_after_a_locked_probe_is_404() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    // The probe says the directory is locked, but the file is gone by the time it is fetched.
    f.mount_content(
        "/a",
        ResponseTemplate::new(404).set_body_json(json!({"error": {"code": "itemNotFound"}})),
    )
    .await;
    f.mount_probe(
        "/a",
        ResponseTemplate::new(200).set_body_json(json!({"id": "pwd"})),
    )
    .await;

    let res = f.unlock("/a", "pw").await;

    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(res.error_code(), "not_found");
    assert_eq!(res.json()["error"]["message"], "该目录没有设置密码");
    assert!(res.unlock_cookie().is_none());
}

#[actix_web::test]
async fn trailing_spaces_in_the_password_file_are_significant() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_locked("/a", "pw ").await;

    let trimmed = f.unlock("/a", "pw").await;
    assert_eq!(trimmed.status, StatusCode::FORBIDDEN);
    assert!(trimmed.unlock_cookie().is_none());

    let exact = f.unlock("/a", "pw ").await;
    assert_eq!(exact.status, StatusCode::OK);
    assert_eq!(exact.json(), json!({"path": "/a"}));
}

#[actix_web::test]
async fn a_deep_path_unlocks_its_nearest_locked_ancestor() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_locked("/a", "pw").await;
    f.mount_probe(
        "/a/b",
        ResponseTemplate::new(404).set_body_json(json!({"error": {"code": "itemNotFound"}})),
    )
    .await;
    f.mount_probe(
        "/a/b/c",
        ResponseTemplate::new(404).set_body_json(json!({"error": {"code": "itemNotFound"}})),
    )
    .await;

    let res = f.unlock("/a/b/c", "pw").await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json(), json!({"path": "/a"}));
    let payload = nubeshelf::web::cookies::verify_unlock(
        &f.state.secret,
        &res.unlock_token(),
        nubeshelf::web::api::unix_now(),
    )
    .expect("valid unlock cookie");
    assert_eq!(payload.paths, vec!["/a".to_string()]);
}

#[actix_web::test]
async fn unlocking_a_path_without_a_lock_is_404() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_unlocked_probe("/").await;
    f.mount_unlocked_probe("/a").await;
    f.mount_unlocked_probe("/a/b").await;

    let res = f.unlock("/a/b", "pw").await;

    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(res.error_code(), "not_found");
    assert_eq!(res.json()["error"]["message"], "该目录没有设置密码");
    assert!(res.unlock_cookie().is_none());
}

#[actix_web::test]
async fn sequential_unlocks_keep_every_directory_in_the_cookie() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_locked("/a", "pw-a").await;
    f.mount_locked("/b", "pw-b").await;

    let first = f.unlock("/a", "pw-a").await;
    assert_eq!(first.status, StatusCode::OK);
    let second = f
        .unlock_with_cookie("/b", "pw-b", &first.unlock_token())
        .await;
    assert_eq!(second.status, StatusCode::OK);

    let payload = nubeshelf::web::cookies::verify_unlock(
        &f.state.secret,
        &second.unlock_token(),
        nubeshelf::web::api::unix_now(),
    )
    .expect("valid unlock cookie");
    assert_eq!(payload.paths, vec!["/a".to_string(), "/b".to_string()]);

    let again = f
        .unlock_with_cookie("/a", "pw-a", &second.unlock_token())
        .await;
    assert_eq!(again.status, StatusCode::OK);
    let payload = nubeshelf::web::cookies::verify_unlock(
        &f.state.secret,
        &again.unlock_token(),
        nubeshelf::web::api::unix_now(),
    )
    .expect("valid unlock cookie");
    // Both directories stay listed, and the one just unlocked moves to the end of the list — the
    // order is recency, which is what `merged_unlocks` evicts from when the list hits its cap.
    assert_eq!(payload.paths, vec!["/b".to_string(), "/a".to_string()]);
    assert!(payload.exp > nubeshelf::web::api::unix_now() + 6 * 24 * 3600);
}

#[actix_web::test]
async fn an_unlock_beyond_the_cap_drops_the_oldest_entries() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_locked("/new", "pw").await;

    // A cookie already at the cap: the newest unlock must not push it past the limit, and the entry
    // that goes is the one unlocked longest ago.
    let existing: Vec<String> = (1..=nubeshelf::web::api::UNLOCK_LIST_LIMIT)
        .map(|index| format!("/d{index:02}"))
        .collect();
    let token = nubeshelf::web::cookies::sign_unlock(
        &f.state.secret,
        nubeshelf::web::api::unix_now() + 60,
        &existing,
    );

    let res = f.unlock_with_cookie("/new", "pw", &token).await;

    assert_eq!(res.status, StatusCode::OK);
    let payload = nubeshelf::web::cookies::verify_unlock(
        &f.state.secret,
        &res.unlock_token(),
        nubeshelf::web::api::unix_now(),
    )
    .expect("valid unlock cookie");
    assert_eq!(
        payload.paths.len(),
        nubeshelf::web::api::UNLOCK_LIST_LIMIT,
        "the list stays bounded, so the cookie cannot grow past the browser's ~4 KB ceiling"
    );
    assert!(
        payload.paths.contains(&"/new".to_string()),
        "the directory just unlocked is always kept: {:?}",
        payload.paths
    );
    assert!(
        payload.paths.contains(&"/d64".to_string()),
        "the newest of the previous entries is kept"
    );
    assert!(
        !payload.paths.contains(&"/d01".to_string()),
        "the oldest entry is evicted, not the newest: {:?}",
        payload.paths
    );
}

#[actix_web::test]
async fn unlocking_a_corrupt_cookie_path_list_still_succeeds() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_locked("/a", "pw").await;

    let res = f.unlock_with_cookie("/a", "pw", "garbage").await;

    assert_eq!(res.status, StatusCode::OK);
    let payload = nubeshelf::web::cookies::verify_unlock(
        &f.state.secret,
        &res.unlock_token(),
        nubeshelf::web::api::unix_now(),
    )
    .expect("valid unlock cookie");
    assert_eq!(payload.paths, vec!["/a".to_string()]);
}

/// Unlocking is a *read* (`require_read`): the lock probe and the `.password` compare must be
/// reachable to whoever may read, and refused to whoever may not. Public access never bypasses a
/// lock — it only decides who is allowed to answer one.
#[actix_web::test]
async fn unlocking_follows_the_public_access_switch() {
    let f = Fixture::new().await;
    f.authorized(false).await;
    f.mount_locked("/a", "pw").await;

    let res = f.unlock("/a", "pw").await;

    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert_eq!(res.error_code(), "unauthorized");
    assert!(res.unlock_cookie().is_none());

    // Opened, the same anonymous call succeeds and mints the cookie.
    f.state.settings.write().await.public_access = true;
    let res = f.unlock("/a", "pw").await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json());
    let payload = nubeshelf::web::cookies::verify_unlock(
        &f.state.secret,
        &res.unlock_token(),
        nubeshelf::web::api::unix_now(),
    )
    .expect("valid unlock cookie");
    assert_eq!(payload.paths, vec!["/a".to_string()]);

    // A wrong password is still a wrong password: opening reads does not disable the lock.
    let wrong = f.unlock("/a", "nope").await;
    assert_eq!(wrong.status, StatusCode::FORBIDDEN);
    assert_eq!(wrong.error_code(), "unauthorized");
    assert!(wrong.unlock_cookie().is_none());
}

#[actix_web::test]
async fn an_invalid_path_is_400() {
    let f = Fixture::new().await;
    f.authorized(true).await;

    let res = f.unlock("/a/../b", "pw").await;

    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.error_code(), "bad_request");
    assert!(res.unlock_cookie().is_none());
}

#[actix_web::test]
async fn the_root_password_file_unlocks_the_root() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_locked("/", "pw").await;
    f.mount_children("/", json!({"value": [file("1", "a.txt")]}), 1)
        .await;

    let res = f.unlock("/", "pw").await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json(), json!({"path": "/"}));
    let payload = nubeshelf::web::cookies::verify_unlock(
        &f.state.secret,
        &res.unlock_token(),
        nubeshelf::web::api::unix_now(),
    )
    .expect("valid unlock cookie");
    assert_eq!(payload.paths, vec!["/".to_string()]);

    let listed = f.list_with_cookie("/", &res.unlock_token()).await;
    assert_eq!(listed.json()["locked"], false);
    assert_eq!(listed.names(), ["a.txt".to_string()]);
}

#[actix_web::test]
async fn unlocking_under_a_root_stores_the_real_locked_dir_in_the_cookie() {
    let f = Fixture::new().await;
    f.authorized_rooted("/media").await;
    f.mount_locked("/media/sub", "pw").await;
    f.mount_children("/media/sub", json!({"value": [file("1", "a.txt")]}), 1)
        .await;

    let unlocked = f.unlock("/sub/x.mp4", "pw").await;
    assert_eq!(unlocked.status, StatusCode::OK);
    // 响应给前端的仍是虚拟目录
    assert_eq!(unlocked.json(), json!({"path": "/sub"}));
    // Cookie 载荷是真实路径
    let payload = nubeshelf::web::cookies::verify_unlock(
        &f.state.secret,
        &unlocked.unlock_token(),
        nubeshelf::web::api::unix_now(),
    )
    .expect("unlock cookie verifies");
    assert_eq!(payload.paths, ["/media/sub".to_string()]);

    let listed = f.list_with_cookie("/sub", &unlocked.unlock_token()).await;
    assert_eq!(listed.json()["locked"], false);
    assert_eq!(listed.names(), ["a.txt".to_string()]);
}

#[actix_web::test]
async fn old_unlock_cookie_does_not_open_the_new_root_lock() {
    let f = Fixture::new().await;
    f.authorized_rooted("/media").await;
    f.mount_locked("/media", "pw").await;
    f.forbid_children("/media").await;
    // 换根前（根为 "/" 时代）签发的 Cookie：条目是旧虚拟路径 "/"。按真实路径解释时
    // 它命中的是盘根 "/"，绝不能放行新根 "/media" 自身的锁（Review Focus #1）。
    let legacy = nubeshelf::web::cookies::sign_unlock(
        &f.state.secret,
        nubeshelf::web::api::unix_now() + 3600,
        &["/".to_string()],
    );
    let res = f.list_with_cookie("/", &legacy).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["locked"], true);
    assert_eq!(res.json()["lockedAt"], "/");
}
