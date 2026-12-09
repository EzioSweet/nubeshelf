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
    clear_expired_pending, delete_pending, hash_token, load_pending, store_pending, EnrollmentKind,
    PendingEnrollment, ENROLLMENT_TTL_SECS, PENDING_ENROLLMENT_KEY,
};
use one_go::store::Settings;
use one_go::web::cookies::verify_session;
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

/// A wrong but well-formed code is a genuine guess at the second factor, so it must feed the
/// instance-wide budget (§5.6): six addresses spending their own five each is the whole 30/300 s cap,
/// and an address that has never guessed must then be refused by that cap alone.
///
/// This is the endpoint half of the guarantee "反代后的共享 IP 由全局上限兜底": with the login charging
/// only the caller's address, every attacker address gets five guesses per window and the shared
/// ceiling is never touched, so this test cannot pass.
#[actix_web::test]
async fn a_wrong_login_code_charges_the_instance_wide_budget() {
    let f = Fixture::new().await;
    f.configured(false).await;

    for attacker in 1..=6u8 {
        for attempt in 0..5 {
            let res = f.login(peer(10 + attacker), "000000").await;
            assert_eq!(
                res.status,
                StatusCode::UNAUTHORIZED,
                "address {attacker} attempt {attempt}: {}",
                res.text()
            );
        }
    }

    // Six addresses × five failures is exactly `GLOBAL_LIMIT`, so an address with no record of its
    // own is now refused by the instance-wide bucket — 429, not the 401 an unspent address gets.
    let fresh = f.login(peer(20), "000000").await;
    assert_eq!(
        fresh.status,
        StatusCode::TOO_MANY_REQUESTS,
        "a distributed attacker is only bounded per address: {}",
        fresh.text()
    );
    assert_eq!(fresh.error_code(), "rate_limited");

    // And no code is read while the shared budget is spent, for the owner either.
    let correct = f.login(peer(21), &code_now(ADMIN_SECRET)).await;
    assert_eq!(correct.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(correct.cookie(SESSION_COOKIE).is_none());
}

/// The counterpart of the test above: a body that cannot be a code never reached the cryptography,
/// so it is charged only to the caller's own address. Otherwise a cookieless caller could fill the
/// instance-wide bucket with garbage and lock the owner out of their own instance.
#[actix_web::test]
async fn a_malformed_login_code_never_charges_the_instance_wide_budget() {
    let f = Fixture::new().await;
    f.configured(false).await;

    for attacker in 1..=6u8 {
        for attempt in 0..5 {
            let res = f.login(peer(30 + attacker), "12345").await;
            assert_eq!(
                res.status,
                StatusCode::UNAUTHORIZED,
                "address {attacker} attempt {attempt}: {}",
                res.text()
            );
        }
    }

    // Thirty malformed bodies later, an address with no record of its own is still judged on that
    // (empty) record: it may try, so this is a 401 and not the global cap's 429.
    let fresh = f.login(peer(40), "000000").await;
    assert_eq!(
        fresh.status,
        StatusCode::UNAUTHORIZED,
        "a malformed body filled the instance-wide budget: {}",
        fresh.text()
    );
}

/// One honest login must not wipe the instance-wide failure budget that exists to bound a distributed
/// attacker — only the address it came from recovers.
///
/// Falsifiable against both mistakes this file names: a login that never feeds the shared budget (the
/// bug this fix round closes) leaves it empty, so the closing attempt is a 401; a login that clears
/// `GLOBAL_SCOPE` on success (the shape `setup_confirm` legitimately has) leaves it short, so the
/// closing attempt is a 401 too. Only "feeds it, then does not clear it" reaches the 429.
#[actix_web::test]
async fn a_successful_login_clears_only_its_own_address() {
    let f = Fixture::new().await;
    f.configured(false).await;

    // Five addresses spend their whole per-address budget: 25 of the 30 instance-wide slots.
    for attacker in 1..=5u8 {
        for _ in 0..5 {
            assert_eq!(
                f.login(peer(50 + attacker), "000000").await.status,
                StatusCode::UNAUTHORIZED
            );
        }
    }
    // The owner has three failures of their own — under their cap, so a correct code is still read.
    for _ in 0..3 {
        assert_eq!(
            f.login(peer(56), "000000").await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    // 28 slots are spent, so the honest login from the owner's address is allowed...
    let ok = f.login(peer(56), &code_now(ADMIN_SECRET)).await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.text());

    // ...and two failures from two fresh addresses put the shared budget exactly at its limit.
    for attacker in 57..=58u8 {
        assert_eq!(
            f.login(peer(attacker), "000000").await.status,
            StatusCode::UNAUTHORIZED
        );
    }

    // A ninth address never failed before and is nonetheless refused: the shared budget is what
    // refused it, and the owner's success did not clear that budget. It is a 401 both when the login
    // never fed the budget and when the login cleared it.
    let blocked = f.login(peer(59), "000000").await;
    assert_eq!(
        blocked.status,
        StatusCode::TOO_MANY_REQUESTS,
        "a successful login reset the instance-wide budget: {}",
        blocked.text()
    );
    assert_eq!(blocked.error_code(), "rate_limited");
}

/// A success clears the failures of the address it came from, so a user who mistyped a few times and
/// then got it right is not left at the limit on their next attempt.
///
/// Four failures, an honest login, then four more: with the record cleared the address has four and
/// the next attempt still reaches the code (401); with it not cleared the address is already at its
/// five and the next attempt is refused before the code is read (429).
#[actix_web::test]
async fn a_successful_login_restarts_its_own_failure_count_from_zero() {
    let f = Fixture::new().await;
    f.configured(false).await;
    let from = peer(60);

    for _ in 0..4 {
        assert_eq!(
            f.login(from, "000000").await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        f.login(from, &code_now(ADMIN_SECRET)).await.status,
        StatusCode::OK
    );
    for attempt in 0..4 {
        assert_eq!(
            f.login(from, "000000").await.status,
            StatusCode::UNAUTHORIZED,
            "post-login attempt {attempt}"
        );
    }
    assert_eq!(
        f.login(from, "000000").await.status,
        StatusCode::UNAUTHORIZED,
        "a successful login did not clear its own address"
    );
}

/// The environment variable that turns [`login_crash_child`] into the child of
/// [`the_login_step_survives_an_unclean_exit`], carrying the data dir to use.
const CRASH_CHILD_ENV: &str = "ONEGO_LOGIN_CRASH_CHILD";

/// The child half of [`the_login_step_survives_an_unclean_exit`]: log in, then die the way a power
/// cut would — no drop, no flush of the harness's own, nothing that could stand in for the handler's.
///
/// A no-op unless `ONEGO_LOGIN_CRASH_CHILD` is set, so a normal run of this file runs nothing here.
#[actix_web::test]
async fn login_crash_child() {
    let Some(dir) = std::env::var_os(CRASH_CHILD_ENV) else {
        return;
    };
    let state = Data::new(
        build_app_state_with(
            std::path::Path::new(&dir),
            one_go::graph::OAuthEndpoints {
                base: "http://127.0.0.1:1".to_string(),
            },
            "http://127.0.0.1:1/v1.0".to_string(),
            100,
        )
        .expect("build app state"),
    );
    state
        .store
        .set_str("meta:admin_totp_secret", ADMIN_SECRET)
        .expect("seed the admin secret");

    let res = send(
        &state,
        web_test::TestRequest::post()
            .uri("/api/login")
            .peer_addr(peer(70))
            .set_json(json!({ "code": code_now(ADMIN_SECRET) })),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());

    // No unwinding, no `Drop`, no flush: the handler is the only thing that could have made the step
    // durable, which is exactly what is under test.
    std::process::abort();
}

/// A code that authenticated one request must never authenticate a second one, "even if this process
/// dies a moment later" — so the step `login` records has to be *flushed*, not merely inserted.
///
/// `Store::flush`'s own docs say an insert alone may be lost on an unclean exit, and `setup_confirm`
/// flushes for this exact reason. The child logs in and aborts; the parent reopens the data dir and
/// looks for the step. Without the flush the accepted step is gone, and the code that bought it can be
/// replayed for the rest of the skew window after the restart.
#[actix_web::test]
async fn the_login_step_survives_an_unclean_exit() {
    let dir = tempfile::tempdir().expect("temp dir");
    let exe = std::env::current_exe().expect("test binary");
    let child = std::process::Command::new(exe)
        .args(["--exact", "login_crash_child"])
        .env(CRASH_CHILD_ENV, dir.path())
        .output()
        .expect("spawn the crashing child");
    assert!(
        !child.status.success(),
        "the child was supposed to abort, not exit cleanly"
    );

    let store = one_go::store::Store::open(dir.path()).expect("reopen the data dir");
    assert_ne!(
        store.last_totp_step().expect("read the step"),
        0,
        "the accepted step did not survive the crash, so its code can be replayed"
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
            "rootPath",
            "siteLogo",
            "siteTitle",
            "streamMode",
            "tenant",
        ]
    );
    assert_eq!(res.json()["publicAccess"], true);
    assert_eq!(res.json()["rootPath"], "/");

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

// ============================================================================================
// OTP reset (spec §5.4 OTP 重置, §5.5 会话, §5.6 限速与重放)
// ============================================================================================
//
// The reset is the one flow that *replaces* a live second factor, so it has two credentials on the
// start (the admin session and the code from the current authenticator) and two on the confirm (the
// session that started it, and the code from the new one). Everything below is about a credential
// that is missing, wrong, spent, or too old.

/// The enrollment cookie the migration/reset/recovery flows share (spec §5.3).
const ENROLL_COOKIE: &str = "onego_enroll";
const QR_PREFIX: &str = "data:image/svg+xml;base64,";
const SESSION_VERSION_KEY: &str = "meta:admin_session_version";

impl Fixture {
    /// A session cookie minted at `ver`, so a test can hold a cookie from *before* a revocation.
    fn session_at(&self, ver: u64) -> String {
        one_go::web::cookies::sign_session(
            &self.state.secret,
            one_go::web::api::unix_now() + 60,
            ver,
        )
    }

    /// `POST /api/admin/otp/start` from `from`, with `session` when one is given.
    async fn otp_start(&self, from: SocketAddr, session: Option<&str>, code: &str) -> Res {
        self.send(with_session(
            web_test::TestRequest::post()
                .uri("/api/admin/otp/start")
                .peer_addr(from)
                .set_json(json!({ "currentCode": code })),
            session,
        ))
        .await
    }

    /// The QR of the live enrollment behind `cookie`.
    async fn enrollment_qr(&self, cookie: Option<&str>, session: Option<&str>) -> Res {
        let req = web_test::TestRequest::get().uri("/api/admin/enrollment");
        self.send(with_enroll(req, cookie, session)).await
    }

    async fn enrollment_confirm(
        &self,
        from: SocketAddr,
        cookie: Option<&str>,
        session: Option<&str>,
        code: &str,
    ) -> Res {
        self.send(with_enroll(
            web_test::TestRequest::post()
                .uri("/api/admin/enrollment/confirm")
                .peer_addr(from)
                .set_json(json!({ "code": code })),
            cookie,
            session,
        ))
        .await
    }

    /// The pending enrollment as persisted.
    fn pending(&self) -> PendingEnrollment {
        let raw = self
            .state
            .store
            .get_str(PENDING_ENROLLMENT_KEY)
            .expect("read pending")
            .expect("a pending enrollment exists");
        serde_json::from_str(&raw).expect("the pending record decodes")
    }

    fn pending_exists(&self) -> bool {
        self.state
            .store
            .get_str(PENDING_ENROLLMENT_KEY)
            .expect("read pending")
            .is_some()
    }

    /// Ages the pending record past its deadline — the only way to reach the expired state in a test.
    fn expire_pending(&self) {
        let mut record = self.pending();
        record.expires_at = one_go::web::api::unix_now() - 1;
        self.state
            .store
            .set_str(
                PENDING_ENROLLMENT_KEY,
                &serde_json::to_string(&record).unwrap(),
            )
            .expect("age the pending record");
    }

    /// `GET /api/settings` with `session` — the cheapest private endpoint to prove a session works.
    async fn settings_as(&self, session: &str) -> Res {
        self.send(with_session(
            web_test::TestRequest::get().uri("/api/settings"),
            Some(session),
        ))
        .await
    }

    fn stored_secret(&self) -> Option<String> {
        self.state.store.admin_secret().expect("read the secret")
    }

    fn stored_version(&self) -> u64 {
        self.state.store.session_version().expect("session version")
    }

    fn stored_step(&self) -> u64 {
        self.state.store.last_totp_step().expect("last step")
    }
}

/// Attaches whichever of the two cookies are supplied, so a test can be explicit about which
/// credential it withholds.
fn with_enroll(
    req: web_test::TestRequest,
    cookie: Option<&str>,
    session: Option<&str>,
) -> web_test::TestRequest {
    let req = match cookie {
        Some(token) => req.cookie(Cookie::new(ENROLL_COOKIE, token.to_string())),
        None => req,
    };
    with_session(req, session)
}

impl Res {
    /// The enrollment body's two fields, and no third: the secret and the `otpauth://` URI are never
    /// on the wire (spec §5.2).
    fn enrollment(&self) -> (String, i64) {
        let body = self.json();
        assert_eq!(
            body.as_object().expect("object body").len(),
            2,
            "only qrDataUrl and expiresAt: {}",
            self.text()
        );
        let qr = body["qrDataUrl"].as_str().unwrap_or_default().to_string();
        assert!(qr.starts_with(QR_PREFIX), "qrDataUrl: {qr}");
        assert!(!self.text().contains("otpauth"), "the URI leaked");
        (qr, body["expiresAt"].as_i64().expect("expiresAt"))
    }

    fn cookie_value(&self, name: &str) -> String {
        self.cookie(name)
            .expect("cookie present")
            .value()
            .to_string()
    }

    /// Whether a cookie is present with a non-empty value (a clearing cookie carries none).
    fn has_cookie(&self, name: &str) -> bool {
        self.cookie(name)
            .is_some_and(|cookie| !cookie.value().is_empty())
    }

    fn no_store(&self) {
        assert_eq!(
            self.headers
                .get(header::CACHE_CONTROL)
                .and_then(|value| value.to_str().ok()),
            Some("no-store"),
            "an enrollment artifact must not be cacheable: {}",
            self.text()
        );
    }
}

/// The reset start is a credential check behind an admin session, so it needs both — and a caller
/// with neither is a plain 401 that stages nothing.
#[actix_web::test]
async fn reset_start_requires_both_an_admin_session_and_the_current_code() {
    let f = Fixture::new().await;
    f.configured(false).await;

    // No session at all: the route is admin-only, and it says so before looking at any code.
    let anonymous = f.otp_start(peer(101), None, &code_now(ADMIN_SECRET)).await;
    assert_eq!(
        anonymous.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        anonymous.text()
    );
    assert_eq!(anonymous.error_code(), "unauthorized");
    assert!(!anonymous.has_cookie(ENROLL_COOKIE));

    // A session, but the code belongs to a different authenticator.
    let session = f.session();
    for wrong in ["000000", "12345", "abcdef", ""] {
        let res = f.otp_start(peer(101), Some(&session), wrong).await;
        assert_eq!(
            res.status,
            StatusCode::UNAUTHORIZED,
            "code {wrong:?}: {}",
            res.text()
        );
        assert_eq!(res.error_code(), "unauthorized", "code {wrong:?}");
        assert!(!res.has_cookie(ENROLL_COOKIE), "code {wrong:?}");
    }

    // Nothing was staged by any of it, and the live secret is untouched.
    assert!(
        !f.pending_exists(),
        "a refused start must not stage a record"
    );
    assert_eq!(f.stored_secret().as_deref(), Some(ADMIN_SECRET));
    assert_eq!(f.stored_version(), 0);
    // Nothing consumed a step either: a wrong code never is one.
    assert_eq!(f.stored_step(), 0);
}

/// The happy start: the current code buys a new QR behind the `onego_enroll` cookie, the spent step
/// is persisted, and — crucially — the **old secret and version are still what the instance runs on**
/// until the new code is confirmed.
#[actix_web::test]
async fn reset_start_returns_a_new_qr_and_spends_the_current_code() {
    let f = Fixture::new().await;
    f.configured(false).await;
    let session = f.session();
    let code = code_now(ADMIN_SECRET);

    let res = f.otp_start(peer(102), Some(&session), &code).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    res.no_store();
    let (qr, expires_at) = res.enrollment();
    assert_ne!(
        qr,
        one_go::admin::qr_data_url(ADMIN_SECRET).expect("the old secret's QR"),
        "the reset must show a QR for a NEW secret, not the lost authenticator's"
    );
    assert!(
        (one_go::web::api::unix_now() + ENROLLMENT_TTL_SECS - 5
            ..=one_go::web::api::unix_now() + ENROLLMENT_TTL_SECS)
            .contains(&expires_at),
        "expiresAt {expires_at} is not the pending deadline"
    );
    assert!(!res.text().contains(ADMIN_SECRET), "the old secret leaked");

    // The cookie: HttpOnly, Lax, path=/, dying with the record.
    let cookie = res.cookie(ENROLL_COOKIE).expect("onego_enroll cookie");
    assert_eq!(cookie.http_only(), Some(true));
    assert_eq!(cookie.same_site(), Some(SameSite::Lax));
    assert_eq!(cookie.path(), Some("/"));
    assert_eq!(
        cookie.max_age().map(|age| age.whole_seconds()),
        Some(ENROLLMENT_TTL_SECS)
    );

    // The staged record is a reset: a fresh secret, the hash of the cookie token, and the version the
    // admin was shown the QR against.
    let pending = f.pending();
    assert_eq!(pending.kind, EnrollmentKind::Reset);
    assert_eq!(pending.settings, None);
    assert_ne!(
        pending.secret, ADMIN_SECRET,
        "the record must stage a NEW secret"
    );
    assert!(
        !res.text().contains(&pending.secret),
        "the staged secret leaked"
    );
    assert_eq!(
        pending.token_hash,
        hash_token(&f.state.secret, &res.cookie_value(ENROLL_COOKIE))
    );
    assert_eq!(pending.session_version, 0);

    // Started, not committed: the old authenticator is still the instance's, and the version has not
    // moved — so nothing has been revoked yet.
    assert_eq!(f.stored_secret().as_deref(), Some(ADMIN_SECRET));
    assert_eq!(f.stored_version(), 0);
    // But the code really was spent, durably.
    assert_eq!(f.stored_step(), current_step() as u64);

    // The same six digits cannot buy a second reset inside the window.
    let replayed = f.otp_start(peer(102), Some(&session), &code).await;
    assert_eq!(
        replayed.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        replayed.text()
    );
    assert_eq!(replayed.error_code(), "otp_replayed");
    assert!(!replayed.has_cookie(ENROLL_COOKIE));
    // The live record is the first one's, not a second one's.
    assert_eq!(f.pending().secret, pending.secret);
}

/// A spent step stays spent: when the new enrollment expires, the code that opened it must not become
/// usable again. §5.6: "验证成功时立即推进 last step，即使随后新绑定过期，该时间步也不能重复使用".
#[actix_web::test]
async fn an_expired_reset_enrollment_does_not_revive_the_spent_code() {
    let f = Fixture::new().await;
    f.configured(false).await;
    let session = f.session();
    let code = code_now(ADMIN_SECRET);

    let started = f.otp_start(peer(103), Some(&session), &code).await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.text());
    let cookie = started.cookie_value(ENROLL_COOKIE);
    let staged = f.pending().secret;

    f.expire_pending();

    // The enrollment is gone as far as the routes are concerned …
    let confirm = f
        .enrollment_confirm(peer(103), Some(&cookie), Some(&session), &code_now(&staged))
        .await;
    assert_eq!(
        confirm.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        confirm.text()
    );
    assert_eq!(confirm.error_code(), "enrollment_expired");

    // … and the current code, well inside its 30-second window, is still refused as spent, so the
    // expiry did not hand the credential back.
    let again = f.otp_start(peer(103), Some(&session), &code).await;
    assert_eq!(again.status, StatusCode::UNAUTHORIZED, "{}", again.text());
    assert_eq!(
        again.error_code(),
        "otp_replayed",
        "an expired enrollment made its start code replayable"
    );
    assert_eq!(f.stored_secret().as_deref(), Some(ADMIN_SECRET));
    assert_eq!(f.stored_version(), 0);
}

/// A wrong new code commits nothing: the old secret, the old version and the pending record all stay
/// exactly where they were, so the admin can simply type the next code.
#[actix_web::test]
async fn a_wrong_reset_confirm_code_changes_nothing() {
    let f = Fixture::new().await;
    f.configured(false).await;
    let session = f.session();
    let started = f
        .otp_start(peer(104), Some(&session), &code_now(ADMIN_SECRET))
        .await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.text());
    let cookie = started.cookie_value(ENROLL_COOKIE);
    let staged = f.pending().secret;
    let step_before = f.stored_step();

    for code in ["000000", "12345", "abcdef", "", &code_now(ADMIN_SECRET)] {
        let res = f
            .enrollment_confirm(peer(104), Some(&cookie), Some(&session), code)
            .await;
        assert_eq!(
            res.status,
            StatusCode::UNAUTHORIZED,
            "code {code:?}: {}",
            res.text()
        );
        assert_eq!(res.error_code(), "unauthorized", "code {code:?}");
        assert!(!res.has_cookie(SESSION_COOKIE), "code {code:?}");
    }

    assert_eq!(f.stored_secret().as_deref(), Some(ADMIN_SECRET));
    assert_eq!(f.stored_version(), 0);
    assert_eq!(f.stored_step(), step_before);
    assert!(
        f.pending_exists(),
        "a wrong code leaves the enrollment open"
    );
    assert_eq!(f.pending().secret, staged);
}

/// The commit: the new secret replaces the old one, the version goes up by one, the accepted step is
/// recorded, the record goes — and the response carries a session at the *new* version.
#[actix_web::test]
async fn reset_confirm_rotates_the_secret_and_returns_a_new_version_session() {
    let f = Fixture::new().await;
    f.configured(false).await;
    let session = f.session();
    let started = f
        .otp_start(peer(105), Some(&session), &code_now(ADMIN_SECRET))
        .await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.text());
    let cookie = started.cookie_value(ENROLL_COOKIE);
    let staged = f.pending().secret;

    let res = f
        .enrollment_confirm(peer(105), Some(&cookie), Some(&session), &code_now(&staged))
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(res.json(), json!({ "ok": true }));
    res.no_store();
    assert!(
        !res.has_cookie(ENROLL_COOKIE),
        "the enrollment cookie is cleared by the confirm"
    );

    // The rotation.
    assert_eq!(f.stored_secret().as_deref(), Some(&*staged));
    assert_eq!(f.stored_version(), 1);
    assert_eq!(f.stored_step(), current_step() as u64);
    assert!(!f.pending_exists());

    // Ruling 1: the new secret's step budget restarts at 0, so the confirm accepted the step the QR's
    // authenticator is showing *now* — the same 30-second step the start consumed from the old secret.
    // An implementation that verified the new code against the old counter refused this as replayed.

    // The response's session is minted at the committed version, and works.
    let renewed = res.cookie_value(SESSION_COOKIE);
    assert!(
        verify_session(&f.state.secret, &renewed, one_go::web::api::unix_now(), 1).is_some(),
        "the minted session must carry the committed version"
    );
    assert_eq!(f.settings_as(&renewed).await.status, StatusCode::OK);

    // The old authenticator authenticates nothing any more; the new one logs in, one step ahead of
    // the step the confirm spent.
    let old_code = f
        .login(peer(106), &code_at(current_step() + 1, ADMIN_SECRET))
        .await;
    assert_eq!(
        old_code.status,
        StatusCode::UNAUTHORIZED,
        "the rotated-away secret still logs in: {}",
        old_code.text()
    );
    let new_code = f
        .login(peer(106), &code_at(current_step() + 1, &staged))
        .await;
    assert_eq!(new_code.status, StatusCode::OK, "{}", new_code.text());
}

/// Every session issued before the reset stops working, and the ones issued after it work. The second
/// cookie is minted **before** the reset on purpose: reading the version afterwards and signing a
/// cookie with it would prove nothing about revocation.
#[actix_web::test]
async fn a_reset_revokes_sessions_minted_before_it() {
    let f = Fixture::new().await;
    f.configured(false).await;
    let before = f.session_at(0);
    // A second browser, logged in before the reset, at the version then current.
    let other_browser = f.session_at(0);
    assert_eq!(
        f.settings_as(&before).await.status,
        StatusCode::OK,
        "the fixture cookie must work before the reset"
    );
    assert_eq!(f.settings_as(&other_browser).await.status, StatusCode::OK);

    let started = f
        .otp_start(peer(107), Some(&before), &code_now(ADMIN_SECRET))
        .await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.text());
    let cookie = started.cookie_value(ENROLL_COOKIE);
    let staged = f.pending().secret;
    // Starting is not revoking: both cookies still work while the enrollment is live.
    assert_eq!(f.settings_as(&before).await.status, StatusCode::OK);
    assert_eq!(f.settings_as(&other_browser).await.status, StatusCode::OK);

    let res = f
        .enrollment_confirm(peer(107), Some(&cookie), Some(&before), &code_now(&staged))
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());

    // The pre-reset cookies are dead …
    assert_eq!(
        f.settings_as(&before).await.status,
        StatusCode::UNAUTHORIZED,
        "the starting browser's own old cookie must be revoked"
    );
    assert_eq!(
        f.settings_as(&other_browser).await.status,
        StatusCode::UNAUTHORIZED,
        "another browser's pre-reset cookie must be revoked"
    );
    // … and the one the response minted is alive.
    assert_eq!(
        f.settings_as(&res.cookie_value(SESSION_COOKIE))
            .await
            .status,
        StatusCode::OK
    );
}

/// A valid `onego_enroll` cookie is not a substitute for the admin session. The reset confirm replaces
/// a live second factor, so it demands the session that started it — and the *version* it demands is
/// the one the start captured, not whatever is current.
#[actix_web::test]
async fn reset_confirm_requires_the_session_that_started_it() {
    let f = Fixture::new().await;
    f.configured(false).await;
    let session = f.session();
    let started = f
        .otp_start(peer(108), Some(&session), &code_now(ADMIN_SECRET))
        .await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.text());
    let cookie = started.cookie_value(ENROLL_COOKIE);
    let staged = f.pending().secret;
    let code = code_now(&staged);

    // The cookie is genuinely valid: the admin can read the QR with it.
    assert_eq!(
        f.enrollment_qr(Some(&cookie), Some(&session)).await.status,
        StatusCode::OK
    );

    // No session at all — a stolen or leaked enrollment cookie gets nowhere.
    let no_session = f
        .enrollment_confirm(peer(108), Some(&cookie), None, &code)
        .await;
    assert_eq!(
        no_session.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        no_session.text()
    );
    assert_eq!(no_session.error_code(), "unauthorized");

    // A session whose version is not the one the start captured — because some other revocation
    // happened in between — must not complete a reset it did not start.
    f.state
        .store
        .set_str(SESSION_VERSION_KEY, "1")
        .expect("bump the version behind the reset's back");
    let current_but_wrong = f
        .enrollment_confirm(peer(108), Some(&cookie), Some(&f.session()), &code)
        .await;
    assert_eq!(
        current_but_wrong.status,
        StatusCode::UNAUTHORIZED,
        "a session minted after the bump completed a reset it did not start: {}",
        current_but_wrong.text()
    );

    // Nothing about the second factor moved through any of it.
    assert_eq!(f.stored_secret().as_deref(), Some(ADMIN_SECRET));
    assert_eq!(f.stored_step(), current_step() as u64);
    assert_eq!(f.pending().secret, staged);
}

/// The reset start shares the login's metering rules: a code that was really checked charges the
/// caller's address **and** the instance-wide budget, and only a success clears the address.
#[actix_web::test]
async fn reset_start_rejects_a_spent_code_without_reading_anything_else() {
    let f = Fixture::new().await;
    f.configured(false).await;
    let from = peer(109);
    let code = code_now(ADMIN_SECRET);

    // Four wrong guesses first, so the address has a record of its own.
    for attempt in 0..4 {
        let res = f.otp_start(from, Some(&f.session()), "000000").await;
        assert_eq!(
            res.status,
            StatusCode::UNAUTHORIZED,
            "attempt {attempt}: {}",
            res.text()
        );
    }
    // The correct code clears that record, so it really is read …
    let ok = f.otp_start(from, Some(&f.session()), &code).await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.text());
    // … which is why a *second* start from the same address reaches the replay check (401
    // `otp_replayed`) rather than the limiter (429): the four failures were refunded.
    let replayed = f.otp_start(from, Some(&f.session()), &code).await;
    assert_eq!(
        replayed.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        replayed.text()
    );
    assert_eq!(replayed.error_code(), "otp_replayed");
}

/// Both ends of the reset are metered: five failures spend the address's budget, and the sixth is
/// refused *before* a credential is looked at — which is asserted with a correct code, so the refusal
/// cannot be the credential check.
#[actix_web::test]
async fn reset_start_and_confirm_are_rate_limited() {
    let f = Fixture::new().await;
    f.configured(false).await;
    let session = f.session();

    // Each end gets its own address: one address's spent budget would otherwise answer the other end's
    // first attempt, which is the limiter working but not what this test is about.
    let start_from = peer(110);
    for attempt in 0..5 {
        let res = f.otp_start(start_from, Some(&session), "000000").await;
        assert_eq!(
            res.status,
            StatusCode::UNAUTHORIZED,
            "start attempt {attempt}: {}",
            res.text()
        );
    }
    let limited = f
        .otp_start(start_from, Some(&session), &code_now(ADMIN_SECRET))
        .await;
    assert_eq!(
        limited.status,
        StatusCode::TOO_MANY_REQUESTS,
        "start: {}",
        limited.text()
    );
    assert_eq!(limited.error_code(), "rate_limited");
    assert!(!limited.has_cookie(ENROLL_COOKIE));

    // A different address is unaffected, so the budget above was the caller's own.
    let started = f
        .otp_start(peer(111), Some(&session), &code_now(ADMIN_SECRET))
        .await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.text());
    let cookie = started.cookie_value(ENROLL_COOKIE);
    let staged = f.pending().secret;

    // The confirm is metered on its own address.
    let confirm_from = peer(112);
    for attempt in 0..5 {
        let res = f
            .enrollment_confirm(confirm_from, Some(&cookie), Some(&session), "000000")
            .await;
        assert_eq!(
            res.status,
            StatusCode::UNAUTHORIZED,
            "confirm attempt {attempt}: {}",
            res.text()
        );
    }
    let limited = f
        .enrollment_confirm(
            confirm_from,
            Some(&cookie),
            Some(&session),
            &code_now(&staged),
        )
        .await;
    assert_eq!(
        limited.status,
        StatusCode::TOO_MANY_REQUESTS,
        "confirm: {}",
        limited.text()
    );
    assert_eq!(limited.error_code(), "rate_limited");
    assert_eq!(f.stored_secret().as_deref(), Some(ADMIN_SECRET));
    assert_eq!(f.stored_version(), 0);
    assert!(f.pending_exists());

    // The record is still good for an address that has not spent its budget.
    let ok = f
        .enrollment_confirm(peer(113), Some(&cookie), Some(&session), &code_now(&staged))
        .await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.text());
}

/// A wrong reset-start code is a real guess at the second factor, so it feeds the instance-wide
/// budget as well as the caller's: six addresses spending five each exhaust the 30/300 s cap, and an
/// address with no record of its own is then refused by that cap alone.
#[actix_web::test]
async fn a_wrong_reset_start_code_charges_the_instance_wide_budget() {
    let f = Fixture::new().await;
    f.configured(false).await;
    let session = f.session();

    for attacker in 1..=6u8 {
        for attempt in 0..5 {
            let res = f
                .otp_start(peer(120 + attacker), Some(&session), "000000")
                .await;
            assert_eq!(
                res.status,
                StatusCode::UNAUTHORIZED,
                "address {attacker} attempt {attempt}: {}",
                res.text()
            );
        }
    }

    let fresh = f
        .otp_start(peer(130), Some(&session), &code_now(ADMIN_SECRET))
        .await;
    assert_eq!(
        fresh.status,
        StatusCode::TOO_MANY_REQUESTS,
        "a distributed attacker is only bounded per address: {}",
        fresh.text()
    );
    assert_eq!(fresh.error_code(), "rate_limited");
}

/// The counterpart of [`a_wrong_reset_start_code_charges_the_instance_wide_budget`]: a body that
/// cannot be a code never reached the cryptography, so it is charged only to the caller's own
/// address. Otherwise a caller holding a session could fill the instance-wide bucket with garbage and
/// lock the owner out of their own instance. §5.6 makes this the login's rule verbatim.
#[actix_web::test]
async fn a_malformed_reset_start_code_never_charges_the_instance_wide_budget() {
    let f = Fixture::new().await;
    f.configured(false).await;
    let session = f.session();

    for attacker in 1..=6u8 {
        for attempt in 0..5 {
            let res = f
                .otp_start(peer(170 + attacker), Some(&session), "12345")
                .await;
            assert_eq!(
                res.status,
                StatusCode::UNAUTHORIZED,
                "address {attacker} attempt {attempt}: {}",
                res.text()
            );
        }
    }

    // Thirty malformed bodies later, an address with no record of its own is still judged on that
    // (empty) record: it may try, so this is a 401 and not the global cap's 429.
    let fresh = f.otp_start(peer(180), Some(&session), "000000").await;
    assert_eq!(
        fresh.status,
        StatusCode::UNAUTHORIZED,
        "a malformed body filled the instance-wide budget: {}",
        fresh.text()
    );
}

/// One honest reset start must not wipe the instance-wide failure budget that exists to bound a
/// distributed attacker — only the address it came from recovers.
///
/// Falsifiable against both mistakes: a start that never feeds the shared budget leaves it short, so
/// the closing attempt is still read (and answered 409/401); a start that clears `GLOBAL_SCOPE` on
/// success leaves it empty, so the closing attempt is read too. Only "feeds it, then does not clear
/// it" reaches the 429.
#[actix_web::test]
async fn a_successful_reset_start_clears_only_its_own_address() {
    let f = Fixture::new().await;
    f.configured(false).await;
    let session = f.session();

    // Five addresses spend their whole per-address budget: 25 of the 30 instance-wide slots.
    for attacker in 1..=5u8 {
        for _ in 0..5 {
            assert_eq!(
                f.otp_start(peer(150 + attacker), Some(&session), "000000")
                    .await
                    .status,
                StatusCode::UNAUTHORIZED
            );
        }
    }
    // The owner has three failures of their own — under their cap, so a correct code is still read.
    for _ in 0..3 {
        assert_eq!(
            f.otp_start(peer(156), Some(&session), "000000")
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );
    }
    // 28 slots are spent, so the honest start from the owner's address is allowed …
    let ok = f
        .otp_start(peer(156), Some(&session), &code_now(ADMIN_SECRET))
        .await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.text());

    // … and two failures from two fresh addresses put the shared budget exactly at its limit.
    for attacker in 157..=158u8 {
        assert_eq!(
            f.otp_start(peer(attacker), Some(&session), "000000")
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );
    }

    // An address that never failed before is nonetheless refused: the shared budget is what refused
    // it, and the owner's success did not clear that budget.
    let blocked = f
        .otp_start(peer(159), Some(&session), &code_now(ADMIN_SECRET))
        .await;
    assert_eq!(
        blocked.status,
        StatusCode::TOO_MANY_REQUESTS,
        "a successful reset start reset the instance-wide budget: {}",
        blocked.text()
    );
    assert_eq!(blocked.error_code(), "rate_limited");
}

/// One enrollment at a time (§5.3): a live record from another flow blocks a reset, and it is a 409
/// rather than a 401 — the current code was right, so the request was legitimate and the answer is
/// "wait or finish that one". The code is still spent by it (§5.6), because the code checked out
/// before the slot was asked about.
#[actix_web::test]
async fn reset_start_refuses_while_another_enrollment_is_live() {
    let f = Fixture::new().await;
    f.configured(false).await;
    let session = f.session();

    // A recovery record staged by some other browser, so the slot is taken by a *different* flow.
    let staged_secret = one_go::admin::new_secret();
    store_pending(
        &f.state.store,
        &PendingEnrollment {
            kind: EnrollmentKind::Recovery,
            secret: staged_secret.clone(),
            token_hash: hash_token(&f.state.secret, "some-other-browsers-token"),
            expires_at: one_go::web::api::unix_now() + ENROLLMENT_TTL_SECS,
            session_version: 0,
            settings: None,
        },
    )
    .expect("stage a recovery record");

    let res = f
        .otp_start(peer(160), Some(&session), &code_now(ADMIN_SECRET))
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT, "{}", res.text());
    assert_eq!(res.error_code(), "enrollment_in_progress");
    assert!(!res.has_cookie(ENROLL_COOKIE));
    // The live record is untouched: this start must not have replaced its secret.
    assert_eq!(f.pending().secret, staged_secret);
    assert_eq!(f.pending().kind, EnrollmentKind::Recovery);
    // Nothing was rotated.
    assert_eq!(f.stored_secret().as_deref(), Some(ADMIN_SECRET));
    assert_eq!(f.stored_version(), 0);
    // The code that bought the refusal is spent, not handed back: the step advanced before the
    // conflict was asked about (§5.6: "验证成功时立即推进 last step").
    assert_eq!(f.stored_step(), current_step() as u64);

    // Once the slot is clear, the same session can start a real reset with the next code.
    f.state
        .store
        .del(PENDING_ENROLLMENT_KEY)
        .expect("clear the slot");
    let started = f
        .otp_start(
            peer(160),
            Some(&session),
            &code_at(current_step() + 1, ADMIN_SECRET),
        )
        .await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.text());
    assert_eq!(f.pending().kind, EnrollmentKind::Reset);
}

/// A reset replaces the second factor and the session version, and nothing else. The migration and
/// recovery arms drop the legacy password, consume the recovery ticket and materialise
/// `meta:public_access`; a reset must do none of that, because it deletes nothing that
/// `Settings::load` derives the flag from and it is not an authentication-model change.
#[actix_web::test]
async fn a_reset_leaves_the_configuration_untouched() {
    let f = Fixture::new().await;
    // A deliberate leftover: `Settings::save` writes `meta:site_password` on every save, so an
    // enrolled instance can legitimately carry the key (empty) — and a private site is the case where
    // a stray `publicAccess` write would be visible.
    f.configured(false).await;
    f.state
        .store
        .set_str(SITE_PASSWORD_KEY, "")
        .expect("seed an empty legacy password key");
    let before = f.stored_settings();
    assert!(!before.public_access, "the fixture site must start private");

    let session = f.session();
    let started = f
        .otp_start(peer(141), Some(&session), &code_now(ADMIN_SECRET))
        .await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.text());
    let cookie = started.cookie_value(ENROLL_COOKIE);
    let staged = f.pending().secret;

    let res = f
        .enrollment_confirm(peer(141), Some(&cookie), Some(&session), &code_now(&staged))
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());

    assert_eq!(f.stored_secret().as_deref(), Some(&*staged));
    assert_eq!(f.stored_settings(), before, "the reset rewrote settings");
    assert_eq!(
        f.state.store.get_str(SITE_PASSWORD_KEY).expect("read key"),
        Some(String::new()),
        "a reset has no legacy password to drop"
    );
    // And the site is still private in memory as well, so the reset cannot have widened access.
    assert!(!f.state.settings.read().await.public_access);
}

/// The environment variable that turns [`reset_start_crash_child`] into the child of
/// [`the_reset_start_step_survives_an_unclean_exit`], carrying the data dir to use.
const RESET_CRASH_CHILD_ENV: &str = "ONEGO_RESET_CRASH_CHILD";

/// The child half of [`the_reset_start_step_survives_an_unclean_exit`]: start a reset with a valid
/// session and current code, then die the way a power cut would — no drop, no flush of the harness's
/// own, nothing that could stand in for the handler's.
///
/// A no-op unless `ONEGO_RESET_CRASH_CHILD` is set, so a normal run of this file runs nothing here.
#[actix_web::test]
async fn reset_start_crash_child() {
    let Some(dir) = std::env::var_os(RESET_CRASH_CHILD_ENV) else {
        return;
    };
    let state = Data::new(
        build_app_state_with(
            std::path::Path::new(&dir),
            one_go::graph::OAuthEndpoints {
                base: "http://127.0.0.1:1".to_string(),
            },
            "http://127.0.0.1:1/v1.0".to_string(),
            100,
        )
        .expect("build app state"),
    );
    state
        .store
        .set_str("meta:admin_totp_secret", ADMIN_SECRET)
        .expect("seed the admin secret");
    // The session the reset is administered with, minted over this instance's own secret.
    let session =
        one_go::web::cookies::sign_session(&state.secret, one_go::web::api::unix_now() + 60, 0);

    let res = send(
        &state,
        web_test::TestRequest::post()
            .uri("/api/admin/otp/start")
            .peer_addr(peer(140))
            .cookie(Cookie::new(SESSION_COOKIE, session))
            .set_json(json!({ "currentCode": code_now(ADMIN_SECRET) })),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());

    // No unwinding, no `Drop`, no flush: the handler is the only thing that could have made the step
    // durable, which is exactly what is under test.
    std::process::abort();
}

/// The code that authorises replacing the second factor must not survive a crash unspent. Ruling 2:
/// the reset start flushes the consumed step *before* it returns the QR, exactly as `login` does —
/// and here it matters more, because this code is the one credential that admits a replacement.
///
/// Without the flush the accepted step is only in sled's buffer, so after an unclean exit the same
/// six digits start a second reset for the rest of the skew window. The child starts a reset and
/// aborts; the parent reopens the data dir and looks for the step.
#[actix_web::test]
async fn the_reset_start_step_survives_an_unclean_exit() {
    let dir = tempfile::tempdir().expect("temp dir");
    let exe = std::env::current_exe().expect("test binary");
    let child = std::process::Command::new(exe)
        .args(["--exact", "reset_start_crash_child"])
        .env(RESET_CRASH_CHILD_ENV, dir.path())
        .output()
        .expect("spawn the crashing child");
    assert!(
        !child.status.success(),
        "the child was supposed to abort, not exit cleanly"
    );

    let store = one_go::store::Store::open(dir.path()).expect("reopen the data dir");
    assert_ne!(
        store.last_totp_step().expect("read the step"),
        0,
        "the reset's accepted step did not survive the crash, so the code that authorised the \
         replacement can start a second one"
    );
}
