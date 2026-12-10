use actix_web::cookie::Cookie;
use actix_web::http::{StatusCode, header};
use actix_web::web::Data;
use actix_web::{App, test};
use nubeshelf::graph::OAuthEndpoints;
use nubeshelf::store::{Settings, hash_folder_password};
use nubeshelf::util::graph_escape;
use nubeshelf::{AppState, build_app_state_with};
use serde_json::{Value, json};
use wiremock::matchers::{method, path as request_path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TENANT: &str = "contoso-tenant";
const TOKEN_PATH: &str = "/contoso-tenant/oauth2/v2.0/token";
const LIST_SELECT: &str = "id,name,size,folder,file,image,video,audio,lastModifiedDateTime";
/// The folder-password version every `protect` fixture seeds, so cookie payloads are predictable.
const SEEDED_VERSION: u64 = 1;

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
            OAuthEndpoints { base: server.uri() },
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

    /// Seeds folder protection directly in the in-memory settings: the given (already
    /// normalized) virtual folders guarded by `password`, at `SEEDED_VERSION`. This mirrors the
    /// state `PUT /api/settings` publishes; the PUT path itself has its own test below.
    async fn protect(&self, folders: &[&str], password: &str) {
        let mut settings = self.state.settings.read().await.clone();
        settings.protected_folders = folders.iter().map(|folder| folder.to_string()).collect();
        settings.folder_password_hash = hash_folder_password(password);
        settings.folder_password_version = SEEDED_VERSION;
        *self.state.settings.write().await = settings.clone();
        self.state.tokens.update_settings(&settings);
    }

    /// Seeds a protected list with *no* password set: protection must stay inactive.
    async fn protect_list_only(&self, folders: &[&str]) {
        let mut settings = self.state.settings.read().await.clone();
        settings.protected_folders = folders.iter().map(|folder| folder.to_string()).collect();
        settings.folder_password_hash = String::new();
        settings.folder_password_version = 0;
        *self.state.settings.write().await = settings.clone();
        self.state.tokens.update_settings(&settings);
    }

    /// Mints an admin session cookie directly, the way `tests/api_auth.rs` does.
    fn session(&self) -> String {
        let ver = self.state.store.session_version().expect("session version");
        nubeshelf::web::cookies::sign_session(
            &self.state.secret,
            nubeshelf::web::api::unix_now() + 60,
            ver,
        )
    }

    async fn put_settings(&self, body: Value) -> Res {
        send(
            &self.state,
            test::TestRequest::put()
                .uri("/api/settings")
                .cookie(Cookie::new("session", self.session()))
                .set_json(body),
        )
        .await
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

    async fn list(&self, path: &str) -> Res {
        send(
            &self.state,
            test::TestRequest::get().uri(&format!("/api/list?path={path}")),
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

    /// The payload of a response's unlock cookie, verified the way the server verifies it.
    fn unlock_payload(&self, res: &Res) -> nubeshelf::web::cookies::UnlockPayload {
        nubeshelf::web::cookies::verify_unlock(
            &self.state.secret,
            &res.unlock_token(),
            nubeshelf::web::api::unix_now(),
        )
        .expect("valid unlock cookie")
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
    f.protect(&["/a"], "pw").await;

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
    f.protect(&["/a"], "pw").await;
    f.mount_children("/a", json!({"value": [file("1", "a.txt")]}), 1)
        .await;

    // Before unlocking, the listing is the locked envelope and Graph is never asked.
    let locked = f.list("/a").await;
    assert_eq!(locked.json()["locked"], true);
    assert_eq!(locked.json()["lockedAt"], "/a");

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
    let payload = f.unlock_payload(&unlocked);
    assert_eq!(payload.ver, SEEDED_VERSION);
    assert!(payload.exp > nubeshelf::web::api::unix_now() + 6 * 24 * 3600);

    let listed = f.list_with_cookie("/a", &unlocked.unlock_token()).await;
    assert_eq!(listed.status, StatusCode::OK);
    assert_eq!(listed.json()["locked"], false);
    assert!(listed.json()["lockedAt"].is_null());
    assert_eq!(listed.names(), ["a.txt".to_string()]);
}

/// The unlock is global: one correct password opens every protected folder, not just the one
/// named in the unlock request.
#[actix_web::test]
async fn one_unlock_opens_every_protected_folder() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.protect(&["/a", "/b"], "pw").await;
    f.mount_children("/b", json!({"value": [file("1", "b.txt")]}), 1)
        .await;

    let unlocked = f.unlock("/a", "pw").await;
    assert_eq!(unlocked.status, StatusCode::OK);

    let listed = f.list_with_cookie("/b", &unlocked.unlock_token()).await;
    assert_eq!(listed.status, StatusCode::OK);
    assert_eq!(listed.json()["locked"], false);
    assert_eq!(listed.names(), ["b.txt".to_string()]);
}

#[actix_web::test]
async fn a_deep_path_unlocks_its_nearest_protected_ancestor() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.protect(&["/a"], "pw").await;

    let res = f.unlock("/a/b/c", "pw").await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json(), json!({"path": "/a"}));
}

#[actix_web::test]
async fn unlocking_a_path_without_protection_is_404() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.protect(&["/a"], "pw").await;

    let res = f.unlock("/z", "pw").await;

    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(res.error_code(), "not_found");
    assert_eq!(res.json()["error"]["message"], "该目录没有设置密码");
    assert!(res.unlock_cookie().is_none());
}

/// A list with no password set locks nothing: there is no credential anyone could unlock with.
#[actix_web::test]
async fn a_protected_list_without_a_password_is_inactive() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.protect_list_only(&["/a"]).await;
    f.mount_children("/a", json!({"value": [file("1", "a.txt")]}), 1)
        .await;

    let res = f.unlock("/a", "pw").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert!(res.unlock_cookie().is_none());

    let listed = f.list("/a").await;
    assert_eq!(listed.json()["locked"], false);
    assert_eq!(listed.names(), ["a.txt".to_string()]);
}

#[actix_web::test]
async fn trailing_spaces_in_the_password_are_significant() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.protect(&["/a"], "pw ").await;

    let trimmed = f.unlock("/a", "pw").await;
    assert_eq!(trimmed.status, StatusCode::FORBIDDEN);
    assert!(trimmed.unlock_cookie().is_none());

    let exact = f.unlock("/a", "pw ").await;
    assert_eq!(exact.status, StatusCode::OK);
    assert_eq!(exact.json(), json!({"path": "/a"}));
}

/// Five wrong passwords exhaust the per-peer budget: the sixth attempt is 429 even with the
/// correct password, because the credential is not checked at all once the budget is spent.
#[actix_web::test]
async fn five_wrong_passwords_rate_limit_the_sixth_attempt() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.protect(&["/a"], "pw").await;

    for attempt in 1..=5 {
        let res = f.unlock("/a", "wrong").await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "attempt {attempt}");
        assert!(res.unlock_cookie().is_none());
    }

    let sixth = f.unlock("/a", "pw").await;
    assert_eq!(sixth.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(sixth.error_code(), "rate_limited");
    assert!(sixth.unlock_cookie().is_none());
}

/// Unlocking is a *read* (`require_read`): reachable to whoever may read, refused to whoever may
/// not. Public access never bypasses a lock — it only decides who is allowed to answer one.
#[actix_web::test]
async fn unlocking_follows_the_public_access_switch() {
    let f = Fixture::new().await;
    f.authorized(false).await;
    f.protect(&["/a"], "pw").await;

    let res = f.unlock("/a", "pw").await;

    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert_eq!(res.error_code(), "unauthorized");
    assert!(res.unlock_cookie().is_none());

    // Opened, the same anonymous call succeeds and mints the cookie.
    f.state.settings.write().await.public_access = true;
    let res = f.unlock("/a", "pw").await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json());
    assert_eq!(f.unlock_payload(&res).ver, SEEDED_VERSION);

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

/// A pre-upgrade `{exp, paths}` cookie (signed the old way) and a cookie minted for a different
/// password version both fail closed: the directory stays locked.
#[actix_web::test]
async fn stale_unlock_cookies_do_not_open_protected_folders() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.protect(&["/a"], "pw").await;
    f.forbid_children("/a").await;

    let legacy = nubeshelf::web::cookies::sign(
        &f.state.secret,
        &format!(
            "{{\"exp\":{},\"paths\":[\"/a\"]}}",
            nubeshelf::web::api::unix_now() + 3600
        ),
    );
    let listed = f.list_with_cookie("/a", &legacy).await;
    assert_eq!(listed.json()["locked"], true);
    assert_eq!(listed.json()["lockedAt"], "/a");

    let wrong_version = nubeshelf::web::cookies::sign_unlock(
        &f.state.secret,
        nubeshelf::web::api::unix_now() + 3600,
        SEEDED_VERSION + 99,
    );
    let listed = f.list_with_cookie("/a", &wrong_version).await;
    assert_eq!(listed.json()["locked"], true);
    assert_eq!(listed.json()["lockedAt"], "/a");
}

/// A garbage cookie presented alongside an unlock is irrelevant: the unlock mints a fresh one.
#[actix_web::test]
async fn unlocking_with_a_corrupt_existing_cookie_still_succeeds() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.protect(&["/a"], "pw").await;

    let res = f.unlock_with_cookie("/a", "pw", "garbage").await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(f.unlock_payload(&res).ver, SEEDED_VERSION);
}

/// Protecting `/` locks the whole virtual drive behind the one password.
#[actix_web::test]
async fn protecting_the_root_unlocks_the_root() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.protect(&["/"], "pw").await;
    f.mount_children("/", json!({"value": [file("1", "a.txt")]}), 1)
        .await;

    let res = f.unlock("/", "pw").await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json(), json!({"path": "/"}));
    assert_eq!(f.unlock_payload(&res).ver, SEEDED_VERSION);

    let listed = f.list_with_cookie("/", &res.unlock_token()).await;
    assert_eq!(listed.json()["locked"], false);
    assert_eq!(listed.names(), ["a.txt".to_string()]);
}

/// The list is in the virtual (browser) view: under a configured root of `/media`, protecting
/// `/sub` locks the real `/media/sub`, and responses keep speaking virtual paths.
#[actix_web::test]
async fn protection_is_in_the_virtual_view_under_a_root() {
    let f = Fixture::new().await;
    f.authorized_rooted("/media").await;
    f.protect(&["/sub"], "pw").await;
    f.mount_children("/media/sub", json!({"value": [file("1", "a.txt")]}), 1)
        .await;

    let unlocked = f.unlock("/sub/x.mp4", "pw").await;
    assert_eq!(unlocked.status, StatusCode::OK);
    assert_eq!(unlocked.json(), json!({"path": "/sub"}));

    let listed = f.list_with_cookie("/sub", &unlocked.unlock_token()).await;
    assert_eq!(listed.json()["locked"], false);
    assert_eq!(listed.names(), ["a.txt".to_string()]);
}

/// The global cookie proves knowledge of the password, not of any path: it survives a root
/// change (which does not bump the password version) and opens the new root's protected folders.
#[actix_web::test]
async fn an_unlock_survives_a_root_change() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.protect(&["/sub"], "pw").await;

    let unlocked = f.unlock("/sub", "pw").await;
    assert_eq!(unlocked.status, StatusCode::OK);

    // The admin moves the root: the same cookie, the same password version.
    f.state.settings.write().await.root_path = "/media".to_string();
    f.mount_children("/media/sub", json!({"value": [file("1", "a.txt")]}), 1)
        .await;

    let listed = f.list_with_cookie("/sub", &unlocked.unlock_token()).await;
    assert_eq!(listed.json()["locked"], false);
    assert_eq!(listed.names(), ["a.txt".to_string()]);
}

/// The real settings path: `PUT /api/settings` validates and normalizes the list, hashes the
/// password, and only then does unlocking work — with the version the PUT bumped to.
#[actix_web::test]
async fn put_settings_configures_protection_that_then_unlocks() {
    let f = Fixture::new().await;
    f.authorized(true).await;

    // One invalid entry rejects the whole body and writes nothing.
    let bad = f
        .put_settings(json!({
            "protectedFolders": ["/ok", "/a/../b"],
            "folderPassword": "pw",
        }))
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad.error_code(), "bad_request");
    assert!(
        bad.json()["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("/a/../b"),
        "the bad entry is named: {}",
        bad.json()
    );
    let res = f.unlock("/ok", "pw").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND, "nothing was configured");

    let saved = f
        .put_settings(json!({
            "protectedFolders": ["/Photos/", "/a", "/A"],
            "folderPassword": "pw",
        }))
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.json());
    // Normalized, deduped and sorted on the way in; the hash itself is never on the wire.
    assert_eq!(saved.json()["protectedFolders"], json!(["/a", "/photos"]));
    assert_eq!(saved.json()["hasFolderPassword"], true);
    assert_eq!(f.state.settings.read().await.folder_password_version, 1);

    let unlocked = f.unlock("/photos/holiday", "pw").await;
    assert_eq!(unlocked.status, StatusCode::OK);
    assert_eq!(unlocked.json(), json!({"path": "/photos"}));
    assert_eq!(f.unlock_payload(&unlocked).ver, 1);
}

/// The folder password has a length cap at both doors: setting an over-long one is a 400 (so a
/// password that could be set can always be unlocked), a blank protected-folder entry is a 400
/// naming it (it would otherwise normalize to `/` and lock the whole drive), and unlocking with
/// an over-long guess is simply a wrong password.
#[actix_web::test]
async fn put_settings_rejects_oversized_password_and_blank_folder_entries() {
    let f = Fixture::new().await;
    f.authorized(true).await;

    let oversized = f
        .put_settings(json!({"folderPassword": "a".repeat(1025)}))
        .await;
    assert_eq!(oversized.status, StatusCode::BAD_REQUEST);
    assert_eq!(oversized.error_code(), "bad_request");

    let blank = f
        .put_settings(json!({"protectedFolders": ["/ok", ""]}))
        .await;
    assert_eq!(blank.status, StatusCode::BAD_REQUEST);
    assert_eq!(blank.error_code(), "bad_request");

    // Neither attempt configured anything.
    let res = f.unlock("/ok", "pw").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);

    f.protect(&["/a"], "pw").await;
    let res = f.unlock("/a", &"a".repeat(5000)).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(res.error_code(), "unauthorized");
    assert!(res.unlock_cookie().is_none());
}

/// Changing the password bumps the version: cookies minted under the old password stop working
/// at once, the old password is refused, and the new one unlocks.
#[actix_web::test]
async fn changing_the_password_revokes_outstanding_unlocks() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.protect(&["/a"], "pw").await;
    f.mount_children("/a", json!({"value": [file("1", "a.txt")]}), 1)
        .await;

    let first = f.unlock("/a", "pw").await;
    assert_eq!(first.status, StatusCode::OK);
    let old_token = first.unlock_token();

    let saved = f.put_settings(json!({"folderPassword": "new-pw"})).await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.json());
    assert_eq!(f.state.settings.read().await.folder_password_version, 2);

    // The old cookie is dead and the old password no longer verifies.
    let listed = f.list_with_cookie("/a", &old_token).await;
    assert_eq!(listed.json()["locked"], true);
    let stale = f.unlock("/a", "pw").await;
    assert_eq!(stale.status, StatusCode::FORBIDDEN);

    let second = f.unlock("/a", "new-pw").await;
    assert_eq!(second.status, StatusCode::OK);
    assert_eq!(f.unlock_payload(&second).ver, 2);

    let listed = f.list_with_cookie("/a", &second.unlock_token()).await;
    assert_eq!(listed.json()["locked"], false);
    assert_eq!(listed.names(), ["a.txt".to_string()]);
}
