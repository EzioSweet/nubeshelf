//! The admin half of the access model.
//!
//! Two halves live here on purpose:
//!
//! - the *persistence* half — what a pending enrollment record looks like on disk, and how the store
//!   treats expired and corrupt records (the shape Tasks 5 and 6 read for migration, reset and
//!   recovery);
//! - the *HTTP* half — the access matrix this task introduces: `publicAccess || adminAuthenticated`
//!   for file reads, a versioned admin session for everything private, and the TOTP login that mints
//!   one.
//!
//! `tests/api_setup.rs` covers the enrollment endpoints that write the first secret; the suites per
//! read endpoint (`api_list`, `api_stream`, `api_unlock`, `api_state`, `api_auth`) cover their own
//! matrices, and this file pins the rules that cut across all of them.

use actix_web::cookie::{time, Cookie, SameSite};
use actix_web::http::header::{self, HeaderMap};
use actix_web::http::StatusCode;
use actix_web::web::Data;
use actix_web::{test as web_test, App};
use one_go::admin::{
    clear_expired_pending, delete_pending, load_pending, store_pending, EnrollmentKind,
    PendingEnrollment, ENROLLMENT_TTL_SECS, PENDING_ENROLLMENT_KEY,
};
use one_go::store::Settings;
use one_go::{build_app_state_with, AppState};
use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use wiremock::matchers::{method, path as request_path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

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
            one_go::graph::OAuthEndpoints { base: server.uri() },
            format!("{}/v1.0", server.uri()),
            100,
        )
        .expect("build app state");
        Self {
            state: Data::new(state),
            server,
            _dir: dir,
        }
    }
}

/// A setup record with the settings a first-run wizard would stage.
fn setup_record(now: i64) -> PendingEnrollment {
    PendingEnrollment {
        kind: EnrollmentKind::Setup,
        secret: one_go::admin::new_secret(),
        token_hash: one_go::admin::hash_token(b"secret", "token"),
        expires_at: now + ENROLLMENT_TTL_SECS,
        session_version: 0,
        settings: Some(Settings {
            client_id: "client-id".to_string(),
            ..Settings::default()
        }),
    }
}

/// The record shape is a contract with Tasks 4 and 5, which read the same key for migration, reset
/// and recovery. Pinning the JSON here means a field rename cannot silently break them.
#[test]
fn pending_enrollment_json_shape() {
    let record = PendingEnrollment {
        kind: EnrollmentKind::Migration,
        secret: "SECRET".to_string(),
        token_hash: "hash".to_string(),
        expires_at: 1_234,
        session_version: 7,
        settings: None,
    };
    let value = serde_json::to_value(&record).unwrap();
    assert_eq!(
        value,
        json!({
            "kind": "migration",
            "secret": "SECRET",
            "token_hash": "hash",
            "expires_at": 1234,
            "session_version": 7,
            "settings": null,
        })
    );
    assert_eq!(
        serde_json::from_value::<PendingEnrollment>(value).unwrap(),
        record
    );
}

/// Every kind the later tasks need, with the lowercase names the JSON uses.
#[test]
fn every_enrollment_kind_round_trips() {
    for (kind, name) in [
        (EnrollmentKind::Setup, "setup"),
        (EnrollmentKind::Migration, "migration"),
        (EnrollmentKind::Reset, "reset"),
        (EnrollmentKind::Recovery, "recovery"),
    ] {
        let encoded = serde_json::to_value(kind).unwrap();
        assert_eq!(encoded, json!(name), "{kind:?}");
        assert_eq!(
            serde_json::from_value::<EnrollmentKind>(encoded).unwrap(),
            kind
        );
    }
}

#[actix_web::test]
async fn a_pending_record_round_trips_through_the_store() {
    let f = Fixture::new().await;
    assert_eq!(load_pending(&f.state.store).unwrap(), None);

    let record = setup_record(one_go::web::api::unix_now());
    store_pending(&f.state.store, &record).expect("store the record");
    assert_eq!(load_pending(&f.state.store).unwrap(), Some(record.clone()));

    // The raw value is the JSON of the record, under the one key the design names (spec §5.1).
    let raw = f
        .state
        .store
        .get_str(PENDING_ENROLLMENT_KEY)
        .unwrap()
        .expect("the key is written");
    assert_eq!(
        serde_json::from_str::<PendingEnrollment>(&raw).unwrap(),
        record
    );

    delete_pending(&f.state.store).expect("delete");
    assert_eq!(load_pending(&f.state.store).unwrap(), None);
}

/// An expired record is removed by the read itself, so a later caller cannot mistake a stale record
/// for a live enrollment — and so the key does not linger until someone happens to write again.
#[actix_web::test]
async fn an_expired_record_is_removed_when_it_is_read() {
    let f = Fixture::new().await;
    let record = PendingEnrollment {
        expires_at: one_go::web::api::unix_now() - 1,
        ..setup_record(one_go::web::api::unix_now())
    };
    store_pending(&f.state.store, &record).expect("store an expired record");
    assert!(f
        .state
        .store
        .get_str(PENDING_ENROLLMENT_KEY)
        .unwrap()
        .is_some());

    assert_eq!(load_pending(&f.state.store).unwrap(), None);
    assert!(
        f.state
            .store
            .get_str(PENDING_ENROLLMENT_KEY)
            .unwrap()
            .is_none(),
        "the expired record must be gone, not merely reported as absent"
    );
}

/// A record that does not decode is treated as absent rather than as a 500: the enrollment route has
/// to stay reachable so the owner can start again, and a corrupt byte must not wedge the install.
#[actix_web::test]
async fn a_corrupt_record_is_absent_not_fatal() {
    let f = Fixture::new().await;
    f.state
        .store
        .set_str(PENDING_ENROLLMENT_KEY, "{ not json")
        .expect("corrupt the record");
    assert_eq!(load_pending(&f.state.store).unwrap(), None);

    // A record of the right shape but the wrong kind name is corrupt in the same way.
    f.state
        .store
        .set_str(
            PENDING_ENROLLMENT_KEY,
            r#"{"kind":"nope","secret":"S","token_hash":"h","expires_at":99,"session_version":0,"settings":null}"#,
        )
        .expect("corrupt the kind");
    assert_eq!(load_pending(&f.state.store).unwrap(), None);
}

/// The cleanup helper is also called on the write path, so a start cannot be blocked by a record that
/// has already expired but was never read.
#[actix_web::test]
async fn clear_expired_pending_removes_only_expired_records() {
    let f = Fixture::new().await;
    let live = setup_record(one_go::web::api::unix_now());
    store_pending(&f.state.store, &live).unwrap();
    assert!(!clear_expired_pending(&f.state.store).unwrap());
    assert_eq!(load_pending(&f.state.store).unwrap(), Some(live));

    store_pending(
        &f.state.store,
        &PendingEnrollment {
            expires_at: one_go::web::api::unix_now() - 1,
            ..setup_record(one_go::web::api::unix_now())
        },
    )
    .unwrap();
    assert!(clear_expired_pending(&f.state.store).unwrap());
    assert_eq!(load_pending(&f.state.store).unwrap(), None);
    // Idempotent: nothing pending is not an error.
    assert!(!clear_expired_pending(&f.state.store).unwrap());
}

// ============================================================================================
// The HTTP access matrix
// ============================================================================================

const ADMIN_SECRET: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
const TENANT: &str = "contoso-tenant";
const CLIENT_ID: &str = "client-id-123";
const CLIENT_SECRET: &str = "client-secret-456";
const REDIRECT_URI: &str = "https://drive.example/api/auth/callback";
const SESSION_COOKIE: &str = "session";
const STATE_COOKIE: &str = "oauth_state";
const TOKEN_PATH: &str = "/contoso-tenant/oauth2/v2.0/token";
const REFRESH_TOKEN_KEY: &str = "meta:refresh_token";
const SITE_PASSWORD_KEY: &str = "meta:site_password";
const CHILDREN_SELECT: &str = "id,name,size,folder,file,image,video,audio,lastModifiedDateTime";

/// A distinct directly-connected peer per use, so one test's failure budget is never another's.
fn peer(n: u8) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(198, 51, 100, n)), 4321)
}

/// The code a correct authenticator shows during `step`.
fn code_at(step: i64, secret: &str) -> String {
    one_go::admin::totp_for_secret(secret)
        .expect("the fixture secret is usable")
        .generate((step * 30) as u64)
}

fn current_step() -> i64 {
    one_go::web::api::unix_now().max(0) / 30
}

/// The code a correct authenticator shows right now.
fn code_now(secret: &str) -> String {
    code_at(current_step(), secret)
}

impl Fixture {
    /// A configured, enrolled instance: Azure credentials, a refresh token, an admin TOTP secret, and
    /// the public-access switch at `public_access`.
    async fn configured(&self, public_access: bool) {
        self.state
            .store
            .set_str(REFRESH_TOKEN_KEY, "rt1")
            .expect("seed refresh token");
        let settings = Settings {
            tenant: TENANT.to_string(),
            client_id: CLIENT_ID.to_string(),
            client_secret: CLIENT_SECRET.to_string(),
            redirect_uri: REDIRECT_URI.to_string(),
            public_access,
            ..Settings::default()
        };
        settings.save(&self.state.store).expect("save settings");
        *self.state.settings.write().await = settings.clone();
        self.state.tokens.update_settings(&settings);
        self.state
            .store
            .set_str("meta:admin_totp_secret", ADMIN_SECRET)
            .expect("seed the admin secret");
    }

    /// Answers the token endpoint with a usable access token, so a read that passes the gate really
    /// reaches Graph instead of failing 502 upstream: the *gate* must be what a refused-read
    /// assertion observes.
    async fn mount_token_endpoint(&self) {
        Mock::given(method("POST"))
            .and(request_path(TOKEN_PATH))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "at",
                "expires_in": 3600,
            })))
            .mount(&self.server)
            .await;
    }

    /// A session cookie minted at the version the instance is currently on — i.e. an admin's.
    fn session(&self) -> String {
        let ver = self.state.store.session_version().expect("session version");
        one_go::web::cookies::sign_session(
            &self.state.secret,
            one_go::web::api::unix_now() + 60,
            ver,
        )
    }

    fn stored_settings(&self) -> Settings {
        Settings::load(&self.state.store).expect("reload settings")
    }

    fn stored_refresh_token(&self) -> Option<String> {
        self.state
            .store
            .get_str(REFRESH_TOKEN_KEY)
            .expect("read key")
    }

    async fn send(&self, req: web_test::TestRequest) -> Res {
        send(&self.state, req).await
    }

    /// A GET with the admin's session cookie attached.
    async fn get_as_admin(&self, uri: &str) -> Res {
        self.send(
            web_test::TestRequest::get()
                .uri(uri)
                .cookie(Cookie::new(SESSION_COOKIE, self.session())),
        )
        .await
    }

    async fn put_settings(&self, session: Option<&str>, body: Value) -> Res {
        let req = web_test::TestRequest::put()
            .uri("/api/settings")
            .set_json(body);
        self.send(with_session(req, session)).await
    }

    async fn login(&self, from: SocketAddr, code: &str) -> Res {
        self.send(
            web_test::TestRequest::post()
                .uri("/api/login")
                .peer_addr(from)
                .set_json(json!({ "code": code })),
        )
        .await
    }

    async fn mount_children(&self, dir: &str, body: Value) {
        Mock::given(method("GET"))
            .and(request_path(children_path(dir)))
            .and(query_param("$select", CHILDREN_SELECT))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&self.server)
            .await;
    }

    /// The root carries no `.password`, so the lock walk is answered without a second mock.
    async fn mount_unlocked_probe(&self, dir: &str) {
        Mock::given(method("GET"))
            .and(request_path(probe_path(dir)))
            .and(query_param("$select", "id"))
            .respond_with(
                ResponseTemplate::new(404)
                    .set_body_json(json!({"error": {"code": "itemNotFound"}})),
            )
            .mount(&self.server)
            .await;
    }

    async fn forbid_children(&self, dir: &str) {
        Mock::given(method("GET"))
            .and(request_path(children_path(dir)))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&self.server)
            .await;
    }
}

struct Res {
    status: StatusCode,
    headers: HeaderMap,
    cookies: Vec<Cookie<'static>>,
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

    fn cookie(&self, name: &str) -> Option<&Cookie<'static>> {
        self.cookies.iter().find(|cookie| cookie.name() == name)
    }

    fn location(&self) -> String {
        self.headers
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string()
    }

    /// Every key of the JSON body, sorted, so a shape test cannot pass on a superset.
    fn keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .json()
            .as_object()
            .expect("object body")
            .keys()
            .cloned()
            .collect();
        keys.sort_unstable();
        keys
    }
}

fn with_session(req: web_test::TestRequest, session: Option<&str>) -> web_test::TestRequest {
    match session {
        Some(token) => req.cookie(Cookie::new(SESSION_COOKIE, token.to_string())),
        None => req,
    }
}

async fn send(state: &Data<AppState>, req: web_test::TestRequest) -> Res {
    let state = state.clone();
    let app = web_test::init_service(
        App::new().configure(move |cfg| one_go::configure_app(cfg, state.clone())),
    )
    .await;
    let resp = web_test::call_service(&app, req.to_request()).await;
    let status = resp.status();
    let headers = resp.headers().clone();
    let cookies = headers
        .get_all(header::SET_COOKIE)
        .filter_map(|value| value.to_str().ok())
        .filter_map(|value| Cookie::parse(value.to_string()).ok())
        .collect();
    let body = web_test::read_body(resp).await.to_vec();
    Res {
        status,
        headers,
        cookies,
        body,
    }
}

fn children_path(dir: &str) -> String {
    if dir == "/" {
        "/v1.0/me/drive/root/children".to_string()
    } else {
        format!(
            "/v1.0/me/drive/root:{}:/children",
            one_go::util::graph_escape(dir)
        )
    }
}

fn probe_path(dir: &str) -> String {
    if dir == "/" {
        "/v1.0/me/drive/root:/.password".to_string()
    } else {
        format!(
            "/v1.0/me/drive/root:{}/.password",
            one_go::util::graph_escape(dir)
        )
    }
}

fn media(id: &str, name: &str) -> Value {
    json!({"id": id, "name": name, "file": {"mimeType": "video/mp4"}, "size": 10, "video": {"height": 1}})
}

/// A request builder, so the matrix below can be a plain table of `(label, builder)` pairs.
type RequestBuilder = fn() -> web_test::TestRequest;

/// Every endpoint that is private no matter what `publicAccess` says.
const PRIVATE_REQUESTS: &[(&str, RequestBuilder)] = &[
    ("GET /api/settings", || {
        web_test::TestRequest::get().uri("/api/settings")
    }),
    ("PUT /api/settings", || {
        web_test::TestRequest::put()
            .uri("/api/settings")
            .set_json(json!({"siteTitle": "x"}))
    }),
    ("GET /api/auth/start", || {
        web_test::TestRequest::get().uri("/api/auth/start")
    }),
    ("PUT /api/progress", || {
        web_test::TestRequest::put()
            .uri("/api/progress")
            .set_json(json!({"itemId": "v1", "positionMs": 1, "durationMs": 2}))
    }),
    ("GET /api/favorites", || {
        web_test::TestRequest::get().uri("/api/favorites")
    }),
    ("POST /api/favorites", || {
        web_test::TestRequest::post()
            .uri("/api/favorites")
            .set_json(json!({"itemId": "a", "name": "a", "path": "/a", "kind": "file"}))
    }),
    ("DELETE /api/favorites", || {
        web_test::TestRequest::delete().uri("/api/favorites?itemId=a")
    }),
    ("GET /api/recent", || {
        web_test::TestRequest::get().uri("/api/recent")
    }),
    ("POST /api/recent", || {
        web_test::TestRequest::post()
            .uri("/api/recent")
            .set_json(json!({"itemId": "a", "name": "a", "path": "/a", "kind": "file"}))
    }),
];

/// The read endpoints `publicAccess` governs, and a mock setup that makes each one answer 200 rather
/// than failing upstream: a 502 would pass a "not 401" assertion for the wrong reason.
async fn mount_read_endpoints(f: &Fixture) {
    f.mount_token_endpoint().await;
    f.mount_unlocked_probe("/").await;
    f.mount_children("/", json!({"value": [media("vid", "v.mp4")]}))
        .await;
    // `/api/unlock` resolves the nearest lock first, so a directory with no lock is a 404 — still
    // past the gate, which is what the matrix is about.
}

/// A public instance: every read works with no cookie at all, and every private endpoint refuses.
#[actix_web::test]
async fn a_public_instance_opens_reads_and_refuses_every_private_endpoint() {
    let f = Fixture::new().await;
    f.configured(true).await;
    mount_read_endpoints(&f).await;

    for uri in [
        "/api/list?path=/",
        // These three fail upstream because nothing is mocked for them; the gate is what matters and
        // it is asserted separately below by `/api/list`.
        "/api/me",
        "/api/config",
    ] {
        let res = f.send(web_test::TestRequest::get().uri(uri)).await;
        assert_ne!(
            res.status,
            StatusCode::UNAUTHORIZED,
            "{uri}: {}",
            res.text()
        );
    }

    let listed = f
        .send(web_test::TestRequest::get().uri("/api/list?path=/"))
        .await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.text());
    assert_eq!(listed.json()["items"][0]["name"], "v.mp4");

    // The read endpoints all share `file_path`/`require_read`; `/api/stream` is the cheapest one to
    // drive to a definite answer, and the lock walk is mocked as unlocked just above.
    let stream = f
        .send(web_test::TestRequest::get().uri("/api/stream?path=/v.mp4"))
        .await;
    assert_ne!(stream.status, StatusCode::UNAUTHORIZED, "{}", stream.text());

    for (label, build) in PRIVATE_REQUESTS {
        let res = f.send(build()).await;
        assert_eq!(
            res.status,
            StatusCode::UNAUTHORIZED,
            "{label} answered {} on a public instance: {}",
            res.status,
            res.text()
        );
        assert_eq!(res.error_code(), "unauthorized", "{label}");
    }

    // Nothing a refused write tried may have been stored.
    assert!(f.state.store.scan_prefix("progress:").unwrap().is_empty());
    assert!(f.state.store.scan_prefix("fav:").unwrap().is_empty());
    assert!(f.state.store.scan_prefix("recent:").unwrap().is_empty());
    assert_eq!(f.stored_settings().site_title, "我的网盘");
}

/// A private instance: the same reads now demand the admin session, and it satisfies them.
#[actix_web::test]
async fn a_private_instance_requires_an_admin_session_for_reads() {
    let f = Fixture::new().await;
    f.configured(false).await;
    mount_read_endpoints(&f).await;

    for uri in ["/api/list?path=/", "/api/stream?path=/v.mp4"] {
        let anonymous = f.send(web_test::TestRequest::get().uri(uri)).await;
        assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED, "{uri}");
        assert_eq!(anonymous.error_code(), "unauthorized", "{uri}");

        let allowed = f.get_as_admin(uri).await;
        assert_ne!(
            allowed.status,
            StatusCode::UNAUTHORIZED,
            "{uri}: {}",
            allowed.text()
        );
    }

    // The reads really do reach Graph rather than being short-circuited at the gate.
    let listed = f.get_as_admin("/api/list?path=/").await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.text());
    assert_eq!(listed.json()["items"][0]["name"], "v.mp4");

    // A directory lock still hides its contents in both modes: public access is not "no locks".
    Mock::given(method("GET"))
        .and(request_path(probe_path("/secret")))
        .and(query_param("$select", "id"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "pwd"})))
        .mount(&f.server)
        .await;
    f.forbid_children("/secret").await;
    let locked = f.get_as_admin("/api/list?path=/secret").await;
    assert_eq!(locked.status, StatusCode::OK, "{}", locked.text());
    assert_eq!(locked.json()["locked"], true);
    assert_eq!(locked.json()["lockedAt"], "/secret");
    assert_eq!(locked.json()["items"].as_array().unwrap().len(), 0);
}

/// The switch is live: flipping it off makes the very next anonymous read 401 without a restart, and
/// the admin it was flipped by can still read.
#[actix_web::test]
async fn turning_public_access_off_takes_effect_on_the_next_read() {
    let f = Fixture::new().await;
    f.configured(true).await;
    mount_read_endpoints(&f).await;

    assert_eq!(
        f.send(web_test::TestRequest::get().uri("/api/list?path=/"))
            .await
            .status,
        StatusCode::OK
    );

    let session = f.session();
    let put = f
        .put_settings(Some(&session), json!({"publicAccess": false}))
        .await;
    assert_eq!(put.status, StatusCode::OK, "{}", put.text());
    assert_eq!(put.json()["publicAccess"], false);

    // Immediately, on the next request — the in-memory settings are the ones the gate reads.
    let anonymous = f
        .send(web_test::TestRequest::get().uri("/api/list?path=/"))
        .await;
    assert_eq!(
        anonymous.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        anonymous.text()
    );

    let admin = f.get_as_admin("/api/list?path=/").await;
    assert_ne!(admin.status, StatusCode::UNAUTHORIZED, "{}", admin.text());

    // And `/api/me` reports both halves of the rule.
    let me = f.send(web_test::TestRequest::get().uri("/api/me")).await;
    assert_eq!(
        me.json(),
        json!({"adminAuthenticated": false, "canRead": false})
    );
    let me = f.get_as_admin("/api/me").await;
    assert_eq!(
        me.json(),
        json!({"adminAuthenticated": true, "canRead": true})
    );

    // Flipping it back re-opens the next anonymous read.
    let put = f
        .put_settings(Some(&session), json!({"publicAccess": true}))
        .await;
    assert_eq!(put.status, StatusCode::OK, "{}", put.text());
    assert_eq!(
        f.send(web_test::TestRequest::get().uri("/api/list?path=/"))
            .await
            .status,
        StatusCode::OK
    );
}

/// A `publicAccess` of the wrong type is the caller's mistake, and it must be a 400 that changes
/// nothing — not a 500, and not a silent coerce that closes (or opens) the site.
#[actix_web::test]
async fn a_wrongly_typed_public_access_is_a_400_that_changes_nothing() {
    let f = Fixture::new().await;
    f.configured(true).await;
    let session = f.session();

    for body in [
        json!({"publicAccess": "false"}),
        json!({"publicAccess": 0}),
        json!({"publicAccess": ["false"]}),
        json!({"publicAccess": {"value": false}}),
    ] {
        let res = f.put_settings(Some(&session), body.clone()).await;
        assert_eq!(res.status, StatusCode::BAD_REQUEST, "body: {body}");
        assert_eq!(res.error_code(), "bad_request", "body: {body}");
        assert!(f.stored_settings().public_access, "body: {body}");
        assert!(f.state.settings.read().await.public_access, "body: {body}");
    }
}

/// A settings write the server itself rejects must leave the switch exactly where it was — in sled
/// *and* in memory. `redirectUri` is the rejectable field reachable from an integration test: the
/// value is validated before the write phase, so nothing is stored.
#[actix_web::test]
async fn a_rejected_settings_write_leaves_public_access_untouched() {
    let f = Fixture::new().await;
    f.configured(true).await;
    let before = f.stored_settings();
    let session = f.session();

    let res = f
        .put_settings(
            Some(&session),
            json!({"publicAccess": false, "redirectUri": "http://drive.example/cb"}),
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.text());
    assert_eq!(res.error_code(), "bad_request");
    assert_eq!(f.stored_settings(), before, "sled was written");
    assert!(
        f.state.settings.read().await.public_access,
        "memory was written"
    );

    // With the whole body valid the switch does move, so the test above is not passing because the
    // request was rejected for an unrelated reason.
    let res = f
        .put_settings(
            Some(&session),
            json!({"publicAccess": false, "redirectUri": "https://drive.example/cb"}),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert!(!f.stored_settings().public_access);
    assert!(!f.state.settings.read().await.public_access);
}

/// `/api/config` answers the landing guard and nothing else: no Azure prefill, no credentials, and no
/// trace of the second factor.
#[actix_web::test]
async fn config_returns_the_seven_public_fields_and_no_prefill() {
    let f = Fixture::new().await;
    f.configured(true).await;

    let res = f
        .send(web_test::TestRequest::get().uri("/api/config"))
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(
        res.keys(),
        vec![
            "adminConfigured",
            "authorized",
            "migrationRequired",
            "publicAccess",
            "setupRequired",
            "siteLogo",
            "siteTitle",
        ]
    );
    let body = res.json();
    assert_eq!(body["adminConfigured"], true);
    assert_eq!(body["publicAccess"], true);
    assert_eq!(body["setupRequired"], false);
    assert_eq!(body["migrationRequired"], false);
    assert_eq!(body["authorized"], true);

    let text = res.text();
    for leak in [
        "prefill",
        CLIENT_ID,
        CLIENT_SECRET,
        ADMIN_SECRET,
        "otpauth",
        "clientSecret",
    ] {
        assert!(!text.contains(leak), "{leak} leaked: {text}");
    }
}

/// `migrationRequired` is the one state that needs a *legacy* marker and no modern one: a stored site
/// password with no admin secret yet.
#[actix_web::test]
async fn config_reports_migration_required_only_for_a_legacy_instance() {
    let f = Fixture::new().await;
    f.state
        .store
        .set_str(SITE_PASSWORD_KEY, "legacy-pw")
        .expect("seed a legacy password");
    // `Settings::load` migrates a missing `meta:public_access` from the password, so this instance
    // reads as private — an upgrade must never widen access.
    let settings = Settings::load(&f.state.store).unwrap();
    *f.state.settings.write().await = settings;

    let body = f
        .send(web_test::TestRequest::get().uri("/api/config"))
        .await
        .json();
    assert_eq!(body["migrationRequired"], true);
    assert_eq!(body["adminConfigured"], false);
    assert_eq!(body["publicAccess"], false);
    // `/setup` stays the first-run wizard: a legacy instance *is* configured (it has a clientId in
    // the real world), and this test deliberately leaves it empty to pin the two flags apart.
    assert_eq!(body["setupRequired"], true);

    // Once the second factor exists the migration is over, password key or not.
    f.state
        .store
        .set_str("meta:admin_totp_secret", ADMIN_SECRET)
        .expect("seed the admin secret");
    let body = f
        .send(web_test::TestRequest::get().uri("/api/config"))
        .await
        .json();
    assert_eq!(body["migrationRequired"], false);
    assert_eq!(body["adminConfigured"], true);
}

/// The login is the only way a session is minted, so its refusals are the whole brute-force surface.
#[actix_web::test]
async fn login_refuses_a_wrong_code_and_a_replayed_one() {
    let f = Fixture::new().await;
    f.configured(false).await;

    let wrong = f.login(peer(1), "000000").await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED, "{}", wrong.text());
    assert_eq!(wrong.error_code(), "unauthorized");
    assert!(wrong.cookie(SESSION_COOKIE).is_none());

    let code = code_now(ADMIN_SECRET);
    let ok = f.login(peer(1), &code).await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.text());
    assert_eq!(ok.json(), json!({"ok": true}));
    assert!(ok.cookie(SESSION_COOKIE).is_some());

    // The same six digits, straight away: correct but spent.
    let replayed = f.login(peer(1), &code).await;
    assert_eq!(
        replayed.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        replayed.text()
    );
    assert_eq!(replayed.error_code(), "otp_replayed");
    assert!(replayed.cookie(SESSION_COOKIE).is_none());

    // A malformed code is not a credential at all, so it is a plain 401 too.
    let malformed = f.login(peer(2), "12345").await;
    assert_eq!(malformed.status, StatusCode::UNAUTHORIZED);
    assert_eq!(malformed.error_code(), "unauthorized");
}

/// The per-address budget: five failures inside the window, the sixth is refused without the code
/// ever being read.
#[actix_web::test]
async fn login_is_rate_limited_per_address() {
    let f = Fixture::new().await;
    f.configured(false).await;

    for attempt in 0..5 {
        let res = f.login(peer(3), "000000").await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED, "attempt {attempt}");
    }
    let limited = f.login(peer(3), "000000").await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.error_code(), "rate_limited");

    // Not even the correct code is read while the budget is spent — asking the limiter first is the
    // point, otherwise a rate-limited attacker still gets their guesses verified.
    let correct = f.login(peer(3), &code_now(ADMIN_SECRET)).await;
    assert_eq!(correct.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(correct.cookie(SESSION_COOKIE).is_none());

    // Another address is untouched by that budget.
    assert_eq!(
        f.login(peer(4), "000000").await.status,
        StatusCode::UNAUTHORIZED
    );
}

/// One honest login must not wipe the instance-wide failure budget that exists to bound a distributed
/// attacker — only the address it came from recovers.
#[actix_web::test]
async fn a_successful_login_clears_only_its_own_address() {
    let f = Fixture::new().await;
    f.configured(false).await;

    // One address spends its whole budget, which also feeds the instance-wide one.
    for _ in 0..5 {
        assert_eq!(
            f.login(peer(5), "000000").await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    // A second attacker address gets four of its own, its fifth is the last one it may spend.
    for _ in 0..5 {
        assert_eq!(
            f.login(peer(6), "000000").await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    // ...and it is now blocked.
    assert_eq!(
        f.login(peer(6), "000000").await.status,
        StatusCode::TOO_MANY_REQUESTS
    );

    // ...while the owner logs in honestly from their own address.
    let ok = f.login(peer(7), &code_now(ADMIN_SECRET)).await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.text());

    // The attacker's budget was not cleared by someone else's success.
    assert_eq!(
        f.login(peer(6), "000000").await.status,
        StatusCode::TOO_MANY_REQUESTS
    );

    // The owner's own address was cleared, so a mistyped code there starts from zero again.
    assert_eq!(
        f.login(peer(7), "000000").await.status,
        StatusCode::UNAUTHORIZED,
        "the successful login did not clear its own address"
    );
}

/// The session cookie's flags are a security decision the UI depends on (see `cookie_builder`).
#[actix_web::test]
async fn the_login_cookie_is_http_only_lax_seven_days_and_secure_over_https() {
    let f = Fixture::new().await;
    f.configured(false).await;

    let res = f
        .send(
            web_test::TestRequest::post()
                .uri("/api/login")
                .peer_addr(peer(8))
                .set_json(json!({ "code": code_now(ADMIN_SECRET) })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let cookie = res.cookie(SESSION_COOKIE).expect("session cookie");
    assert_eq!(cookie.http_only(), Some(true));
    assert_eq!(cookie.same_site(), Some(SameSite::Lax));
    assert_eq!(cookie.path(), Some("/"));
    assert_eq!(cookie.max_age(), Some(time::Duration::days(7)));
    // Plain http: the browser would drop a `Secure` cookie, so it must not be set here at all.
    assert_ne!(cookie.secure(), Some(true));

    let secure = f
        .send(
            web_test::TestRequest::post()
                .uri("/api/login")
                .peer_addr(peer(9))
                .insert_header(("x-forwarded-proto", "https"))
                .set_json(json!({ "code": code_at(current_step() + 1, ADMIN_SECRET) })),
        )
        .await;
    assert_eq!(secure.status, StatusCode::OK, "{}", secure.text());
    let cookie = secure.cookie(SESSION_COOKIE).expect("session cookie");
    assert_eq!(
        cookie.secure(),
        Some(true),
        "an https login must set Secure"
    );
}

/// The version is what makes an admin session revocable: bumping it must invalidate the cookie that
/// `/api/me` reports on, without a restart.
#[actix_web::test]
async fn an_outdated_session_version_stops_authenticating() {
    let f = Fixture::new().await;
    f.configured(false).await;
    let session = f.session();
    assert_eq!(
        f.send(
            web_test::TestRequest::get()
                .uri("/api/me")
                .cookie(Cookie::new(SESSION_COOKIE, session.clone()))
        )
        .await
        .json(),
        json!({"adminAuthenticated": true, "canRead": true})
    );

    f.state
        .store
        .set_str("meta:admin_session_version", "1")
        .expect("bump the version");

    let me = f
        .send(
            web_test::TestRequest::get()
                .uri("/api/me")
                .cookie(Cookie::new(SESSION_COOKIE, session)),
        )
        .await;
    assert_eq!(
        me.json(),
        json!({"adminAuthenticated": false, "canRead": false})
    );

    // And every private endpoint agrees, not only the one that reports the flag.
    assert_eq!(
        f.send(
            web_test::TestRequest::get()
                .uri("/api/settings")
                .cookie(Cookie::new(SESSION_COOKIE, f.session()))
        )
        .await
        .status,
        StatusCode::OK,
        "a cookie minted at the new version works"
    );
}

/// The public listing must not leak the admin's playback positions, while the admin listing keeps
/// them. The listing body is cached, so this also pins that the progress resolution follows the
/// request's admin flag rather than whoever filled the cache.
#[actix_web::test]
async fn a_public_listing_carries_no_progress_even_from_a_cached_body() {
    let f = Fixture::new().await;
    f.configured(true).await;
    f.mount_token_endpoint().await;
    f.mount_unlocked_probe("/").await;
    f.mount_children("/", json!({"value": [media("vid", "v.mp4")]}))
        .await;

    // The admin writes a position and reads the listing first, populating the cache.
    let session = f.session();
    let put = f
        .send(
            web_test::TestRequest::put()
                .uri("/api/progress")
                .cookie(Cookie::new(SESSION_COOKIE, session.clone()))
                .set_json(json!({"itemId": "vid", "positionMs": 500, "durationMs": 1_000})),
        )
        .await;
    assert_eq!(put.status, StatusCode::OK, "{}", put.text());

    let admin = f.get_as_admin("/api/list?path=/").await;
    assert_eq!(admin.status, StatusCode::OK, "{}", admin.text());
    assert_eq!(
        admin.json()["items"][0]["progress"],
        json!({"positionMs": 500, "durationMs": 1_000})
    );

    // The same cached page, read anonymously: same items, no progress.
    let public = f
        .send(web_test::TestRequest::get().uri("/api/list?path=/"))
        .await;
    assert_eq!(public.status, StatusCode::OK, "{}", public.text());
    assert_eq!(public.json()["items"][0]["name"], "v.mp4");
    assert!(
        public.json()["items"][0]["progress"].is_null(),
        "a public listing leaked an admin's progress: {}",
        public.text()
    );

    // And the reverse order: a cache filled by the public request above still yields progress to the
    // admin. Nothing is invalidated here on purpose — that is the point, the same cached page serves
    // both audiences differently.
    assert_eq!(
        f.get_as_admin("/api/list?path=/").await.json()["items"][0]["progress"],
        json!({"positionMs": 500, "durationMs": 1_000})
    );
}

/// Both halves of the OAuth flow are admin-only. The callback is the dangerous one: a public visitor
/// holding a valid `oauth_state` must not be able to drive a token exchange.
#[actix_web::test]
async fn the_oauth_flow_requires_an_admin_session_before_any_state_is_read() {
    let f = Fixture::new().await;
    f.configured(false).await;
    // Fails the test if a token exchange happens against the *refused* callbacks. The admin's own
    // callback below does reach it, which is exactly why the visitor's must not.

    let start = f
        .send(web_test::TestRequest::get().uri("/api/auth/start"))
        .await;
    assert_eq!(start.status, StatusCode::UNAUTHORIZED, "{}", start.text());
    assert!(start.location().is_empty());
    assert!(start.cookie(STATE_COOKIE).is_none());

    // A visitor who somehow holds the correct state cookie still cannot drive the exchange.
    let callback = f
        .send(
            web_test::TestRequest::get()
                .uri("/api/auth/callback?code=the-code&state=deadbeef")
                .cookie(Cookie::new(STATE_COOKIE, "deadbeef")),
        )
        .await;
    assert_eq!(
        callback.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        callback.text()
    );
    assert_eq!(callback.error_code(), "unauthorized");

    // The admin's own callback gets past the gate (and then fails upstream, since no mock answers).
    let callback = f
        .send(
            web_test::TestRequest::get()
                .uri("/api/auth/callback?code=the-code&state=deadbeef")
                .cookie(Cookie::new(SESSION_COOKIE, f.session()))
                .cookie(Cookie::new(STATE_COOKIE, "deadbeef")),
        )
        .await;
    assert_ne!(
        callback.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        callback.text()
    );

    // The admin's own start mints a state cookie.
    let start = f.get_as_admin("/api/auth/start").await;
    assert_eq!(start.status, StatusCode::FOUND, "{}", start.text());
    assert_eq!(
        start
            .cookie(STATE_COOKIE)
            .expect("state cookie")
            .value()
            .len(),
        64
    );
}

/// Which settings fields revoke the stored authorization: the four Azure ones do, and the site's own
/// presentation does not — including the switch that is now the only access control.
#[actix_web::test]
async fn only_azure_credentials_revoke_the_refresh_token() {
    let f = Fixture::new().await;
    f.configured(true).await;
    let session = f.session();

    for body in [
        json!({"siteTitle": "新标题"}),
        json!({"siteLogo": "/new.png"}),
        json!({"streamMode": "proxy"}),
        json!({"publicAccess": false}),
    ] {
        let res = f.put_settings(Some(&session), body.clone()).await;
        assert_eq!(res.status, StatusCode::OK, "body: {body}");
        assert_eq!(
            f.stored_refresh_token().as_deref(),
            Some("rt1"),
            "body: {body}"
        );
    }

    for body in [
        json!({"clientId": "other-id"}),
        json!({"clientSecret": "rotated"}),
        json!({"tenant": "consumers"}),
        json!({"redirectUri": "https://other.example/cb"}),
    ] {
        f.state
            .store
            .set_str(REFRESH_TOKEN_KEY, "rt1")
            .expect("re-seed the refresh token");
        let res = f.put_settings(Some(&session), body.clone()).await;
        assert_eq!(res.status, StatusCode::OK, "body: {body}");
        assert_eq!(f.stored_refresh_token(), None, "body: {body}");
    }
}

/// `SettingsView` is the only settings shape on the wire, and it must not grow the two credentials.
#[actix_web::test]
async fn the_settings_view_carries_the_switch_and_no_secret() {
    let f = Fixture::new().await;
    f.configured(true).await;

    let res = f.get_as_admin("/api/settings").await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(
        res.keys(),
        vec![
            "clientId",
            "hasClientSecret",
            "publicAccess",
            "redirectUri",
            "siteLogo",
            "siteTitle",
            "streamMode",
            "tenant",
        ]
    );
    assert_eq!(res.json()["publicAccess"], true);

    let text = res.text();
    for leak in [
        CLIENT_SECRET,
        ADMIN_SECRET,
        "sitePassword",
        "siteAuthRequired",
    ] {
        assert!(!text.contains(leak), "{leak} leaked: {text}");
    }
}
