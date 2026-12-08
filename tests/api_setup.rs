use actix_web::cookie::{time, Cookie, SameSite};
use actix_web::http::{header, StatusCode};
use actix_web::web::Data;
use actix_web::{test, App};
use one_go::store::{Settings, StreamMode};
use one_go::web::api::session_ok;
use one_go::{build_app_state_with, AppState};
use serde_json::{json, Value};
use wiremock::MockServer;

const CLIENT_ID: &str = "client-id-123";
const CLIENT_SECRET: &str = "client-secret-456";
const REDIRECT_URI: &str = "https://drive.example/api/auth/callback";
const SITE_PASSWORD: &str = "site-pw";
const SESSION_COOKIE: &str = "session";

struct Fixture {
    state: Data<AppState>,
    _server: MockServer,
    _dir: tempfile::TempDir,
}

impl Fixture {
    async fn new() -> Self {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().expect("temp dir");
        let state = build_app_state_with(
            dir.path(),
            one_go::graph::OAuthEndpoints { base: server.uri() },
            server.uri(),
            100,
        )
        .expect("build app state");
        Self {
            state: Data::new(state),
            _server: server,
            _dir: dir,
        }
    }

    async fn configure(&self, password: &str) -> Res {
        let mut body = setup_body();
        body["sitePassword"] = json!(password);
        self.setup(body).await
    }

    async fn setup(&self, body: Value) -> Res {
        send(
            &self.state,
            test::TestRequest::post().uri("/api/setup").set_json(body),
        )
        .await
    }

    async fn login(&self, password: &str) -> Res {
        send(
            &self.state,
            test::TestRequest::post()
                .uri("/api/login")
                .set_json(json!({ "password": password })),
        )
        .await
    }
}

struct Res {
    status: StatusCode,
    content_type: String,
    cookies: Vec<Cookie<'static>>,
    body: Vec<u8>,
}

impl Res {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("json body")
    }

    fn content_type(&self) -> &str {
        &self.content_type
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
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
        App::new().configure(move |cfg| one_go::configure_app(cfg, state.clone())),
    )
    .await;
    let resp = test::call_service(&app, req.to_request()).await;
    let status = resp.status();
    let content_type = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let cookies = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .filter_map(|value| value.to_str().ok())
        .filter_map(|value| Cookie::parse(value.to_string()).ok())
        .collect();
    let body = test::read_body(resp).await.to_vec();
    Res {
        status,
        content_type,
        cookies,
        body,
    }
}

fn with_session(req: test::TestRequest, token: &str) -> test::TestRequest {
    req.cookie(Cookie::new(SESSION_COOKIE, token.to_string()))
}

fn session_ok_accepts(state: &Data<AppState>, token: &str) -> bool {
    let req = with_session(test::TestRequest::get().uri("/api/me"), token).to_http_request();
    session_ok(&req, state)
}

fn setup_body() -> Value {
    json!({
        "tenant": "consumers",
        "clientId": CLIENT_ID,
        "clientSecret": CLIENT_SECRET,
        "redirectUri": REDIRECT_URI,
        "siteTitle": "我的云盘",
        "siteLogo": "/logo.png",
        "streamMode": "proxy",
    })
}

#[actix_web::test]
async fn config_defaults_on_a_fresh_install() {
    let f = Fixture::new().await;
    let res = send(&f.state, test::TestRequest::get().uri("/api/config")).await;
    assert_eq!(res.status, StatusCode::OK);

    let body = res.json();
    assert_eq!(body["siteTitle"], "我的网盘");
    assert_eq!(body["siteLogo"], "");
    assert_eq!(body["siteAuthRequired"], false);
    assert_eq!(body["authorized"], false);
    assert_eq!(body["setupRequired"], true);

    let prefill = &body["prefill"];
    assert_eq!(prefill["tenant"], "organizations");
    assert_eq!(prefill["clientId"], "");
    assert_eq!(prefill["redirectUri"], "");
    assert_eq!(prefill["hasClientSecret"], false);
    assert_eq!(prefill["siteTitle"], "我的网盘");
    assert_eq!(prefill["siteLogo"], "");
    assert_eq!(prefill["streamMode"], "redirect");
}

#[actix_web::test]
async fn config_reports_authorized_once_a_refresh_token_exists() {
    let f = Fixture::new().await;
    f.state
        .store
        .set_str("meta:refresh_token", "refresh-token")
        .expect("seed refresh token");

    let body = send(&f.state, test::TestRequest::get().uri("/api/config"))
        .await
        .json();
    assert_eq!(body["authorized"], true);
    // A token alone does not make the install configured: `setupRequired` follows the *client id*
    // (spec §7.2 calls `/setup` the 首次 wizard), so this synthetic state — a token with no settings
    // — still reads as "needs setup".
    assert_eq!(body["setupRequired"], true);
}

#[actix_web::test]
async fn config_separates_never_configured_from_configured_but_unauthorised() {
    // The two states the landing guard has to tell apart (spec §7.2:260, §7.2:265, §6.3:158):
    //
    //   never configured            -> setupRequired  -> /setup (首次初始化向导)
    //   configured, no refresh token -> authorized:false -> 授权引导页 (/authorize)
    //
    // Keying `setupRequired` on `!authorized` collapsed the second row into the first, which made
    // `/authorize` unreachable and dumped an owner who changed their Azure credentials into a
    // first-run wizard whose blank fields *clear* what they just typed.
    let f = Fixture::new().await;

    let body = send(&f.state, test::TestRequest::get().uri("/api/config"))
        .await
        .json();
    assert_eq!(body["prefill"]["clientId"], "");
    assert_eq!(body["setupRequired"], true, "no clientId yet: the wizard");
    assert_eq!(body["authorized"], false);

    // Configure the instance (a clientId now exists) but do not authorize: the wizard is closed and
    // the authorize page is the screen the guard must show.
    assert!(f.configure(SITE_PASSWORD).await.status.is_success());

    let body = send(&f.state, test::TestRequest::get().uri("/api/config"))
        .await
        .json();
    assert_eq!(body["prefill"]["clientId"], CLIENT_ID);
    assert_eq!(body["authorized"], false, "still no refresh token");
    assert_eq!(
        body["setupRequired"], false,
        "configured: /setup is closed, so the guard lands on /authorize"
    );
    assert_eq!(body["siteAuthRequired"], true);

    // Authorising changes only `authorized`; the install stays configured.
    f.state
        .store
        .set_str("meta:refresh_token", "refresh-token")
        .expect("seed refresh token");
    let body = send(&f.state, test::TestRequest::get().uri("/api/config"))
        .await
        .json();
    assert_eq!(body["authorized"], true);
    assert_eq!(body["setupRequired"], false);
}

#[actix_web::test]
async fn a_passwordless_configured_instance_is_configured_not_uninitialised() {
    // The state a local trial lands in: clientId stored, no site password, no refresh token. Before
    // the predicate was fixed this looked *uninitialised* to the guard, so the owner got the wizard
    // (where a blank secret clears the stored one) instead of the authorize page.
    let f = Fixture::new().await;
    assert!(f.setup(setup_body()).await.status.is_success());

    let body = send(&f.state, test::TestRequest::get().uri("/api/config"))
        .await
        .json();
    assert_eq!(body["setupRequired"], false);
    assert_eq!(body["authorized"], false);
    assert_eq!(body["siteAuthRequired"], false);
}

#[actix_web::test]
async fn setup_persists_settings_to_sled() {
    let f = Fixture::new().await;
    let res = f.setup(setup_body()).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json(), json!({ "ok": true }));
    assert!(res.cookie(SESSION_COOKIE).is_none());

    let stored = Settings::load(&f.state.store).expect("reload settings");
    assert_eq!(stored.tenant, "consumers");
    assert_eq!(stored.site_title, "我的云盘");
    assert_eq!(stored.site_logo, "/logo.png");
    assert_eq!(stored.client_id, CLIENT_ID);
    assert_eq!(stored.client_secret, CLIENT_SECRET);
    assert_eq!(stored.redirect_uri, REDIRECT_URI);
    assert!(matches!(stored.stream_mode, StreamMode::Proxy));
    assert_eq!(stored.site_password, "");

    assert_eq!(
        f.state
            .store
            .get_str("meta:azure_client_id")
            .unwrap()
            .as_deref(),
        Some(CLIENT_ID)
    );
    assert_eq!(
        f.state
            .store
            .get_str("meta:stream_mode")
            .unwrap()
            .as_deref(),
        Some("proxy")
    );
    assert_eq!(
        f.state.store.get_str("meta:site_title").unwrap().as_deref(),
        Some("我的云盘")
    );
}

#[actix_web::test]
async fn config_reflects_saved_setup_values() {
    let f = Fixture::new().await;
    assert!(f.configure(SITE_PASSWORD).await.status.is_success());

    let body = send(&f.state, test::TestRequest::get().uri("/api/config"))
        .await
        .json();
    assert_eq!(body["siteTitle"], "我的云盘");
    assert_eq!(body["siteLogo"], "/logo.png");
    assert_eq!(body["siteAuthRequired"], true);
    assert_eq!(body["authorized"], false);
    // Configured (a clientId exists) but not authorised: this is the 授权引导页 state, not a
    // first-run install — see `config_separates_never_configured_from_configured_but_unauthorised`.
    assert_eq!(body["setupRequired"], false);

    let prefill = &body["prefill"];
    assert_eq!(prefill["tenant"], "consumers");
    assert_eq!(prefill["clientId"], CLIENT_ID);
    assert_eq!(prefill["redirectUri"], REDIRECT_URI);
    assert_eq!(prefill["hasClientSecret"], true);
    assert_eq!(prefill["siteTitle"], "我的云盘");
    assert_eq!(prefill["siteLogo"], "/logo.png");
    assert_eq!(prefill["streamMode"], "proxy");
}

#[actix_web::test]
async fn setup_without_client_id_is_rejected() {
    let f = Fixture::new().await;
    let mut body = setup_body();
    body["clientId"] = json!("");

    let res = f.setup(body).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.error_code(), "bad_request");
    assert!(!res.json()["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .is_empty());

    let stored = Settings::load(&f.state.store).expect("reload settings");
    assert_eq!(stored.client_id, "");
}

#[actix_web::test]
async fn setup_is_forbidden_without_a_session_once_configured() {
    let f = Fixture::new().await;
    f.state
        .store
        .set_str("meta:refresh_token", "refresh-token")
        .expect("seed refresh token");

    let first = f.configure(SITE_PASSWORD).await;
    assert_eq!(first.status, StatusCode::OK);
    let session = first.cookie_value(SESSION_COOKIE);

    let forbidden = f.configure("other-pw").await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);
    assert_eq!(forbidden.error_code(), "unauthorized");
    assert_eq!(
        Settings::load(&f.state.store).unwrap().site_password,
        SITE_PASSWORD
    );

    let allowed = send(
        &f.state,
        with_session(
            test::TestRequest::post()
                .uri("/api/setup")
                .set_json(setup_body()),
            &session,
        ),
    )
    .await;
    assert_eq!(allowed.status, StatusCode::OK);
}

#[actix_web::test]
async fn setup_is_forbidden_without_a_session_once_a_password_exists() {
    let f = Fixture::new().await;
    // Not authorised, and no longer "needs setup" either — but a site password already exists, so
    // the setup route must not let an anonymous caller replace it regardless of what `/api/config`
    // reports. `setup_is_open` keys on the clientId plus a session, not on `setupRequired`.
    f.configure(SITE_PASSWORD).await;

    let res = f.configure("other-pw").await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(res.error_code(), "unauthorized");
    assert_eq!(
        Settings::load(&f.state.store).unwrap().site_password,
        SITE_PASSWORD
    );
}

#[actix_web::test]
async fn setup_stays_closed_on_a_passwordless_instance_once_configured() {
    let f = Fixture::new().await;
    // A non-empty clientId with an empty sitePassword: the site is configured but has no owner
    // password, so setup must not be reopened to anonymous callers — otherwise anyone could
    // replace the Azure credentials.
    let first = f.setup(setup_body()).await;
    assert_eq!(first.status, StatusCode::OK);
    assert_eq!(Settings::load(&f.state.store).unwrap().site_password, "");

    let mut hijack = setup_body();
    hijack["clientId"] = json!("attacker-client-id");
    hijack["clientSecret"] = json!("attacker-secret");
    let res = f.setup(hijack).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(res.error_code(), "unauthorized");
    let stored = Settings::load(&f.state.store).unwrap();
    assert_eq!(stored.client_id, CLIENT_ID);
    assert_eq!(stored.client_secret, CLIENT_SECRET);
}

#[actix_web::test]
async fn setup_keeps_a_stored_secret_and_password_when_the_field_is_blank() {
    let f = Fixture::new().await;
    let first = f.configure(SITE_PASSWORD).await;
    assert_eq!(first.status, StatusCode::OK);
    let session = first.cookie_value(SESSION_COOKIE);

    // The wizard always renders both secret fields blank (neither is ever echoed back), so a
    // "change the title and save" pass used to wipe both credentials — the site password included,
    // which silently made a protected instance world-readable. `PUT /api/settings` has never done
    // this; the two writes now share one rule so the wizard needs no confirmation tick to be safe.
    let mut again = setup_body();
    again["siteTitle"] = json!("改过的标题");
    // Both secret fields as the wizard actually sends them: blank, because neither is ever echoed.
    again["clientSecret"] = json!("");
    again["sitePassword"] = json!("");
    let res = send(
        &f.state,
        with_session(
            test::TestRequest::post().uri("/api/setup").set_json(again),
            &session,
        ),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);

    let stored = Settings::load(&f.state.store).unwrap();
    assert_eq!(stored.client_secret, CLIENT_SECRET, "a blank secret keeps");
    assert_eq!(
        stored.site_password, SITE_PASSWORD,
        "a blank password keeps"
    );
    assert_eq!(stored.site_title, "改过的标题");

    // The stored password still guards the site, and the old session still works.
    assert_eq!(f.login(SITE_PASSWORD).await.status, StatusCode::OK);
    assert_eq!(f.login("wrong").await.status, StatusCode::UNAUTHORIZED);
}

#[actix_web::test]
async fn setup_replaces_a_secret_when_a_new_one_is_typed() {
    let f = Fixture::new().await;
    let first = f.configure(SITE_PASSWORD).await;
    let session = first.cookie_value(SESSION_COOKIE);

    let mut again = setup_body();
    again["clientSecret"] = json!("rotated-secret");
    again["sitePassword"] = json!("new-pw");
    let res = send(
        &f.state,
        with_session(
            test::TestRequest::post().uri("/api/setup").set_json(again),
            &session,
        ),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);

    let stored = Settings::load(&f.state.store).unwrap();
    assert_eq!(stored.client_secret, "rotated-secret");
    assert_eq!(stored.site_password, "new-pw");
    assert_eq!(f.login("new-pw").await.status, StatusCode::OK);
}

#[actix_web::test]
async fn malformed_json_is_reported_as_a_json_envelope() {
    let f = Fixture::new().await;
    let res = send(
        &f.state,
        test::TestRequest::post()
            .uri("/api/setup")
            .insert_header((header::CONTENT_TYPE, "application/json"))
            .set_payload("{\"clientId\": "),
    )
    .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert!(
        res.content_type().starts_with("application/json"),
        "content type was {:?}",
        res.content_type()
    );
    assert_eq!(res.error_code(), "bad_request");
    assert!(!res.json()["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .is_empty());
}

#[actix_web::test]
async fn wrong_content_type_is_reported_as_a_json_envelope() {
    let f = Fixture::new().await;
    let res = send(
        &f.state,
        test::TestRequest::post()
            .uri("/api/setup")
            .insert_header((header::CONTENT_TYPE, "text/plain"))
            .set_payload(setup_body().to_string()),
    )
    .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert!(
        res.content_type().starts_with("application/json"),
        "content type was {:?}",
        res.content_type()
    );
    assert_eq!(res.error_code(), "bad_request");
}

#[actix_web::test]
async fn unknown_route_is_reported_as_a_json_envelope() {
    let f = Fixture::new().await;
    let res = send(&f.state, test::TestRequest::get().uri("/api/nope")).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert!(
        res.content_type().starts_with("application/json"),
        "content type was {:?}",
        res.content_type()
    );
    assert_eq!(res.error_code(), "not_found");
}

#[actix_web::test]
async fn oversized_body_is_reported_as_a_json_envelope() {
    let f = Fixture::new().await;
    let padding = "x".repeat(2 * 1024 * 1024);
    let payload = json!({ "clientId": CLIENT_ID, "siteTitle": padding }).to_string();
    let res = send(
        &f.state,
        test::TestRequest::post()
            .uri("/api/setup")
            .insert_header((header::CONTENT_TYPE, "application/json"))
            .set_payload(payload),
    )
    .await;
    assert_eq!(res.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(
        res.content_type().starts_with("application/json"),
        "content type was {:?}",
        res.content_type()
    );
    assert_eq!(res.error_code(), "too_large");
}

#[actix_web::test]
async fn a_rejected_query_is_reported_as_a_json_envelope() {
    let f = Fixture::new().await;
    // A hand-typed or bookmarked URL can repeat a key; `serde` rejects the duplicate, and without a
    // `QueryConfig` error handler actix answers `text/plain` — the last hole in the envelope contract.
    let res = send(
        &f.state,
        test::TestRequest::get().uri("/api/list?path=/a&path=/b"),
    )
    .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert!(
        res.content_type().starts_with("application/json"),
        "content type was {:?}",
        res.content_type()
    );
    assert_eq!(res.error_code(), "bad_request");
    assert!(!res.json()["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .is_empty());
}

#[actix_web::test]
async fn method_mismatch_is_reported_as_a_json_envelope() {
    let f = Fixture::new().await;
    let res = send(&f.state, test::TestRequest::delete().uri("/api/setup")).await;
    // actix routes a known path with an unknown method into the default service, so this is the
    // same 404 envelope as an unknown path — the key point is that it is JSON, not an empty body.
    assert!(
        res.status.is_client_error(),
        "unexpected status {}",
        res.status
    );
    assert!(
        res.content_type().starts_with("application/json"),
        "content type was {:?}",
        res.content_type()
    );
    assert!(!res.error_code().is_empty());
}

#[actix_web::test]
async fn missing_body_fields_default_instead_of_failing_the_extractor() {
    let f = Fixture::new().await;
    let res = f.setup(json!({ "clientId": CLIENT_ID })).await;
    assert_eq!(res.status, StatusCode::OK);

    let stored = Settings::load(&f.state.store).unwrap();
    assert_eq!(stored.client_id, CLIENT_ID);
    assert_eq!(stored.client_secret, "");
    assert_eq!(stored.redirect_uri, "");
    assert_eq!(stored.tenant, "organizations");
}

#[actix_web::test]
async fn login_stays_closed_without_a_password_body() {
    let f = Fixture::new().await;
    f.configure(SITE_PASSWORD).await;

    let res = send(
        &f.state,
        test::TestRequest::post()
            .uri("/api/login")
            .set_json(json!({})),
    )
    .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert_eq!(res.error_code(), "unauthorized");
}

#[actix_web::test]
async fn a_forged_or_expired_session_cookie_is_not_authenticated() {
    let f = Fixture::new().await;
    f.configure(SITE_PASSWORD).await;

    let forged = one_go::web::cookies::sign_session(b"wrong-secret", 4_000_000_000, 0);
    assert!(!session_ok_accepts(&f.state, &forged));
    assert!(!session_ok_accepts(&f.state, "garbage"));
    assert!(!session_ok_accepts(&f.state, SITE_PASSWORD));

    let expired = one_go::web::cookies::sign_session(&f.state.secret, 1, 0);
    assert!(!session_ok_accepts(&f.state, &expired));

    let current = one_go::web::cookies::sign_session(
        &f.state.secret,
        one_go::web::api::unix_now() + 60,
        f.state.store.session_version().unwrap(),
    );
    assert!(session_ok_accepts(&f.state, &current));
}

#[actix_web::test]
async fn setup_defaults_missing_optional_fields_and_unknown_stream_mode() {
    let f = Fixture::new().await;
    let res = f
        .setup(json!({
            "tenant": "",
            "clientId": CLIENT_ID,
            "clientSecret": CLIENT_SECRET,
            "redirectUri": REDIRECT_URI,
            "siteTitle": "我的云盘",
            "streamMode": "hls",
        }))
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.cookie(SESSION_COOKIE).is_none());

    let stored = Settings::load(&f.state.store).unwrap();
    assert_eq!(stored.tenant, "organizations");
    assert_eq!(stored.site_password, "");
    assert_eq!(stored.site_logo, "");
    assert!(matches!(stored.stream_mode, StreamMode::Redirect));
}

#[actix_web::test]
async fn setup_with_a_site_password_returns_a_usable_session_cookie() {
    let f = Fixture::new().await;
    let res = f.configure(SITE_PASSWORD).await;
    assert_eq!(res.status, StatusCode::OK);

    let cookie = res.cookie(SESSION_COOKIE).expect("session cookie");
    assert_eq!(cookie.http_only(), Some(true));
    assert_eq!(cookie.same_site(), Some(SameSite::Lax));
    assert_ne!(cookie.secure(), Some(true));
    assert_ne!(cookie.value(), SITE_PASSWORD);
    assert!(!cookie.value().contains(SITE_PASSWORD));

    let session = res.cookie_value(SESSION_COOKIE);
    assert!(session_ok_accepts(&f.state, &session));

    let me = send(
        &f.state,
        with_session(test::TestRequest::get().uri("/api/me"), &session),
    )
    .await;
    assert_eq!(me.json()["authenticated"], true);
    assert_eq!(me.json()["siteAuthRequired"], true);
}

#[actix_web::test]
async fn me_reports_authentication_only_after_login() {
    let f = Fixture::new().await;
    f.configure(SITE_PASSWORD).await;

    let anonymous = send(&f.state, test::TestRequest::get().uri("/api/me")).await;
    assert_eq!(anonymous.status, StatusCode::OK);
    assert_eq!(anonymous.json()["authenticated"], false);
    assert_eq!(anonymous.json()["siteAuthRequired"], true);

    let wrong = f.login("wrong-pw").await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong.error_code(), "unauthorized");
    assert!(wrong.cookie(SESSION_COOKIE).is_none());

    let ok = f.login(SITE_PASSWORD).await;
    assert_eq!(ok.status, StatusCode::OK);
    assert_eq!(ok.json(), json!({ "ok": true }));
    let session = ok.cookie_value(SESSION_COOKIE);
    assert!(session_ok_accepts(&f.state, &session));

    let authenticated = send(
        &f.state,
        with_session(test::TestRequest::get().uri("/api/me"), &session),
    )
    .await;
    assert_eq!(authenticated.json()["authenticated"], true);
}

#[actix_web::test]
async fn login_cookie_is_http_only_lax_and_seven_days() {
    let f = Fixture::new().await;
    f.configure(SITE_PASSWORD).await;

    let plain = f.login(SITE_PASSWORD).await;
    let cookie = plain.cookie(SESSION_COOKIE).expect("session cookie");
    assert_eq!(cookie.http_only(), Some(true));
    assert_eq!(cookie.same_site(), Some(SameSite::Lax));
    assert_ne!(cookie.secure(), Some(true));
    assert_eq!(
        cookie.max_age(),
        Some(time::Duration::seconds(7 * 24 * 3600))
    );

    let forwarded = send(
        &f.state,
        test::TestRequest::post()
            .uri("/api/login")
            .insert_header(("x-forwarded-proto", "https"))
            .set_json(json!({ "password": SITE_PASSWORD })),
    )
    .await;
    assert_eq!(
        forwarded
            .cookie(SESSION_COOKIE)
            .expect("session cookie")
            .secure(),
        Some(true)
    );
}

#[actix_web::test]
async fn login_without_a_site_password_is_rejected() {
    let f = Fixture::new().await;
    let res = f.login(SITE_PASSWORD).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.error_code(), "bad_request");
    assert_eq!(res.json()["error"]["message"], "站点未设置口令");
    assert!(res.cookie(SESSION_COOKIE).is_none());
}

#[actix_web::test]
async fn logout_clears_the_session_cookie() {
    let f = Fixture::new().await;
    f.configure(SITE_PASSWORD).await;
    let session = f.login(SITE_PASSWORD).await.cookie_value(SESSION_COOKIE);

    let res = send(
        &f.state,
        with_session(test::TestRequest::post().uri("/api/logout"), &session),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);
    let cleared = res.cookie(SESSION_COOKIE).expect("clearing cookie");
    assert_eq!(cleared.value(), "");
    assert_eq!(cleared.max_age().map(|age| age.whole_seconds()), Some(0));
}

#[actix_web::test]
async fn config_never_exposes_the_client_secret() {
    let f = Fixture::new().await;
    f.configure(SITE_PASSWORD).await;

    let res = send(&f.state, test::TestRequest::get().uri("/api/config")).await;
    let body = res.text();
    assert!(!body.contains(CLIENT_SECRET));
    assert!(!body.contains("clientSecret"));
    assert!(!body.contains(SITE_PASSWORD));
}
