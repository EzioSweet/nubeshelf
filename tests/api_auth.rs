use actix_web::cookie::{Cookie, SameSite, time};
use actix_web::http::StatusCode;
use actix_web::http::header::{self, HeaderMap};
use actix_web::web::Data;
use actix_web::{App, test};
use nubeshelf::store::{Settings, StreamMode};
use nubeshelf::{AppState, build_app_state_with};
use serde_json::{Value, json};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use url::Url;
use wiremock::matchers::{body_string_contains, method, path as request_path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TENANT: &str = "contoso-tenant";
const CLIENT_ID: &str = "client-id-123";
const CLIENT_SECRET: &str = "client-secret-456";
/// A fixed, valid Base32 TOTP secret, so the login tests can derive their codes.
const ADMIN_SECRET: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
const TOKEN_PATH: &str = "/contoso-tenant/oauth2/v2.0/token";
const REFRESH_TOKEN_KEY: &str = "meta:refresh_token";
const SESSION_COOKIE: &str = "session";
const STATE_COOKIE: &str = "oauth_state";
const START: &str = "/api/auth/start";
const CALLBACK: &str = "/api/auth/callback";
/// A callback address registered in Azure, deliberately not the one the request would derive.
const CONFIGURED_REDIRECT: &str = "https://drive.example/api/auth/callback";

/// The code a correct authenticator shows during `step`.
fn code_at(step: i64) -> String {
    nubeshelf::admin::totp_for_secret(ADMIN_SECRET)
        .expect("the fixture secret is usable")
        .generate((step * 30) as u64)
        .to_string()
}

fn current_step() -> i64 {
    nubeshelf::web::api::unix_now().max(0) / 30
}

/// The code a correct authenticator shows right now.
fn code_now() -> String {
    code_at(current_step())
}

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
        Self {
            state: Data::new(state),
            server,
            _dir: dir,
        }
    }

    /// Seeds a configured instance: Azure credentials, an admin TOTP secret and an optional explicit
    /// `redirect_uri` (empty means "derive it from the request").
    ///
    /// The mechanics of `POST /api/login` are covered in `tests/api_admin.rs`; this fixture mints the
    /// admin session directly so each OAuth test says what it is about.
    async fn configured(&self, redirect_uri: &str) {
        let settings = Settings {
            site_title: "我的网盘".to_string(),
            site_logo: "/logo.png".to_string(),
            tenant: TENANT.to_string(),
            client_id: CLIENT_ID.to_string(),
            client_secret: CLIENT_SECRET.to_string(),
            redirect_uri: redirect_uri.to_string(),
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

    fn session(&self) -> String {
        let ver = self.state.store.session_version().expect("session version");
        nubeshelf::web::cookies::sign_session(
            &self.state.secret,
            nubeshelf::web::api::unix_now() + 60,
            ver,
        )
    }

    fn seed_refresh_token(&self) {
        self.state
            .store
            .set_str(REFRESH_TOKEN_KEY, "rt1")
            .expect("seed refresh token");
    }

    fn stored_refresh_token(&self) -> Option<String> {
        self.state
            .store
            .get_str(REFRESH_TOKEN_KEY)
            .expect("read key")
    }

    fn stored_settings(&self) -> Settings {
        Settings::load(&self.state.store).expect("reload settings")
    }

    /// `/api/auth/start` as the admin — the only caller the route accepts (spec §5.4).
    async fn start(&self, req: test::TestRequest) -> Res {
        self.start_as(req.cookie(Cookie::new(SESSION_COOKIE, self.session())))
            .await
    }

    /// The same request with no session at all, which is what the gate tests send.
    async fn start_as(&self, req: test::TestRequest) -> Res {
        send(&self.state, req).await
    }

    async fn callback(&self, state: &str, cookie: Option<&str>) -> Res {
        self.callback_req(
            state,
            cookie,
            test::TestRequest::get().uri(&format!("{CALLBACK}?code=the-code&state={state}")),
        )
        .await
    }

    /// Sends the callback through an already-built request, so it can carry the same host/proto
    /// context `/api/auth/start` saw. The admin session is always attached: the route demands one.
    async fn callback_req(&self, state: &str, cookie: Option<&str>, req: test::TestRequest) -> Res {
        self.callback_as(
            state,
            cookie,
            req.cookie(Cookie::new(SESSION_COOKIE, self.session())),
        )
        .await
    }

    /// The callback exactly as the transport delivers it: only the cookies the caller names.
    async fn callback_as(&self, state: &str, cookie: Option<&str>, req: test::TestRequest) -> Res {
        let req = req.uri(&format!("{CALLBACK}?code=the-code&state={state}"));
        let req = match cookie {
            Some(cookie) => req.cookie(Cookie::new(STATE_COOKIE, cookie.to_string())),
            None => req,
        };
        send(&self.state, req).await
    }

    async fn get_settings(&self, session: Option<&str>) -> Res {
        send(
            &self.state,
            with_session(test::TestRequest::get().uri(SETTINGS), session),
        )
        .await
    }

    async fn put_settings(&self, session: Option<&str>, body: Value) -> Res {
        let req = test::TestRequest::put().uri(SETTINGS).set_json(body);
        send(&self.state, with_session(req, session)).await
    }

    /// An admin login with `code`, from `from`.
    ///
    /// Every login in this file comes from a distinct directly-connected address, so one test's
    /// failure budget is never another's.
    async fn login_as(&self, from: SocketAddr, code: &str) -> Res {
        send(
            &self.state,
            test::TestRequest::post()
                .uri("/api/login")
                .peer_addr(from)
                .set_json(json!({ "code": code })),
        )
        .await
    }

    async fn setup(&self, session: Option<&str>, body: Value) -> Res {
        let req = test::TestRequest::post().uri("/api/setup").set_json(body);
        send(&self.state, with_session(req, session)).await
    }

    /// Fails the test if the token endpoint is reached at all.
    async fn forbid_token_endpoint(&self) {
        Mock::given(method("POST"))
            .and(request_path(TOKEN_PATH))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&self.server)
            .await;
    }
}

const SETTINGS: &str = "/api/settings";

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

    fn cookie_value(&self, name: &str) -> String {
        self.cookie(name)
            .expect("cookie present")
            .value()
            .to_string()
    }

    fn location(&self) -> String {
        self.headers
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string()
    }

    fn authorize_url(&self) -> Url {
        Url::parse(&self.location()).expect("Location is a URL")
    }
}

fn query_param(url: &Url, key: &str) -> String {
    url.query_pairs()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
        .unwrap_or_default()
}

fn with_session(req: test::TestRequest, session: Option<&str>) -> test::TestRequest {
    match session {
        Some(session) => req.cookie(Cookie::new(SESSION_COOKIE, session.to_string())),
        None => req,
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
    let cookies = headers
        .get_all(header::SET_COOKIE)
        .filter_map(|value| value.to_str().ok())
        .filter_map(|value| Cookie::parse(value.to_string()).ok())
        .collect();
    let body = test::read_body(resp).await.to_vec();
    Res {
        status,
        headers,
        cookies,
        body,
    }
}

/// A distinct directly-connected peer per use, so one test's failure budget is never another's.
fn peer(n: u8) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, n)), 4321)
}

/// The request context the callback must see for a derived redirect_uri to match `/api/auth/start`.
fn behind_a_tls_proxy(req: test::TestRequest) -> test::TestRequest {
    req.insert_header(("Host", "drive.example"))
        .insert_header(("x-forwarded-proto", "https"))
}

#[actix_web::test]
async fn start_requires_an_admin_session() {
    let f = Fixture::new().await;
    f.configured("").await;

    // Considering the "passwordless" case too: no instance state opens this route to a visitor — the
    // session is the only thing that does (spec §5.4: `GET /api/auth/start` 要求管理员会话).
    let anonymous = f.start_as(test::TestRequest::get().uri(START)).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    assert_eq!(anonymous.error_code(), "unauthorized");
    assert!(anonymous.location().is_empty());
    assert!(anonymous.cookie(STATE_COOKIE).is_none());

    let session = f.session();
    let allowed = f
        .start_as(with_session(
            test::TestRequest::get().uri(START),
            Some(&session),
        ))
        .await;
    assert_eq!(allowed.status, StatusCode::FOUND);
    assert_eq!(allowed.cookie_value(STATE_COOKIE).len(), 64);
}

#[actix_web::test]
async fn start_redirects_to_the_authorize_page_with_a_matching_state_cookie() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;

    let res = f.start(test::TestRequest::get().uri(START)).await;
    assert_eq!(res.status, StatusCode::FOUND);

    let url = res.authorize_url();
    assert!(url.path().contains(TENANT), "authorize url: {url}");
    assert_eq!(query_param(&url, "client_id"), CLIENT_ID);
    assert_eq!(query_param(&url, "response_type"), "code");
    assert_eq!(query_param(&url, "redirect_uri"), CONFIGURED_REDIRECT);
    assert_eq!(query_param(&url, "scope"), "Files.Read offline_access");

    let state = query_param(&url, "state");
    assert_eq!(state.len(), 64, "state was {state:?}");
    assert!(state.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(res.cookie_value(STATE_COOKIE), state);

    let cookie = res.cookie(STATE_COOKIE).expect("oauth_state cookie");
    assert_eq!(cookie.http_only(), Some(true));
    assert_eq!(cookie.same_site(), Some(SameSite::Lax));
    assert_eq!(cookie.path(), Some("/"));
    assert_eq!(cookie.max_age(), Some(time::Duration::minutes(10)));
}

#[actix_web::test]
async fn two_starts_issue_different_states() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;

    let first = f.start(test::TestRequest::get().uri(START)).await;
    let second = f.start(test::TestRequest::get().uri(START)).await;
    assert_ne!(
        query_param(&first.authorize_url(), "state"),
        query_param(&second.authorize_url(), "state")
    );
}

#[actix_web::test]
async fn the_redirect_uri_is_derived_from_the_host_and_the_forwarded_proto() {
    let f = Fixture::new().await;
    f.configured("").await;

    let https = f
        .start(behind_a_tls_proxy(test::TestRequest::get().uri(START)))
        .await;
    assert_eq!(
        query_param(&https.authorize_url(), "redirect_uri"),
        "https://drive.example/api/auth/callback"
    );

    let plain = f
        .start(
            test::TestRequest::get()
                .uri(START)
                .insert_header(("Host", "localhost:8080")),
        )
        .await;
    assert_eq!(
        query_param(&plain.authorize_url(), "redirect_uri"),
        "http://localhost:8080/api/auth/callback"
    );

    let hostless = f.start(test::TestRequest::get().uri(START)).await;
    assert_eq!(
        query_param(&hostless.authorize_url(), "redirect_uri"),
        "http://localhost/api/auth/callback"
    );
}

#[actix_web::test]
async fn a_configured_redirect_uri_wins_over_the_request_origin() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;

    let res = f
        .start(
            test::TestRequest::get()
                .uri(START)
                .insert_header(("Host", "other.example")),
        )
        .await;
    assert_eq!(
        query_param(&res.authorize_url(), "redirect_uri"),
        CONFIGURED_REDIRECT
    );
}

#[actix_web::test]
async fn callback_without_a_state_cookie_is_400() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;
    f.forbid_token_endpoint().await;

    let res = f.callback("deadbeef", None).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.error_code(), "bad_request");
    assert!(f.stored_refresh_token().is_none());
}

#[actix_web::test]
async fn callback_with_a_mismatched_state_is_400() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;
    f.forbid_token_endpoint().await;

    let res = f.callback("deadbeef", Some("feedface")).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.error_code(), "bad_request");

    // A state prefix of the cookie value must not pass either.
    let start = f.start(test::TestRequest::get().uri(START)).await;
    let state = query_param(&start.authorize_url(), "state");
    let prefix = &state[..state.len() - 1];
    let res = f.callback(prefix, Some(&state)).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);

    // The empty cookie the browser sends after a cleared state must not satisfy an empty query.
    let res = f.callback("", Some("")).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert!(f.stored_refresh_token().is_none());
}

#[actix_web::test]
async fn callback_exchanges_the_code_and_clears_the_state_cookie() {
    let f = Fixture::new().await;
    f.configured("").await;

    let start = f
        .start(behind_a_tls_proxy(test::TestRequest::get().uri(START)))
        .await;
    let url = start.authorize_url();
    let state = query_param(&url, "state");
    let redirect_uri = query_param(&url, "redirect_uri");
    assert_eq!(redirect_uri, "https://drive.example/api/auth/callback");

    Mock::given(method("POST"))
        .and(request_path(TOKEN_PATH))
        .and(body_string_contains("grant_type=authorization_code"))
        .and(body_string_contains("code=the-code"))
        .and(body_string_contains(
            "redirect_uri=https%3A%2F%2Fdrive.example%2Fapi%2Fauth%2Fcallback",
        ))
        .and(body_string_contains("client_id=client-id-123"))
        .and(body_string_contains("client_secret=client-secret-456"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "at",
            "refresh_token": "rt1",
            "expires_in": 3600,
        })))
        .expect(1)
        .mount(&f.server)
        .await;

    let res = f
        .callback_req(
            &state,
            Some(&state),
            behind_a_tls_proxy(test::TestRequest::get()),
        )
        .await;
    assert_eq!(res.status, StatusCode::FOUND);
    assert_eq!(res.location(), "/");
    let cleared = res.cookie(STATE_COOKIE).expect("cleared state cookie");
    assert_eq!(cleared.value(), "");
    assert_eq!(cleared.max_age().map(|age| age.whole_seconds()), Some(0));
    assert_eq!(f.stored_refresh_token().as_deref(), Some("rt1"));
}

#[actix_web::test]
async fn a_callback_that_microsoft_rejects_is_502() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;

    for status in [400, 500] {
        Mock::given(method("POST"))
            .and(request_path(TOKEN_PATH))
            .respond_with(ResponseTemplate::new(status))
            .expect(1)
            .mount(&f.server)
            .await;

        let res = f.callback("abc123", Some("abc123")).await;
        assert_eq!(
            res.status,
            StatusCode::BAD_GATEWAY,
            "token endpoint answered {status}"
        );
        assert_eq!(res.error_code(), "upstream");
        assert!(f.stored_refresh_token().is_none());
        f.server.reset().await;
    }
}

#[actix_web::test]
async fn a_callback_on_an_unconfigured_instance_is_502() {
    let f = Fixture::new().await;
    f.forbid_token_endpoint().await;

    let res = f.callback("abc123", Some("abc123")).await;
    assert_eq!(res.status, StatusCode::BAD_GATEWAY);
    assert_eq!(res.error_code(), "upstream");
    assert!(res.cookie(STATE_COOKIE).is_none());
    assert!(f.stored_refresh_token().is_none());
}

#[actix_web::test]
async fn settings_get_never_returns_the_client_secret() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;

    let session = f.session();
    let res = f.get_settings(Some(&session)).await;
    assert_eq!(res.status, StatusCode::OK);

    let body = res.text();
    assert!(!body.contains(CLIENT_SECRET), "body: {body}");
    assert!(!body.contains("clientSecret"), "body: {body}");
    assert!(!body.contains(ADMIN_SECRET), "body: {body}");
    assert!(!body.contains("sitePassword"), "body: {body}");

    let json = res.json();
    assert_eq!(json["siteTitle"], "我的网盘");
    assert_eq!(json["siteLogo"], "/logo.png");
    assert_eq!(json["publicAccess"], true);
    assert_eq!(json["streamMode"], "redirect");
    assert_eq!(json["tenant"], TENANT);
    assert_eq!(json["clientId"], CLIENT_ID);
    assert_eq!(json["hasClientSecret"], true);
    assert_eq!(json["redirectUri"], CONFIGURED_REDIRECT);
    assert_eq!(json["rootPath"], "/");
    assert_eq!(json["protectedFolders"], json!([]));
    assert_eq!(json["hasFolderPassword"], false);

    let mut keys: Vec<&str> = json
        .as_object()
        .expect("settings object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "clientId",
            "hasClientSecret",
            "hasFolderPassword",
            "protectedFolders",
            "publicAccess",
            "redirectUri",
            "rootPath",
            "siteLogo",
            "siteTitle",
            "streamMode",
            "tenant",
        ]
    );
}

/// Settings are admin-only, and no instance state ("no password", "no clientId") widens that: the
/// anonymous-writable branch that used to exist here is exactly the takeover spec §5.4 removes.
#[actix_web::test]
async fn settings_always_require_an_admin_session() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;

    let anonymous = f.get_settings(None).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    assert_eq!(anonymous.error_code(), "unauthorized");

    let forbidden = f
        .put_settings(None, json!({ "siteTitle": "hijacked" }))
        .await;
    assert_eq!(forbidden.status, StatusCode::UNAUTHORIZED);
    assert_eq!(forbidden.error_code(), "unauthorized");
    assert_eq!(f.stored_settings().site_title, "我的网盘");

    // A virgin instance is not an exception either: setup is the only first-run write path, and it
    // commits nothing until a code is confirmed.
    let virgin = Fixture::new().await;
    let forbidden = virgin
        .put_settings(
            None,
            json!({ "clientId": "attacker-id", "siteTitle": "劫持" }),
        )
        .await;
    assert_eq!(forbidden.status, StatusCode::UNAUTHORIZED);
    assert_eq!(forbidden.error_code(), "unauthorized");
    assert_eq!(virgin.stored_settings().client_id, "");
    assert_eq!(virgin.stored_settings().site_title, "我的网盘");
}

#[actix_web::test]
async fn settings_put_with_an_empty_or_omitted_secret_keeps_the_stored_one() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;
    f.seed_refresh_token();

    let session = f.session();
    let res = f
        .put_settings(
            Some(&session),
            json!({ "siteTitle": "新标题", "clientSecret": "" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(!res.text().contains(CLIENT_SECRET));
    assert_eq!(res.json()["siteTitle"], "新标题");
    assert_eq!(res.json()["hasClientSecret"], true);

    let stored = f.stored_settings();
    assert_eq!(stored.client_secret, CLIENT_SECRET);
    assert_eq!(stored.site_title, "新标题");
    assert_eq!(stored.client_id, CLIENT_ID);
    assert_eq!(f.stored_refresh_token().as_deref(), Some("rt1"));

    // Omitting the secret entirely is the same as sending an empty one.
    let res = f
        .put_settings(Some(&session), json!({ "siteLogo": "/new.png" }))
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(f.stored_settings().client_secret, CLIENT_SECRET);
    assert_eq!(f.stored_settings().site_logo, "/new.png");
    assert_eq!(f.stored_settings().site_title, "新标题");
    assert_eq!(f.stored_refresh_token().as_deref(), Some("rt1"));

    // Settings stayed private throughout.
    let anonymous = f.get_settings(None).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
}

#[actix_web::test]
async fn settings_put_keeps_every_omitted_field() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;
    f.seed_refresh_token();
    let before = f.stored_settings();

    let session = f.session();
    let res = f
        .put_settings(Some(&session), json!({ "siteTitle": "另一个标题" }))
        .await;
    assert_eq!(res.status, StatusCode::OK);

    let after = f.stored_settings();
    let expected = Settings {
        site_title: "另一个标题".to_string(),
        ..before.clone()
    };
    assert_eq!(after, expected);
    assert_eq!(f.stored_refresh_token().as_deref(), Some("rt1"));
    assert!(matches!(after.stream_mode, StreamMode::Redirect));
}

#[actix_web::test]
async fn a_settings_write_is_serialised_against_a_concurrent_writer() {
    let f = Fixture::new().await;
    f.configured("").await;

    // Take the write lock the handler is supposed to hold for its whole mutation. While it is held
    // elsewhere, a `PUT /api/settings` must not run its write phase — that is what stops two
    // concurrent PUTs from each computing `credentials_changed` from a snapshot the other already
    // changed (sled has no transaction across the eight `meta:*` keys).
    let guard = f.state.settings_write.lock().await;
    let put = send(
        &f.state,
        with_session(
            test::TestRequest::put()
                .uri(SETTINGS)
                .set_json(json!({ "siteTitle": "另一个标题" })),
            Some(&f.session()),
        ),
    );
    futures_util::pin_mut!(put);

    // Driven for a moment: with the lock held elsewhere the handler must still be waiting.
    let stalled = tokio::time::timeout(std::time::Duration::from_millis(300), &mut put).await;
    assert!(
        stalled.is_err(),
        "the write completed while another writer held the lock"
    );

    // Released, the same in-flight write goes through.
    drop(guard);
    let res = tokio::time::timeout(std::time::Duration::from_secs(5), put)
        .await
        .expect("the write completes once the lock is free");
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(f.stored_settings().site_title, "另一个标题");
}

#[actix_web::test]
async fn settings_put_with_a_new_secret_replaces_it_and_forces_reauthorization() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;
    f.seed_refresh_token();

    let session = f.session();
    let res = f
        .put_settings(Some(&session), json!({ "clientSecret": "rotated-secret" }))
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(!res.text().contains("rotated-secret"));
    assert_eq!(res.json()["hasClientSecret"], true);

    assert_eq!(f.stored_settings().client_secret, "rotated-secret");
    assert_eq!(
        f.state
            .store
            .get_str("meta:azure_client_secret")
            .unwrap()
            .as_deref(),
        Some("rotated-secret")
    );
    assert_eq!(f.stored_refresh_token(), None);
}

#[actix_web::test]
async fn settings_put_changing_only_the_title_keeps_the_refresh_token() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;
    f.seed_refresh_token();

    let session = f.session();
    for body in [
        json!({ "siteTitle": "我的新网盘" }),
        json!({ "siteLogo": "/other.png" }),
        json!({ "streamMode": "proxy" }),
        json!({ "publicAccess": false }),
    ] {
        let res = f.put_settings(Some(&session), body.clone()).await;
        assert_eq!(res.status, StatusCode::OK, "body: {body}");
        assert_eq!(
            f.stored_refresh_token().as_deref(),
            Some("rt1"),
            "body: {body}"
        );
    }
}

#[actix_web::test]
async fn put_settings_root_path_normalizes_persists_and_keeps_the_token() {
    let fx = Fixture::new().await;
    fx.configured("").await;
    fx.seed_refresh_token();
    let session = fx.session();
    let res = fx
        .put_settings(Some(&session), json!({ "rootPath": " /Photos/2024/ " }))
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["rootPath"], "/photos/2024");
    assert_eq!(fx.stored_settings().root_path, "/photos/2024");
    // 改根不是凭据变更：授权不掉
    assert_eq!(fx.stored_refresh_token().as_deref(), Some("rt1"));
    // 清空 = 改回全盘
    let res = fx
        .put_settings(Some(&session), json!({ "rootPath": "" }))
        .await;
    assert_eq!(res.json()["rootPath"], "/");
    assert_eq!(fx.stored_settings().root_path, "/");
}

#[actix_web::test]
async fn put_settings_rejects_an_invalid_root_path_without_writing_anything() {
    let fx = Fixture::new().await;
    fx.configured("").await;
    let before = fx.stored_settings();
    let res = fx
        .put_settings(
            Some(&fx.session()),
            json!({ "siteTitle": "不应写入", "rootPath": "/a/../b" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.error_code(), "bad_request");
    assert!(
        res.json()["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .starts_with("根文件夹路径无效："),
        "message should name the root path: {}",
        res.text()
    );
    assert_eq!(fx.stored_settings().site_title, before.site_title);
    assert_eq!(fx.stored_settings().root_path, before.root_path);
}

/// The site password is gone from the wire: a body that still sends one is simply not a field any
/// more, and it must not be able to set anything (least of all a credential nobody reads).
#[actix_web::test]
async fn a_legacy_site_password_field_is_ignored() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;
    let before = f.stored_settings();

    let session = f.session();
    let res = f
        .put_settings(Some(&session), json!({ "sitePassword": "new-pw" }))
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(f.stored_settings().site_password, "");
    assert_eq!(f.stored_settings().site_title, before.site_title);

    // And the login no longer reads a password at all: it wants a six-digit code.
    let res = f.login_as(peer(2), "new-pw").await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert_eq!(res.error_code(), "unauthorized");
}

#[actix_web::test]
async fn settings_put_with_an_invalid_stream_mode_is_400() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;

    let session = f.session();
    let res = f
        .put_settings(
            Some(&session),
            json!({ "streamMode": "hls", "siteTitle": "不应写入" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.error_code(), "bad_request");

    let stored = f.stored_settings();
    assert!(matches!(stored.stream_mode, StreamMode::Redirect));
    assert_eq!(stored.site_title, "我的网盘");
}

#[actix_web::test]
async fn settings_put_with_an_empty_client_id_is_400() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;

    let session = f.session();
    let res = f
        .put_settings(Some(&session), json!({ "clientId": "  " }))
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.error_code(), "bad_request");
    assert_eq!(f.stored_settings().client_id, CLIENT_ID);
}

#[actix_web::test]
async fn settings_put_with_an_empty_tenant_keeps_the_current_one() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;
    f.seed_refresh_token();

    let session = f.session();
    let res = f
        .put_settings(Some(&session), json!({ "tenant": "" }))
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["tenant"], TENANT);
    assert_eq!(f.stored_settings().tenant, TENANT);
    assert_eq!(f.stored_refresh_token().as_deref(), Some("rt1"));
}

#[actix_web::test]
async fn settings_put_with_an_empty_redirect_uri_switches_back_to_the_derived_one() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;

    let session = f.session();
    let res = f
        .put_settings(Some(&session), json!({ "redirectUri": "" }))
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["redirectUri"], "");
    assert_eq!(f.stored_settings().redirect_uri, "");

    // The next start derives the callback address from the request instead.
    let start = f
        .start(behind_a_tls_proxy(with_session(
            test::TestRequest::get().uri(START),
            Some(&session),
        )))
        .await;
    assert_eq!(
        query_param(&start.authorize_url(), "redirect_uri"),
        "https://drive.example/api/auth/callback"
    );
}

#[actix_web::test]
async fn settings_put_is_reflected_by_the_next_get() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;
    f.seed_refresh_token();

    let session = f.session();
    let body = json!({
        "siteTitle": "云端",
        "siteLogo": "/cloud.png",
        "streamMode": "proxy",
        "tenant": "consumers",
        "clientId": "client-id-456",
        "redirectUri": "https://other.example/cb",
    });
    let put = f.put_settings(Some(&session), body.clone()).await;
    assert_eq!(put.status, StatusCode::OK);

    let get = f.get_settings(Some(&session)).await;
    assert_eq!(get.status, StatusCode::OK);
    let json = get.json();
    for key in [
        "siteTitle",
        "siteLogo",
        "streamMode",
        "tenant",
        "clientId",
        "redirectUri",
    ] {
        assert_eq!(json[key], body[key], "field {key}");
    }
    assert_eq!(json["hasClientSecret"], true);
    assert_eq!(json["publicAccess"], true);

    // The Azure credentials changed, so the stored authorization no longer applies.
    assert_eq!(f.stored_refresh_token(), None);
    assert_eq!(f.stored_settings().tenant, "consumers");
    assert_eq!(f.stored_settings().client_id, "client-id-456");
}

#[actix_web::test]
async fn a_credential_change_leaves_no_stale_refresh_token_beside_the_new_credentials() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;
    f.seed_refresh_token();

    let session = f.session();
    let res = f
        .put_settings(
            Some(&session),
            json!({ "clientId": "client-id-456", "redirectUri": "https://other.example/cb" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);

    // Whatever order the two writes happen in, the caller must never be left with one half applied:
    // sled, the in-memory RwLock and the refresh token all have to agree afterwards.
    let stored = f.stored_settings();
    let memory = f.state.settings.read().await.clone();
    assert_eq!(memory, stored);
    assert_eq!(stored.client_id, "client-id-456");
    assert_eq!(stored.redirect_uri, "https://other.example/cb");
    assert_eq!(f.stored_refresh_token(), None);

    // The token manager was told too, so the next authorization uses the new registration.
    let start = f
        .start(with_session(
            behind_a_tls_proxy(test::TestRequest::get().uri(START)),
            Some(&session),
        ))
        .await;
    let url = start.authorize_url();
    assert_eq!(query_param(&url, "client_id"), "client-id-456");
    assert_eq!(
        query_param(&url, "redirect_uri"),
        "https://other.example/cb"
    );

    // A second credential change deletes an already-absent token; that is harmless and the instance
    // still ends up consistent.
    let res = f
        .put_settings(Some(&session), json!({ "clientId": "client-id-789" }))
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(f.stored_settings().client_id, "client-id-789");
    assert_eq!(f.state.settings.read().await.client_id, "client-id-789");
    assert_eq!(f.stored_refresh_token(), None);
}

#[actix_web::test]
async fn settings_put_with_an_unusable_redirect_uri_is_400() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;
    let before = f.stored_settings();

    let session = f.session();
    // Only an absolute https URL or an HTTP loopback URL can come back from Microsoft's consent page;
    // a relative path, a non-URL or a public plain-http address would first break `/api/auth/start` and
    // then the callback.
    for bad in [
        "not a url",
        "/api/auth/callback",
        "drive.example/cb",
        "http://drive.example/cb",
        "ftp://drive.example/cb",
    ] {
        let res = f
            .put_settings(
                Some(&session),
                json!({ "redirectUri": bad, "siteTitle": "不应写入" }),
            )
            .await;
        assert_eq!(res.status, StatusCode::BAD_REQUEST, "redirectUri: {bad}");
        assert_eq!(res.error_code(), "bad_request", "redirectUri: {bad}");
        assert!(
            res.json()["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains("redirectUri"),
            "message should name the field: {}",
            res.text()
        );
        assert_eq!(f.stored_settings(), before, "redirectUri: {bad}");
    }
}

#[actix_web::test]
async fn settings_put_with_a_valid_redirect_uri_persists_it() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;

    let session = f.session();
    for redirect in [
        "https://contoso.example/cb?x=1",
        "http://localhost:8080/api/auth/callback",
        "http://127.0.0.1:3000/cb",
    ] {
        let res = f
            .put_settings(Some(&session), json!({ "redirectUri": redirect }))
            .await;
        assert_eq!(res.status, StatusCode::OK, "redirectUri: {redirect}");
        assert_eq!(res.json()["redirectUri"], redirect);
        assert_eq!(f.stored_settings().redirect_uri, redirect);
    }
}

/// `/api/setup` is a first-run route: once a `clientId` exists it is closed, and no credential opens
/// it again. Reconfiguration goes through `PUT /api/settings`.
///
/// Before enrollment, a session cookie reopened the wizard on a configured instance. That door is shut
/// on purpose: the wizard's fields are the Azure credentials, and "configured" is now established by a
/// confirmed TOTP enrollment rather than by a form submission, so a re-submission could only be an
/// attempt to take the instance over.
#[actix_web::test]
async fn setup_stays_closed_on_a_configured_instance_even_with_a_session() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;
    let before = f.stored_settings();

    let anonymous = f
        .setup(
            None,
            json!({
                "tenant": TENANT,
                "clientId": "attacker-client-id",
                "clientSecret": "attacker-secret",
            }),
        )
        .await;
    assert_eq!(anonymous.status, StatusCode::FORBIDDEN);
    assert_eq!(anonymous.error_code(), "unauthorized");
    assert_eq!(f.stored_settings(), before);

    // A valid session no longer helps: the route is closed, not merely gated.
    let session = f.session();
    let res = f
        .setup(
            Some(&session),
            json!({
                "tenant": TENANT,
                "clientId": "client-id-456",
                "clientSecret": "client-secret-789",
            }),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(f.stored_settings().client_id, CLIENT_ID);
}

#[actix_web::test]
async fn settings_put_succeeds_with_an_admin_session() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;

    let session = f.session();
    let res = f
        .put_settings(Some(&session), json!({ "siteTitle": "已登录" }))
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(f.stored_settings().site_title, "已登录");
}

/// A corrupt `meta:admin_session_version` fails closed in both directions over HTTP.
///
/// Defaulting the unreadable version to `0` would let any unexpired `ver: 0` cookie back in and mint
/// new ones, which is exactly the revocation bypass the version field exists to prevent.
#[actix_web::test]
async fn a_corrupt_session_version_refuses_both_login_and_an_existing_session() {
    let f = Fixture::new().await;
    f.configured(CONFIGURED_REDIRECT).await;

    // A healthy instance: login mints a cookie, and that cookie opens a session-gated route.
    let session = f.login_as(peer(3), &code_now()).await;
    assert_eq!(session.status, StatusCode::OK, "{}", session.text());
    let token = session.cookie_value(SESSION_COOKIE);
    assert_eq!(f.get_settings(Some(&token)).await.status, StatusCode::OK);

    f.state
        .store
        .set_str("meta:admin_session_version", "not-a-number")
        .expect("corrupt the version");

    // Verification: the very same, unexpired cookie is now refused. A 500, not a 401: the caller's
    // credential is not the problem, the version it must be compared against is unreadable — and the
    // SPA must not answer that with a login form, which cannot repair a corrupt counter. Verified
    // against `meta:admin_session_version` itself, so it is a server fault by construction.
    let res = f.get_settings(Some(&token)).await;
    assert_eq!(res.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(res.error_code(), "internal");
    assert!(
        res.json()["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("会话版本")
    );

    // Issuance: the correct code no longer mints a cookie, and the failure is a server fault rather
    // than a silently version-`0` session.
    let res = f.login_as(peer(4), &code_at(current_step() + 1)).await;
    assert_eq!(res.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(res.error_code(), "internal");
    assert!(res.cookie(SESSION_COOKIE).is_none());
}
