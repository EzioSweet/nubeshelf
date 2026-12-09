use actix_web::cookie::Cookie;
use actix_web::http::StatusCode;
use actix_web::web::Data;
use actix_web::{test, App};
use nubeshelf::store::Settings;
use nubeshelf::{build_app_state_with, AppState};
use serde_json::{json, Value};
use wiremock::matchers::{method, path as request_path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TENANT: &str = "contoso-tenant";
const TOKEN_PATH: &str = "/contoso-tenant/oauth2/v2.0/token";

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
    ///
    /// Every state endpoint is admin-only no matter what the switch says, so the fixture always drives
    /// these with an admin session attached (see `admin_request`).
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

    fn session(&self) -> String {
        let ver = self.state.store.session_version().expect("session version");
        nubeshelf::web::cookies::sign_session(
            &self.state.secret,
            nubeshelf::web::api::unix_now() + 60,
            ver,
        )
    }

    async fn mount_children(&self, dir: &str, body: Value) {
        Mock::given(method("GET"))
            .and(request_path(children_path(dir)))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&self.server)
            .await;
    }

    /// The raw transport, with no cookie of any kind: the anonymous matrix uses it.
    async fn send(&self, req: test::TestRequest) -> Res {
        send(&self.state, req).await
    }

    /// The same transport with the admin's session cookie attached, which is what every state
    /// endpoint now demands (spec §5.4: 进度始终要求管理员会话).
    async fn send_as_admin(&self, req: test::TestRequest) -> Res {
        self.send(req.cookie(Cookie::new("session", self.session())))
            .await
    }

    async fn get(&self, uri: &str) -> Res {
        self.send_as_admin(test::TestRequest::get().uri(uri)).await
    }

    async fn put_progress(&self, body: Value) -> Res {
        self.send_as_admin(test::TestRequest::put().uri("/api/progress").set_json(body))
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

    fn error_code(&self) -> String {
        self.json()["error"]["code"]
            .as_str()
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
    let body = test::read_body(resp).await.to_vec();
    Res { status, body }
}

fn children_path(dir: &str) -> String {
    if dir == "/" {
        "/v1.0/me/drive/root/children".to_string()
    } else {
        format!(
            "/v1.0/me/drive/root:{}:/children",
            nubeshelf::util::graph_escape(dir)
        )
    }
}

/// The `.password` existence probe for `dir`, i.e. what `Guard::locked_at` asks the drive.

fn media(id: &str, name: &str, facet: &str) -> Value {
    let mut value = json!({"id": id, "name": name, "file": {"mimeType": "video/mp4"}, "size": 10});
    value[facet] = json!({"height": 1});
    value
}

fn plain_file(id: &str, name: &str) -> Value {
    json!({"id": id, "name": name, "file": {"mimeType": "text/plain"}, "size": 10})
}

fn folder(id: &str, name: &str) -> Value {
    json!({"id": id, "name": name, "folder": {"childCount": 0}})
}

#[actix_web::test]
async fn progress_is_written_and_read_back() {
    let f = Fixture::new().await;
    f.authorized(true).await;

    let put = f
        .put_progress(json!({"itemId": "v1", "positionMs": 1_000, "durationMs": 5_000}))
        .await;
    assert_eq!(put.status, StatusCode::OK);

    // The listing is the only reader of a saved position (spec §7.3: the list carries `progress`);
    // there is no single-item read endpoint — see the note in README §9.
    let stored = f
        .state
        .store
        .get_progress("v1")
        .unwrap()
        .expect("progress stored");
    assert_eq!(stored.position_ms, 1_000);
    assert_eq!(stored.duration_ms, 5_000);
    assert!(stored.updated_at > 0, "stamped with the write time");
}

#[actix_web::test]
async fn playing_to_the_end_deletes_the_progress_record() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.put_progress(json!({"itemId": "v1", "positionMs": 1_000, "durationMs": 5_000}))
        .await;

    let finished = f
        .put_progress(json!({"itemId": "v1", "positionMs": 5_000, "durationMs": 5_000}))
        .await;
    assert_eq!(finished.status, StatusCode::OK);
    assert_eq!(finished.json(), json!({"ok": true}));

    assert_eq!(f.state.store.get_progress("v1").unwrap(), None);
}

#[actix_web::test]
async fn a_zero_length_media_keeps_its_progress_instead_of_being_treated_as_finished() {
    let f = Fixture::new().await;
    f.authorized(true).await;

    let res = f
        .put_progress(json!({"itemId": "live", "positionMs": 7, "durationMs": 0}))
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let stored = f
        .state
        .store
        .get_progress("live")
        .unwrap()
        .expect("progress stored");
    assert_eq!(stored.position_ms, 7);
    assert_eq!(stored.duration_ms, 0);
    assert!(stored.updated_at > 0, "stamped with the write time");
}

#[actix_web::test]
async fn progress_with_an_empty_item_id_is_400() {
    let f = Fixture::new().await;
    f.authorized(true).await;

    let put = f
        .put_progress(json!({"itemId": "", "positionMs": 1, "durationMs": 2}))
        .await;
    assert_eq!(put.status, StatusCode::BAD_REQUEST);
    assert_eq!(put.error_code(), "bad_request");
    assert!(f.state.store.scan_prefix("progress:").unwrap().is_empty());
}

#[actix_web::test]
async fn there_is_no_single_item_progress_read() {
    // Spec §6.4 lists `GET /api/progress`; it is deliberately not implemented (see README §9). The
    // listing carries `progress` for every media item, and a deep link has no item id to ask by, so the
    // endpoint had no caller — and an unexercised read path in a security-sensitive API is the worst of
    // the options. This pins that it stayed deleted: a re-added route would answer 200/404-with-a-message,
    // not the unknown-route envelope.
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.put_progress(json!({"itemId": "v1", "positionMs": 1, "durationMs": 2}))
        .await;

    let res = f.get("/api/progress?itemId=v1").await;

    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(res.error_code(), "not_found");
    assert!(
        res.json()["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("未找到接口"),
        "must be the unknown-route envelope, not a handler's own answer"
    );
    // The write half is still there, and the listing is still how a position is read.
    assert!(f.state.store.get_progress("v1").unwrap().is_some());
}

#[actix_web::test]
async fn a_listing_carries_progress_for_media_items_only() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_children(
        "/",
        json!({"value": [
            media("img", "p.png", "image"),
            media("vid", "v.mp4", "video"),
            media("aud", "s.mp3", "audio"),
            plain_file("txt", "a.txt"),
            folder("dir", "文件夹"),
        ]}),
    )
    .await;
    for (item_id, position, duration) in [
        ("img", 100, 1_000),
        ("vid", 2_000, 9_000),
        ("aud", 300, 900),
        ("txt", 1, 100),
    ] {
        f.put_progress(json!({"itemId": item_id, "positionMs": position, "durationMs": duration}))
            .await;
    }

    let body = f.get("/api/list?path=/").await.json();
    let by_id = |id: &str| -> Value {
        body["items"]
            .as_array()
            .expect("items")
            .iter()
            .find(|item| item["id"] == id)
            .cloned()
            .unwrap_or_else(|| panic!("item {id} missing"))
    };

    assert_eq!(
        by_id("img")["progress"],
        json!({"positionMs": 100, "durationMs": 1_000})
    );
    assert_eq!(
        by_id("vid")["progress"],
        json!({"positionMs": 2_000, "durationMs": 9_000})
    );
    assert_eq!(
        by_id("aud")["progress"],
        json!({"positionMs": 300, "durationMs": 900})
    );
    assert!(by_id("txt")["progress"].is_null());
    assert!(by_id("dir")["progress"].is_null());
}

#[actix_web::test]
async fn a_media_item_without_progress_reports_null() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_children("/", json!({"value": [media("vid", "v.mp4", "video")]}))
        .await;

    let body = f.get("/api/list?path=/").await.json();
    assert!(body["items"][0]["progress"].is_null());
}

#[actix_web::test]
async fn a_cached_listing_still_reports_fresh_progress() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_children("/", json!({"value": [media("vid", "v.mp4", "video")]}))
        .await;

    assert!(f.get("/api/list?path=/").await.json()["items"][0]["progress"].is_null());

    // The directory body is cached for 60 s, but progress is per-page state read from sled on every
    // request, so a position written after the listing was cached must still come through.
    f.put_progress(json!({"itemId": "vid", "positionMs": 500, "durationMs": 1_000}))
        .await;
    assert_eq!(
        f.get("/api/list?path=/").await.json()["items"][0]["progress"],
        json!({"positionMs": 500, "durationMs": 1_000})
    );

    // Watching to the end clears it, which the cached listing must reflect too.
    f.put_progress(json!({"itemId": "vid", "positionMs": 1_000, "durationMs": 1_000}))
        .await;
    assert!(f.get("/api/list?path=/").await.json()["items"][0]["progress"].is_null());
}

/// §6.8 classes progress as discardable state, so a torn row may not take `/api/list` down: the
/// affected item reports `progress: null` while the rest of the page still renders.
#[actix_web::test]
async fn a_corrupt_progress_row_degrades_the_listing_instead_of_failing_it() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    f.mount_children(
        "/",
        json!({"value": [media("bad", "broken.mp4", "video"), media("vid", "v.mp4", "video")]}),
    )
    .await;
    f.put_progress(json!({"itemId": "vid", "positionMs": 500, "durationMs": 1_000}))
        .await;
    // A row the store cannot decode, written directly as sled would hold it after a torn write.
    f.state
        .store
        .set_str("progress:bad", "{\"position_ms\":")
        .expect("seed corrupt row");

    let res = f.get("/api/list?path=/").await;
    assert_eq!(res.status, StatusCode::OK);
    let body = res.json();
    assert!(
        body["items"][0]["progress"].is_null(),
        "corrupt row reads as no progress"
    );
    assert_eq!(
        body["items"][1]["progress"],
        json!({"positionMs": 500, "durationMs": 1_000}),
        "the good row on the same page survives"
    );
}

/// Every private state endpoint is admin-only — with the public switch on *and* off. `publicAccess`
/// governs file reads only, because progress describes what the admin watched.
#[actix_web::test]
async fn every_state_endpoint_requires_an_admin_session() {
    for public_access in [true, false] {
        let f = Fixture::new().await;
        f.authorized(public_access).await;

        let requests = [(
            "PUT /api/progress",
            test::TestRequest::put()
                .uri("/api/progress")
                .set_json(json!({"itemId": "v1", "positionMs": 1, "durationMs": 2})),
        )];
        for (label, req) in requests {
            let res = f.send(req).await;
            assert_eq!(
                res.status,
                StatusCode::UNAUTHORIZED,
                "{label} should be unauthorized (publicAccess = {public_access})"
            );
            assert_eq!(res.error_code(), "unauthorized");
        }

        assert!(f.state.store.scan_prefix("progress:").unwrap().is_empty());

        // The admin's own session opens it.
        let session = f.session();
        let put = f
            .send(
                test::TestRequest::put()
                    .uri("/api/progress")
                    .cookie(Cookie::new("session", session.clone()))
                    .set_json(json!({"itemId": "v1", "positionMs": 1, "durationMs": 2})),
            )
            .await;
        assert_eq!(put.status, StatusCode::OK);
    }
}

/// An outdated session version is not an admin session: the state endpoints fail closed on it rather
/// than treating the cookie as "logged in".
#[actix_web::test]
async fn an_outdated_session_version_is_refused_by_every_state_endpoint() {
    let f = Fixture::new().await;
    f.authorized(true).await;
    let session = f.session();
    f.state
        .store
        .set_str("meta:admin_session_version", "1")
        .expect("bump the version");

    for (label, req) in [(
        "PUT /api/progress",
        test::TestRequest::put()
            .uri("/api/progress")
            .set_json(json!({"itemId": "v1", "positionMs": 1, "durationMs": 2})),
    )] {
        let res = f
            .send(req.cookie(Cookie::new("session", session.clone())))
            .await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{label}");
    }
}
