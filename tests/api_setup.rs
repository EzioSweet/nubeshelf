//! The first-run enrollment state machine: `POST /api/setup` stages a pending enrollment and hands
//! back a QR code, and *nothing* is committed until `POST /api/setup/confirm` accepts a 6-digit code.
//!
//! Every test here therefore distinguishes two states that the old password-based setup conflated:
//! "an enrollment is pending" (a record in sled plus an `nubeshelf_setup` cookie) and "the instance is
//! configured" (settings, TOTP secret and session version written in one batch).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use actix_web::cookie::{Cookie, SameSite};
use actix_web::http::StatusCode;
use actix_web::http::header::{self, HeaderMap};
use actix_web::web::Data;
use actix_web::{App, test};
use nubeshelf::admin::PendingEnrollment;
use nubeshelf::store::{Settings, StreamMode};
use nubeshelf::web::api::unix_now;
use nubeshelf::web::cookies::verify_session;
use nubeshelf::{AppState, build_app_state_with};
use serde_json::{Value, json};
use wiremock::MockServer;

const CLIENT_ID: &str = "client-id-123";
const CLIENT_SECRET: &str = "client-secret-456";
const REDIRECT_URI: &str = "https://drive.example/api/auth/callback";
const SESSION_COOKIE: &str = "session";
const SETUP_COOKIE: &str = "nubeshelf_setup";
/// The single pending-enrollment key (spec §5.1).
const PENDING_KEY: &str = "meta:pending_enrollment";
const QR_PREFIX: &str = "data:image/svg+xml;base64,";
/// The enrollment cookie lives as long as the pending record it unlocks.
const ENROLLMENT_TTL: i64 = 900;

/// A distinct directly-connected peer address per use, so a rate-limit test never shares a bucket
/// with another request and no test can exhaust another test's failures.
fn peer(n: u8) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, n)), 4321)
}

struct Fixture {
    state: Data<AppState>,
    _server: MockServer,
    dir: tempfile::TempDir,
}

impl Fixture {
    async fn new() -> Self {
        Self::new_in(tempfile::tempdir().expect("temp dir")).await
    }

    async fn new_in(dir: tempfile::TempDir) -> Self {
        let server = MockServer::start().await;
        let state = build_app_state_with(
            dir.path(),
            nubeshelf::graph::OAuthEndpoints { base: server.uri() },
            server.uri(),
            100,
        )
        .expect("build app state");
        Self {
            state: Data::new(state),
            _server: server,
            dir,
        }
    }

    /// Tears this instance down and rebuilds it over the same data directory.
    ///
    /// The pending record lives in sled, not in memory, so this is what "the service restarted"
    /// means for an enrollment: same directory, fresh `AppState`, same session secret (it is
    /// persisted), and therefore the same cookie still valid.
    async fn restart(self) -> Self {
        let Self {
            state,
            _server,
            dir,
        } = self;
        // Dropping the last handle closes sled and releases its directory lock, which the reopen
        // in `new_in` needs.
        drop(state);
        drop(_server);
        Self::new_in(dir).await
    }

    async fn send(&self, req: test::TestRequest) -> Res {
        let state = self.state.clone();
        let app = test::init_service(
            App::new().configure(move |cfg| nubeshelf::configure_app(cfg, state.clone())),
        )
        .await;
        let resp = test::call_service(&app, req.to_request()).await;
        let status = resp.status();
        let headers = resp.headers().clone();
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
            headers,
            cookies,
            body,
        }
    }

    // ---- enrollment endpoints -------------------------------------------------------------

    async fn setup(&self, body: Value) -> Res {
        self.setup_as(peer(1), None, body).await
    }

    async fn setup_as(&self, from: SocketAddr, cookie: Option<&str>, body: Value) -> Res {
        self.send(with_peer(
            with_setup(
                test::TestRequest::post().uri("/api/setup").set_json(body),
                cookie,
            ),
            from,
        ))
        .await
    }

    async fn qr(&self, cookie: Option<&str>) -> Res {
        self.qr_as(peer(1), cookie).await
    }

    async fn qr_as(&self, from: SocketAddr, cookie: Option<&str>) -> Res {
        self.send(with_peer(
            with_setup(test::TestRequest::get().uri("/api/setup/qr"), cookie),
            from,
        ))
        .await
    }

    async fn confirm(&self, cookie: Option<&str>, code: &str) -> Res {
        self.confirm_as(peer(1), cookie, code).await
    }

    async fn confirm_as(&self, from: SocketAddr, cookie: Option<&str>, code: &str) -> Res {
        self.send(with_peer(
            with_setup(
                test::TestRequest::post()
                    .uri("/api/setup/confirm")
                    .set_json(json!({ "code": code })),
                cookie,
            ),
            from,
        ))
        .await
    }

    async fn cancel(&self, cookie: Option<&str>) -> Res {
        self.send(with_setup(
            test::TestRequest::delete().uri("/api/setup"),
            cookie,
        ))
        .await
    }

    // ---- pending-record inspection --------------------------------------------------------

    /// The pending record as persisted, decoded through the public type so the wire shape of the
    /// record is pinned by every test that reads it.
    fn pending(&self) -> PendingEnrollment {
        let raw = self
            .state
            .store
            .get_str(PENDING_KEY)
            .expect("read pending")
            .expect("a pending enrollment exists");
        serde_json::from_str(&raw).expect("the pending record decodes")
    }

    fn pending_exists(&self) -> bool {
        self.state
            .store
            .get_str(PENDING_KEY)
            .expect("read pending")
            .is_some()
    }

    /// The code a correct authenticator app shows right now, derived from the staged secret — the
    /// only way a test can obtain a valid code, since the API never returns the secret.
    fn code(&self) -> String {
        code_for(&self.pending().secret)
    }

    /// Moves the pending record's deadline into the past, which is the only way to reach the expired
    /// state without waiting fifteen minutes.
    fn expire_pending(&self) {
        let mut record = self.pending();
        record.expires_at = unix_now() - 1;
        self.state
            .store
            .set_str(PENDING_KEY, &serde_json::to_string(&record).unwrap())
            .expect("age the pending record");
    }

    fn stored_settings(&self) -> Settings {
        Settings::load(&self.state.store).expect("reload settings")
    }

    // ---- full enrollment ------------------------------------------------------------------

    /// Stages the standard setup body and confirms it, returning the confirm response.
    async fn enroll(&self) -> Res {
        let started = self.setup(setup_body()).await;
        assert!(
            started.status.is_success(),
            "setup start failed: {} {}",
            started.status,
            started.text()
        );
        let cookie = started.cookie_value(SETUP_COOKIE);
        self.confirm(Some(&cookie), &self.code()).await
    }
}

/// The code a correct authenticator shows for `secret` right now.
///
/// `Totp::generate` takes *seconds since the epoch* and does the step arithmetic itself, which is why
/// this is not `generate(now / 30)`.
fn code_for(secret: &str) -> String {
    code_at(unix_now().max(0) as u64 / 30, secret)
}

/// The code a correct authenticator shows during `step`, i.e. at `step * 30` seconds.
fn code_at(step: u64, secret: &str) -> String {
    let totp = nubeshelf::admin::totp_for_secret(secret).expect("staged secret is usable");
    totp.generate(step * 30).to_string()
}

fn with_setup(req: test::TestRequest, cookie: Option<&str>) -> test::TestRequest {
    match cookie {
        Some(value) => req.cookie(Cookie::new(SETUP_COOKIE, value.to_string())),
        None => req,
    }
}

fn with_session(req: test::TestRequest, token: Option<&str>) -> test::TestRequest {
    match token {
        Some(value) => req.cookie(Cookie::new(SESSION_COOKIE, value.to_string())),
        None => req,
    }
}

fn with_peer(req: test::TestRequest, from: SocketAddr) -> test::TestRequest {
    req.peer_addr(from)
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

struct Res {
    status: StatusCode,
    content_type: String,
    headers: HeaderMap,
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

    fn header(&self, name: header::HeaderName) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    }

    fn no_store(&self) {
        assert_eq!(
            self.header(header::CACHE_CONTROL).as_deref(),
            Some("no-store"),
            "response must not be cacheable: {}",
            self.text()
        );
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

    /// Whether a cookie is present with a non-empty value (a clearing cookie carries none).
    fn has_cookie(&self, name: &str) -> bool {
        self.cookie(name)
            .is_some_and(|cookie| !cookie.value().is_empty())
    }

    fn error_code(&self) -> String {
        self.json()["error"]["code"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }
}

// ============================================================================================
// Phase one: starting an enrollment stages it, and commits nothing
// ============================================================================================

/// The whole point of the two-phase setup: a fresh `POST /api/setup` must leave the instance exactly
/// as unconfigured as it was. Before this task the same call wrote the Azure credentials and minted a
/// session cookie, so the drive was reachable — with the owner's own credentials — during the window
/// before they had bound an authenticator.
#[actix_web::test]
async fn setup_start_returns_a_qr_and_commits_nothing() {
    let f = Fixture::new().await;
    let res = f.setup(setup_body()).await;

    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let body = res.json();
    let qr = body["qrDataUrl"].as_str().unwrap_or_default();
    assert!(qr.starts_with(QR_PREFIX), "qrDataUrl: {qr}");
    // The deadline is fifteen minutes out; a second may pass between the handler and this read.
    let expires_at = body["expiresAt"].as_i64().unwrap();
    assert!(
        (unix_now() + ENROLLMENT_TTL - 5..=unix_now() + ENROLLMENT_TTL).contains(&expires_at),
        "expiresAt {expires_at} is not the pending deadline"
    );
    assert_eq!(
        body.as_object().expect("object").len(),
        2,
        "only the QR and its deadline: {}",
        res.text()
    );

    // The enrollment cookie: HttpOnly, Lax, path=/, and it dies with the pending record.
    let cookie = res.cookie(SETUP_COOKIE).expect("nubeshelf_setup cookie");
    assert_eq!(cookie.http_only(), Some(true));
    assert_eq!(cookie.same_site(), Some(SameSite::Lax));
    assert_eq!(cookie.path(), Some("/"));
    assert_ne!(cookie.secure(), Some(true));
    assert_eq!(
        cookie.max_age().map(|age| age.whole_seconds()),
        Some(ENROLLMENT_TTL)
    );
    assert!(!cookie.value().is_empty());

    // Nothing was activated. No session cookie, no settings, no secret, no session version.
    assert!(
        !res.has_cookie(SESSION_COOKIE),
        "a session cookie before confirmation"
    );
    let stored = f.stored_settings();
    assert_eq!(
        stored.client_id, "",
        "settings must not be written before the code checks out"
    );
    assert_eq!(stored.client_secret, "");
    assert_eq!(stored.site_title, Settings::default().site_title);
    assert_eq!(
        f.state.store.admin_secret().unwrap(),
        None,
        "the TOTP secret must not be written"
    );
    assert_eq!(f.state.store.session_version().unwrap(), 0);
    assert_eq!(f.state.store.last_totp_step().unwrap(), 0);
    assert_eq!(
        f.state.store.get_str("meta:azure_client_id").unwrap(),
        None,
        "no settings key may be written before confirmation"
    );

    // The staged settings, however, are already in the pending record — that is what confirm commits.
    let pending = f.pending();
    assert_eq!(pending.kind, nubeshelf::admin::EnrollmentKind::Setup);
    assert_eq!(pending.session_version, 0);
    assert!(pending.expires_at > unix_now());
    let staged = pending.settings.clone().expect("setup stages its settings");
    assert_eq!(staged.client_id, CLIENT_ID);
    assert_eq!(staged.client_secret, CLIENT_SECRET);
    assert_eq!(staged.redirect_uri, REDIRECT_URI);
    assert_eq!(staged.tenant, "consumers");
    assert_eq!(staged.site_title, "我的云盘");
    assert_eq!(staged.site_logo, "/logo.png");
    assert!(matches!(staged.stream_mode, StreamMode::Proxy));
    // Setup no longer owns a site password: the staged settings are public and passwordless.
    assert!(staged.public_access);
    assert_eq!(staged.site_password, "");

    // The store holds the hash of the cookie token, never the token itself.
    let token = res.cookie_value(SETUP_COOKIE);
    assert_ne!(pending.token_hash, token);
    assert_eq!(
        pending.token_hash,
        nubeshelf::admin::hash_token(&f.state.secret, &token)
    );
    assert!(
        !f.state
            .store
            .get_str(PENDING_KEY)
            .unwrap()
            .unwrap()
            .contains(&token)
    );

    // The QR is the only secret-bearing artifact, and it is a rendered image.
    res.no_store();
}

/// A `Secure` enrollment cookie over https, from the same builder as every other cookie here.
#[actix_web::test]
async fn setup_cookie_is_secure_over_https() {
    let f = Fixture::new().await;
    let res = f
        .send(
            test::TestRequest::post()
                .uri("/api/setup")
                .peer_addr(peer(1))
                .insert_header(("x-forwarded-proto", "https"))
                .set_json(setup_body()),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(
        res.cookie(SETUP_COOKIE).expect("cookie").secure(),
        Some(true)
    );
}

/// The response must carry the QR and nothing that lets someone else derive codes from it.
#[actix_web::test]
async fn no_response_ever_carries_the_secret_or_the_otpauth_uri() {
    let f = Fixture::new().await;
    let started = f.setup(setup_body()).await;
    let secret = f.pending().secret;
    let token = started.cookie_value(SETUP_COOKIE);

    for (label, body) in [
        ("start", started.text()),
        ("qr", f.qr(Some(&token)).await.text()),
    ] {
        assert!(!body.contains(&secret), "{label} leaked the base32 secret");
        assert!(
            !body.contains(&secret.to_lowercase()),
            "{label} leaked the secret in lowercase"
        );
        assert!(!body.contains("otpauth"), "{label} leaked the otpauth URI");
        // The staged Azure credentials are not echoed either; the wizard already has them.
        assert!(
            !body.contains(CLIENT_SECRET),
            "{label} leaked the client secret"
        );
    }
    // The token is only ever sent to the browser once, in the cookie.
    assert!(
        !started.text().contains(&token),
        "the body repeated the cookie token"
    );

    // Confirming does not echo it either.
    let confirmed = f.confirm(Some(&token), &f.code()).await;
    assert_eq!(confirmed.status, StatusCode::OK, "{}", confirmed.text());
    assert!(!confirmed.text().contains(&secret));
    assert!(!confirmed.text().contains("otpauth"));
}

/// The QR endpoint exists so the first browser can re-read its code after a page refresh — the one
/// recovery path a user has when they never wrote the secret down.
#[actix_web::test]
async fn qr_requires_the_enrollment_cookie_and_returns_the_same_code() {
    let f = Fixture::new().await;

    let anonymous = f.qr(None).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    assert_eq!(anonymous.error_code(), "unauthorized");

    let wrong = f.qr(Some("not-a-real-token")).await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong.error_code(), "unauthorized");

    let started = f.setup(setup_body()).await;
    let token = started.cookie_value(SETUP_COOKIE);
    let again = f.qr(Some(&token)).await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.text());
    assert_eq!(
        again.json()["qrDataUrl"].as_str().unwrap(),
        started.json()["qrDataUrl"].as_str().unwrap(),
        "the same enrollment, so the same QR"
    );
    assert_eq!(
        again.json()["expiresAt"].as_i64().unwrap(),
        started.json()["expiresAt"].as_i64().unwrap()
    );
    again.no_store();

    // A second browser cannot start a new enrollment, so it never gets a token of its own to try.
    let newcomer = f.setup_as(peer(2), None, setup_body()).await;
    assert_eq!(newcomer.status, StatusCode::CONFLICT);
}

/// An empty cookie value is not an enrollment: it must not be hashed and compared against anything.
#[actix_web::test]
async fn a_blank_cookie_value_is_not_an_enrollment() {
    let f = Fixture::new().await;
    let started = f.setup(setup_body()).await;
    assert!(started.status.is_success());

    assert_eq!(f.qr(Some("")).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        f.confirm(Some(""), &f.code()).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(f.cancel(Some("")).await.status, StatusCode::UNAUTHORIZED);
    // And the refusal changes nothing: the enrollment is still pending.
    assert!(f.pending_exists());
}

// ============================================================================================
// Phase two: confirmation is the only thing that commits, and it commits everything at once
// ============================================================================================

/// A wrong code is refused and leaves the instance exactly as unconfigured as it was. The pending
/// record survives, so the user may simply try the next code.
#[actix_web::test]
async fn a_wrong_code_commits_nothing_and_keeps_the_enrollment() {
    let f = Fixture::new().await;
    let started = f.setup(setup_body()).await;
    let token = started.cookie_value(SETUP_COOKIE);
    let secret = f.pending().secret;

    for code in ["000000", "1234567", "abcdef", ""] {
        let res = f.confirm(Some(&token), code).await;
        assert_eq!(
            res.status,
            StatusCode::UNAUTHORIZED,
            "code {code:?}: {}",
            res.text()
        );
        assert_eq!(res.error_code(), "unauthorized", "code {code:?}");
        assert!(
            !res.has_cookie(SESSION_COOKIE),
            "code {code:?} minted a session"
        );
    }

    assert_eq!(
        f.stored_settings().client_id,
        "",
        "a wrong code must not write settings"
    );
    assert_eq!(f.state.store.admin_secret().unwrap(), None);
    assert_eq!(f.state.store.last_totp_step().unwrap(), 0);
    assert_eq!(
        f.pending().secret,
        secret,
        "the pending record keeps its secret"
    );

    // The correct code still works afterwards.
    let ok = f.confirm(Some(&token), &f.code()).await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.text());
}

/// The commit itself: one batch writes settings, secret, session version and last step, removes the
/// pending record and the legacy site password, and only then mints a session at the committed version.
#[actix_web::test]
async fn confirm_commits_settings_secret_and_version_in_nubeshelf() {
    let f = Fixture::new().await;
    let started = f.setup(setup_body()).await;
    let token = started.cookie_value(SETUP_COOKIE);
    let secret = f.pending().secret;

    let res = f.confirm(Some(&token), &f.code()).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(res.json(), json!({ "ok": true }));
    res.no_store();

    // Settings landed, with the shape setup owns: public, and no site password.
    let stored = f.stored_settings();
    assert_eq!(stored.tenant, "consumers");
    assert_eq!(stored.site_title, "我的云盘");
    assert_eq!(stored.site_logo, "/logo.png");
    assert_eq!(stored.client_id, CLIENT_ID);
    assert_eq!(stored.client_secret, CLIENT_SECRET);
    assert_eq!(stored.redirect_uri, REDIRECT_URI);
    assert!(matches!(stored.stream_mode, StreamMode::Proxy));
    assert!(stored.public_access);
    assert_eq!(stored.site_password, "");
    assert_eq!(
        f.state.settings.read().await.client_id,
        CLIENT_ID,
        "the in-memory settings were published too"
    );

    // The admin material landed, at version 0 with the spent step recorded.
    assert_eq!(
        f.state.store.admin_secret().unwrap().as_deref(),
        Some(secret.as_str())
    );
    assert_eq!(f.state.store.session_version().unwrap(), 0);
    // Written explicitly, not merely readable as 0 through the absent-key default.
    assert_eq!(
        f.state
            .store
            .get_str("meta:admin_session_version")
            .unwrap()
            .as_deref(),
        Some("0"),
        "the committed session version must be written by the batch"
    );
    // The step that matched is persisted, so the same code can never be spent again. Asserted as a
    // range because the clock may cross a 30-second boundary between generating the code and confirming.
    let spent = f.state.store.last_totp_step().unwrap();
    let now_step = unix_now().max(0) as u64 / 30;
    assert!(
        (now_step - 1..=now_step).contains(&spent),
        "last step {spent} is not the step the code was generated for ({now_step})"
    );

    // The pending record is gone, and the enrollment cookie is cleared.
    assert!(
        !f.pending_exists(),
        "a committed enrollment must be removed"
    );
    let cleared = res.cookie(SETUP_COOKIE).expect("clearing cookie");
    assert_eq!(cleared.value(), "");
    assert_eq!(cleared.max_age().map(|age| age.whole_seconds()), Some(0));

    // A session cookie at the committed version.
    let session = res.cookie_value(SESSION_COOKIE);
    let payload = verify_session(&f.state.secret, &session, unix_now(), 0)
        .expect("a valid version-0 session");
    assert!(payload.exp > unix_now());
    // The version is what makes it revocable: the same cookie is refused once the version moves.
    assert!(verify_session(&f.state.secret, &session, unix_now(), 1).is_none());

    // The instance is now configured: setup is closed to anonymous callers.
    assert_eq!(f.setup(setup_body()).await.status, StatusCode::FORBIDDEN);
    assert_eq!(f.qr(Some(&token)).await.status, StatusCode::UNAUTHORIZED);
}

/// A committed enrollment is gone, so replaying its code and its cookie mints no second session.
///
/// This is not the replay protection: the second confirm is refused in `enrollment_for` because the
/// commit removed the record, before the code is looked at at all. The replay branch itself is
/// `a_spent_step_is_refused_as_a_replay_and_commits_nothing`, which seeds a spent step against a live
/// enrollment. What this pins is the narrower claim its assertions can actually fail on: one code, one
/// enrollment, one session.
#[actix_web::test]
async fn a_committed_enrollment_mints_no_second_session() {
    let f = Fixture::new().await;
    let started = f.setup(setup_body()).await;
    let token = started.cookie_value(SETUP_COOKIE);
    let code = f.code();

    let first = f.confirm(Some(&token), &code).await;
    assert_eq!(first.status, StatusCode::OK);
    let session = first.cookie_value(SESSION_COOKIE);

    let again = f.confirm(Some(&token), &code).await;
    assert_eq!(again.status, StatusCode::UNAUTHORIZED, "{}", again.text());
    assert!(
        !again.has_cookie(SESSION_COOKIE),
        "a second session from one code"
    );

    // The first session is the one that survives, and it is the only one.
    let payload = verify_session(&f.state.secret, &session, unix_now(), 0)
        .expect("the first confirm's session is still valid");
    assert!(payload.exp > unix_now());
}

/// A correct code whose step is already spent is refused as `otp_replayed`, not as a wrong code, and
/// it must not commit. The step is seeded rather than spent through a first confirm, because a
/// successful confirm consumes the enrollment — this pins the branch Task 4's login relies on being
/// distinguishable from "wrong password".
#[actix_web::test]
async fn a_spent_step_is_refused_as_a_replay_and_commits_nothing() {
    let f = Fixture::new().await;
    let started = f.setup(setup_body()).await;
    let token = started.cookie_value(SETUP_COOKIE);

    // Pretend this very step was already accepted: exactly the state a replayed code meets.
    let step = unix_now().max(0) as u64 / 30;
    f.state
        .store
        .set_str("meta:admin_last_totp_step", &step.to_string())
        .expect("seed the spent step");

    let res = f.confirm(Some(&token), &f.code()).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{}", res.text());
    assert_eq!(res.error_code(), "otp_replayed");
    assert!(!res.has_cookie(SESSION_COOKIE));
    assert_eq!(
        f.stored_settings().client_id,
        "",
        "a replay must not commit"
    );
    assert_eq!(f.state.store.admin_secret().unwrap(), None);
    assert!(f.pending_exists(), "a replay leaves the enrollment open");

    // A code from a later step is still accepted, so the refusal was about the step, not the secret.
    assert_eq!(
        f.confirm(Some(&token), &code_at(step + 1, &f.pending().secret))
            .await
            .status,
        StatusCode::OK
    );
}

/// A pending record belonging to another flow (Task 5's migration/reset/recovery) must not be
/// confirmable through the first-run door, even with the right code and the right cookie.
#[actix_web::test]
async fn an_enrollment_of_another_kind_is_not_the_setup_one() {
    let f = Fixture::new().await;
    let token = "a-token-nobody-else-holds";
    let secret = nubeshelf::admin::new_secret();
    nubeshelf::admin::store_pending(
        &f.state.store,
        &nubeshelf::admin::PendingEnrollment {
            kind: nubeshelf::admin::EnrollmentKind::Migration,
            secret: secret.clone(),
            token_hash: nubeshelf::admin::hash_token(&f.state.secret, token),
            expires_at: unix_now() + ENROLLMENT_TTL,
            session_version: 0,
            settings: None,
        },
    )
    .expect("stage a migration enrollment");

    // The cookie is valid, so this is not an authentication failure on the token — it is the wrong door.
    assert_eq!(f.qr(Some(token)).await.status, StatusCode::UNAUTHORIZED);
    let res = f.confirm(Some(token), &code_for(&secret)).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{}", res.text());
    assert_eq!(res.error_code(), "unauthorized");
    assert_eq!(f.stored_settings().client_id, "");
    assert_eq!(f.state.store.admin_secret().unwrap(), None);
}

/// A staged `redirectUri` that Microsoft could never accept is rejected at the start, before
/// anything is written — the same rule `PUT /api/settings` applies.
#[actix_web::test]
async fn an_invalid_redirect_uri_is_rejected_before_anything_is_staged() {
    let f = Fixture::new().await;
    let mut body = setup_body();
    body["redirectUri"] = json!("http://drive.example/api/auth/callback");

    let res = f.setup(body).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.text());
    assert_eq!(res.error_code(), "bad_request");
    assert!(
        !f.pending_exists(),
        "a rejected body must not stage an enrollment"
    );
    assert!(!res.has_cookie(SETUP_COOKIE));
}

#[actix_web::test]
async fn setup_rejects_an_invalid_root_path_before_staging() {
    let f = Fixture::new().await;
    let mut bad = setup_body();
    bad["rootPath"] = json!("/a//b");
    let res = f.setup(bad).await;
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
    assert!(
        !f.pending_exists(),
        "rejected setup must not stage an enrollment"
    );
}

#[actix_web::test]
async fn setup_stages_and_commits_the_root_path() {
    let f = Fixture::new().await;
    let mut body = setup_body();
    body["rootPath"] = json!("/Media");
    let started = f.setup(body).await;
    assert!(
        started.status.is_success(),
        "start failed: {}",
        started.text()
    );
    let cookie = started.cookie_value(SETUP_COOKIE);
    let confirmed = f.confirm(Some(&cookie), &f.code()).await;
    assert!(
        confirmed.status.is_success(),
        "confirm failed: {}",
        confirmed.text()
    );
    assert_eq!(f.stored_settings().root_path, "/media");
}

/// Setup no longer takes a site password: the field is gone from the contract, and sending one must
/// not smuggle a password into the staged settings.
#[actix_web::test]
async fn setup_ignores_a_site_password_field() {
    let f = Fixture::new().await;
    let mut body = setup_body();
    body["sitePassword"] = json!("smuggled");

    let started = f.setup(body).await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.text());
    let staged = f.pending().settings.clone().expect("staged settings");
    assert_eq!(
        staged.site_password, "",
        "setup must not stage a site password"
    );
    assert!(staged.public_access);

    let token = started.cookie_value(SETUP_COOKIE);
    assert_eq!(
        f.confirm(Some(&token), &f.code()).await.status,
        StatusCode::OK
    );
    assert_eq!(f.stored_settings().site_password, "");
}

/// The legacy site password is deleted as part of the commit, so an instance that somehow had one
/// cannot stay private behind a password nobody can log in with.
#[actix_web::test]
async fn confirm_removes_a_legacy_site_password() {
    let f = Fixture::new().await;
    f.state
        .store
        .set_str("meta:site_password", "legacy-pw")
        .expect("seed a legacy password");

    let started = f.setup(setup_body()).await;
    let token = started.cookie_value(SETUP_COOKIE);
    assert_eq!(
        f.confirm(Some(&token), &f.code()).await.status,
        StatusCode::OK
    );

    assert_eq!(
        f.state.store.get_str("meta:site_password").unwrap(),
        None,
        "the legacy password key must be removed by the commit"
    );
    assert_eq!(f.stored_settings().site_password, "");
    assert!(f.stored_settings().public_access);
}

/// Missing body fields default instead of failing the extractor, and an unknown stream mode falls
/// back to redirect — the same lenient shape as before, now applied to the staged settings.
#[actix_web::test]
async fn missing_body_fields_default_in_the_staged_settings() {
    let f = Fixture::new().await;
    let res = f.setup(json!({ "clientId": CLIENT_ID })).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());

    let staged = f.pending().settings.clone().expect("staged settings");
    assert_eq!(staged.client_id, CLIENT_ID);
    assert_eq!(staged.client_secret, "");
    assert_eq!(staged.redirect_uri, "");
    assert_eq!(staged.tenant, "organizations");
    assert_eq!(staged.site_logo, "");
    assert!(matches!(staged.stream_mode, StreamMode::Redirect));

    let token = res.cookie_value(SETUP_COOKIE);
    assert_eq!(
        f.confirm(Some(&token), &f.code()).await.status,
        StatusCode::OK
    );
    let stored = f.stored_settings();
    assert_eq!(stored.client_secret, "");
    assert_eq!(stored.tenant, "organizations");
    assert!(matches!(stored.stream_mode, StreamMode::Redirect));
}

/// A blank `clientSecret` means "keep", exactly as in `PUT /api/settings`. On a virgin install there
/// is nothing to keep, so the rule is only observable on the re-run path: stage, cancel, and stage
/// again after a secret exists is not reachable here, so the assertion is that a blank secret in the
/// staged record stays blank rather than becoming something invented.
#[actix_web::test]
async fn a_blank_client_secret_is_kept_not_invented() {
    let f = Fixture::new().await;
    let mut body = setup_body();
    body["clientSecret"] = json!("");
    let started = f.setup(body).await;
    assert_eq!(started.status, StatusCode::OK);
    assert_eq!(f.pending().settings.clone().unwrap().client_secret, "");

    let token = started.cookie_value(SETUP_COOKIE);
    assert_eq!(
        f.confirm(Some(&token), &f.code()).await.status,
        StatusCode::OK
    );
    assert_eq!(f.stored_settings().client_secret, "");
}

/// An empty `clientId` is still the one field setup refuses outright, and it refuses before staging.
#[actix_web::test]
async fn setup_without_client_id_is_rejected() {
    let f = Fixture::new().await;
    let mut body = setup_body();
    body["clientId"] = json!("");

    let res = f.setup(body).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.error_code(), "bad_request");
    assert!(
        !res.json()["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .is_empty()
    );
    assert!(!f.pending_exists());
    assert_eq!(f.stored_settings().client_id, "");
}

/// An unknown stream mode is not an error here: it falls back to redirect, as it always did.
#[actix_web::test]
async fn an_unknown_stream_mode_falls_back_to_redirect() {
    let f = Fixture::new().await;
    let mut body = setup_body();
    body["streamMode"] = json!("hls");
    body["tenant"] = json!("");
    let started = f.setup(body).await;
    assert_eq!(started.status, StatusCode::OK);

    let staged = f.pending().settings.clone().unwrap();
    assert!(matches!(staged.stream_mode, StreamMode::Redirect));
    assert_eq!(staged.tenant, "organizations");
}

// ============================================================================================
// One enrollment at a time
// ============================================================================================

/// At most one pending enrollment may exist, and a newcomer cannot replace it. The first browser keeps
/// its QR; a second browser — or the same browser re-submitting the form — is told to wait. Silently
/// swapping the secret would strand the first browser in front of a code that no longer works.
#[actix_web::test]
async fn a_second_browser_cannot_replace_a_live_enrollment() {
    let f = Fixture::new().await;
    let first = f.setup_as(peer(1), None, setup_body()).await;
    assert_eq!(first.status, StatusCode::OK);
    let token = first.cookie_value(SETUP_COOKIE);
    let secret = f.pending().secret;
    let qr = first.json()["qrDataUrl"].as_str().unwrap().to_string();

    // A different browser, with no cookie at all, trying to install its own credentials.
    let mut hijack = setup_body();
    hijack["clientId"] = json!("attacker-client-id");
    hijack["clientSecret"] = json!("attacker-secret");
    let second = f.setup_as(peer(2), None, hijack).await;
    assert_eq!(second.status, StatusCode::CONFLICT, "{}", second.text());
    assert_eq!(second.error_code(), "enrollment_in_progress");
    assert!(
        !second.has_cookie(SETUP_COOKIE),
        "the newcomer must not get a token"
    );

    // The same browser re-submitting the wizard gets the same answer, and keeps its own QR.
    let again = f.setup_as(peer(1), Some(&token), setup_body()).await;
    assert_eq!(again.status, StatusCode::CONFLICT);
    assert_eq!(again.error_code(), "enrollment_in_progress");

    // Nothing was replaced: same secret, same staged settings.
    assert_eq!(f.pending().secret, secret);
    assert_eq!(
        f.pending().settings.clone().unwrap().client_id,
        CLIENT_ID,
        "a rejected start must not restage anything"
    );

    // The first browser can still read its QR and still confirm.
    let qr_again = f.qr_as(peer(3), Some(&token)).await;
    assert_eq!(qr_again.status, StatusCode::OK);
    assert_eq!(
        qr_again.json()["qrDataUrl"].as_str().unwrap(),
        qr,
        "the first browser still reads its own QR"
    );
    assert_eq!(
        f.confirm_as(peer(1), Some(&token), &f.code()).await.status,
        StatusCode::OK
    );
}

/// Cancelling an enrollment clears both the record and the cookie, and opens the way for a fresh one.
#[actix_web::test]
async fn delete_cancels_the_enrollment_and_allows_a_fresh_start() {
    let f = Fixture::new().await;

    // Nothing is pending, so there is nothing to cancel.
    assert_eq!(f.cancel(None).await.status, StatusCode::UNAUTHORIZED);

    let started = f.setup(setup_body()).await;
    let token = started.cookie_value(SETUP_COOKIE);
    let secret = f.pending().secret;

    let cancelled = f.cancel(Some(&token)).await;
    assert_eq!(cancelled.status, StatusCode::OK, "{}", cancelled.text());
    assert_eq!(cancelled.json(), json!({ "ok": true }));
    cancelled.no_store();
    assert!(!f.pending_exists(), "the pending record must be gone");
    let cleared = cancelled.cookie(SETUP_COOKIE).expect("clearing cookie");
    assert_eq!(cleared.value(), "");
    assert_eq!(cleared.max_age().map(|age| age.whole_seconds()), Some(0));

    // The old token is now worthless, and the instance is still unconfigured.
    assert_eq!(f.qr(Some(&token)).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(f.stored_settings().client_id, "");
    assert_eq!(f.state.store.admin_secret().unwrap(), None);

    // A fresh start works, with a different secret and a different token.
    let fresh = f.setup(setup_body()).await;
    assert_eq!(fresh.status, StatusCode::OK, "{}", fresh.text());
    assert_ne!(
        f.pending().secret,
        secret,
        "a cancelled enrollment must not reuse its secret"
    );
    assert_ne!(fresh.cookie_value(SETUP_COOKIE), token);
}

// ============================================================================================
// Expiry fails closed
// ============================================================================================

/// An expired enrollment must not be confirmable and must not write settings: the point of the
/// deadline is that an abandoned enrollment cannot be revived later by whoever finds the cookie.
#[actix_web::test]
async fn an_expired_enrollment_cannot_be_confirmed() {
    let f = Fixture::new().await;
    let started = f.setup(setup_body()).await;
    let token = started.cookie_value(SETUP_COOKIE);
    let code = f.code();

    f.expire_pending();

    let res = f.confirm(Some(&token), &code).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{}", res.text());
    assert_eq!(res.error_code(), "enrollment_expired");
    assert!(
        !res.has_cookie(SESSION_COOKIE),
        "an expired enrollment must not mint a session"
    );

    assert_eq!(
        f.stored_settings().client_id,
        "",
        "an expired enrollment must not write settings"
    );
    assert_eq!(f.state.store.admin_secret().unwrap(), None);
    // Expired records are cleaned up on read, so the key does not linger.
    assert!(
        !f.pending_exists(),
        "an expired record is removed when it is read"
    );

    // With nothing pending, the same cookie is now simply not an enrollment.
    assert_eq!(
        f.confirm(Some(&token), &code).await.error_code(),
        "unauthorized"
    );
}

/// The QR endpoint honours the same deadline, and cleans up the same way.
#[actix_web::test]
async fn an_expired_enrollment_has_no_qr() {
    let f = Fixture::new().await;
    let started = f.setup(setup_body()).await;
    let token = started.cookie_value(SETUP_COOKIE);

    f.expire_pending();

    let res = f.qr(Some(&token)).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{}", res.text());
    assert_eq!(res.error_code(), "enrollment_expired");
    assert!(!f.pending_exists());
    assert_eq!(f.stored_settings().client_id, "");
}

/// Expiry is what releases a stranded enrollment: once it has passed, a new one may start.
#[actix_web::test]
async fn an_expired_enrollment_can_be_replaced() {
    let f = Fixture::new().await;
    let first = f.setup(setup_body()).await;
    let secret = f.pending().secret;

    f.expire_pending();
    let second = f.setup(setup_body()).await;
    assert_eq!(second.status, StatusCode::OK, "{}", second.text());
    assert_ne!(f.pending().secret, secret);

    // The first browser's cookie no longer unlocks anything.
    assert_eq!(
        f.qr(Some(&first.cookie_value(SETUP_COOKIE))).await.status,
        StatusCode::UNAUTHORIZED
    );
}

// ============================================================================================
// Restart, and the rate limit on confirm
// ============================================================================================

/// The pending record lives in sled, so a restart mid-enrollment is not a lost enrollment: the same
/// cookie still unlocks the same QR, and the same code still commits.
#[actix_web::test]
async fn a_pending_enrollment_survives_a_restart() {
    let f = Fixture::new().await;
    let started = f.setup(setup_body()).await;
    let token = started.cookie_value(SETUP_COOKIE);
    let qr = started.json()["qrDataUrl"].as_str().unwrap().to_string();
    let secret = f.pending().secret;
    let code = f.code();

    let f = f.restart().await;

    // Same directory, fresh state: the record and the session secret (which keys the token hash) both
    // came back from disk.
    assert_eq!(f.pending().secret, secret);
    let again = f.qr(Some(&token)).await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.text());
    assert_eq!(again.json()["qrDataUrl"].as_str().unwrap(), qr);

    let confirmed = f.confirm(Some(&token), &code).await;
    assert_eq!(confirmed.status, StatusCode::OK, "{}", confirmed.text());
    assert_eq!(f.stored_settings().client_id, CLIENT_ID);
    assert_eq!(
        f.state.store.admin_secret().unwrap().as_deref(),
        Some(secret.as_str())
    );
    assert!(confirmed.has_cookie(SESSION_COOKIE));
}

/// Confirm is an authentication endpoint, so it is rate limited on the directly-connected address:
/// five wrong codes and the sixth attempt is refused before the code is even checked.
#[actix_web::test]
async fn confirm_is_rate_limited_per_ip() {
    let f = Fixture::new().await;
    let started = f.setup(setup_body()).await;
    let token = started.cookie_value(SETUP_COOKIE);
    let from = peer(9);

    for attempt in 1..=5 {
        let res = f.confirm_as(from, Some(&token), "000000").await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED, "attempt {attempt}");
    }

    // The sixth attempt is refused without checking the credential — even with a *correct* code.
    let blocked = f.confirm_as(from, Some(&token), &f.code()).await;
    assert_eq!(
        blocked.status,
        StatusCode::TOO_MANY_REQUESTS,
        "{}",
        blocked.text()
    );
    assert_eq!(blocked.error_code(), "rate_limited");
    assert!(!blocked.has_cookie(SESSION_COOKIE));
    assert_eq!(
        f.stored_settings().client_id,
        "",
        "a rate-limited attempt commits nothing"
    );

    // The limit is per address, so another browser on another address is unaffected.
    let other = f.confirm_as(peer(10), Some(&token), &f.code()).await;
    assert_eq!(other.status, StatusCode::OK, "{}", other.text());
}

/// A success clears the address's failures, so a user who mistyped a few times and then got it right
/// is not left one failure short of the limit on their next enrollment.
///
/// The clearing is observed on the limiter rather than through the endpoint: a confirm after the
/// success never reaches `record_failure`, because the success consumed the enrollment and a confirm
/// without one is refused inside `enrollment_for`, before the code is even checked. Counting four
/// more failures the way the handler counts them is therefore the only way this can fail when
/// `record_success` is removed — with it, four is below the limit; without it, the four from before the
/// success are still there and the fifth blocks.
#[actix_web::test]
async fn a_successful_confirm_clears_the_failures() {
    let f = Fixture::new().await;
    let started = f.setup(setup_body()).await;
    let token = started.cookie_value(SETUP_COOKIE);
    let from = peer(11);
    let scope = from.ip().to_string();

    for _ in 0..4 {
        assert_eq!(
            f.confirm_as(from, Some(&token), "000000").await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        f.confirm_as(from, Some(&token), &f.code()).await.status,
        StatusCode::OK
    );

    // Four more mistyped codes would leave this address one short of the limit if the record had been
    // cleared, and at the limit if it had not.
    for _ in 0..4 {
        f.state.auth_rate_limiter.record_failure(&scope, unix_now());
    }
    assert!(
        f.state.auth_rate_limiter.allow_attempt(&scope, unix_now()),
        "a cleared record must restart the count from zero"
    );
}

/// The limiter keys on the peer address, never on `X-Forwarded-For`, which a caller controls entirely.
#[actix_web::test]
async fn the_rate_limit_ignores_a_forged_forwarded_header() {
    let f = Fixture::new().await;
    let started = f.setup(setup_body()).await;
    let token = started.cookie_value(SETUP_COOKIE);
    let from = peer(12);

    for _ in 0..5 {
        let res = f
            .send(
                with_peer(
                    with_setup(
                        test::TestRequest::post()
                            .uri("/api/setup/confirm")
                            .set_json(json!({ "code": "000000" })),
                        Some(&token),
                    ),
                    from,
                )
                .insert_header(("x-forwarded-for", "198.51.100.7")),
            )
            .await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    }

    // Same peer address, a different forged header: still blocked, because the header is not the scope.
    let blocked = f
        .send(
            with_peer(
                with_setup(
                    test::TestRequest::post()
                        .uri("/api/setup/confirm")
                        .set_json(json!({ "code": f.code() })),
                    Some(&token),
                ),
                from,
            )
            .insert_header(("x-forwarded-for", "198.51.100.8")),
        )
        .await;
    assert_eq!(blocked.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(blocked.error_code(), "rate_limited");
}

// ============================================================================================
// Setup is closed once the instance is configured
// ============================================================================================

/// Once an enrollment has been committed the setup route is shut: a later caller cannot rewrite the
/// Azure credentials, which is the guarantee the old password gate gave by other means.
#[actix_web::test]
async fn setup_is_closed_once_the_instance_is_configured() {
    let f = Fixture::new().await;
    assert!(f.enroll().await.status.is_success());

    let mut hijack = setup_body();
    hijack["clientId"] = json!("attacker-client-id");
    let res = f.setup(hijack).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.text());
    assert_eq!(res.error_code(), "unauthorized");
    assert!(
        !f.pending_exists(),
        "a refused start must not stage anything"
    );
    assert_eq!(f.stored_settings().client_id, CLIENT_ID);

    // A session cookie alone does not reopen it either: setup is a first-run route.
    let session = nubeshelf::web::cookies::sign_session(&f.state.secret, unix_now() + 60, 0);
    let with_session = f
        .send(with_session(
            test::TestRequest::post()
                .uri("/api/setup")
                .set_json(setup_body()),
            Some(&session),
        ))
        .await;
    assert_eq!(with_session.status, StatusCode::FORBIDDEN);
    assert_eq!(f.stored_settings().client_id, CLIENT_ID);
}

/// A start that is already blocked on the settings lock when a commit publishes its settings must be
/// refused, not answered with a second enrollment.
///
/// This is the start half of the Critical race. The gate used to be read *before* the settings lock
/// was taken, so a `POST /api/setup` that arrived while a confirm was committing passed the gate on the
/// old (virgin) view, waited for the lock, and then staged its own enrollment on the instance the
/// commit had just configured. The response future is polled here rather than simply awaited, so the
/// test controls the window exactly: the handler runs as far as the lock and parks, the commit
/// publishes its settings, and only then does the handler proceed. A gate read before the lock stages
/// an enrollment and answers 200; a gate read after it is refused.
#[actix_web::test]
async fn a_start_blocked_on_the_settings_lock_sees_the_commit_that_beat_it() {
    let f = Fixture::new().await;
    let state = f.state.clone();
    let app = test::init_service(
        App::new().configure(move |cfg| nubeshelf::configure_app(cfg, state.clone())),
    )
    .await;

    let guard = f.state.settings_write.lock().await;
    let request = with_peer(
        test::TestRequest::post()
            .uri("/api/setup")
            .set_json(setup_body()),
        peer(13),
    )
    .to_request();
    let response = test::call_service(&app, request);
    tokio::pin!(response);
    for poll in 0..64 {
        assert!(
            futures_util::poll!(response.as_mut()).is_pending(),
            "the start finished on poll {poll} while the settings lock was held"
        );
    }

    // The commit the start is racing publishes its settings before it releases the lock.
    f.state.settings.write().await.client_id = "committed-client-id".to_string();
    drop(guard);

    let res = response.await;
    assert_eq!(
        res.status(),
        StatusCode::FORBIDDEN,
        "a configured instance must refuse the start"
    );
    assert!(
        !f.pending_exists(),
        "the start staged a second enrollment on an instance the commit had just configured"
    );
}

/// A live enrollment on an instance that is already configured must not be confirmable.
///
/// This is the state the virgin gate exists to make unreachable. The gate read the in-memory settings
/// *before* taking the settings lock, so a start that arrived while a confirm was committing passed the
/// gate, waited for the lock, and staged a second enrollment on an instance the confirm had just
/// configured — with its own secret, its own QR and its own cookie. Confirming it then wrote the
/// attacker's `clientId`, tenant and `redirectUri` over the committed ones and replaced the admin's
/// second factor, which is a full takeover from one unauthenticated request.
///
/// Building that state directly is what makes this test deterministic: the race cannot be scheduled,
/// but what it leaves behind can.
#[actix_web::test]
async fn a_pending_enrollment_on_a_configured_instance_cannot_be_confirmed() {
    let f = Fixture::new().await;
    assert!(f.enroll().await.status.is_success());
    let committed = f.stored_settings();
    let committed_secret = f
        .state
        .store
        .admin_secret()
        .unwrap()
        .expect("the enrollment committed a secret");
    // The raced confirm lands some time after the legitimate commit, so the committed step is behind
    // the window the second enrollment's code is checked against. Without that, the second code would
    // be refused as a replay and this test would pass for the wrong reason.
    let step = unix_now().max(0) as u64 / 30;
    f.state
        .store
        .set_str("meta:admin_last_totp_step", &(step - 5).to_string())
        .expect("age the spent step");

    let token = "an-enrollment-nobody-committed";
    let secret = nubeshelf::admin::new_secret();
    nubeshelf::admin::store_pending(
        &f.state.store,
        &PendingEnrollment {
            kind: nubeshelf::admin::EnrollmentKind::Setup,
            secret: secret.clone(),
            token_hash: nubeshelf::admin::hash_token(&f.state.secret, token),
            expires_at: unix_now() + ENROLLMENT_TTL,
            session_version: 0,
            settings: Some(Settings {
                client_id: "attacker-client-id".to_string(),
                tenant: "attacker-tenant".to_string(),
                redirect_uri: "https://attacker.example/api/auth/callback".to_string(),
                ..Settings::default()
            }),
        },
    )
    .expect("stage the enrollment the race leaves behind");

    // The code is correct: this is refused because the instance is configured, not because the
    // credential was wrong.
    let res = f.confirm(Some(token), &code_for(&secret)).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.text());
    assert_eq!(res.error_code(), "unauthorized");
    assert!(
        !res.has_cookie(SESSION_COOKIE),
        "a refused confirm mints no session"
    );

    assert_eq!(
        f.stored_settings(),
        committed,
        "the committed settings were rewritten"
    );
    assert_eq!(
        f.state.store.admin_secret().unwrap().as_deref(),
        Some(committed_secret.as_str()),
        "the committed second factor was replaced"
    );
    assert_eq!(
        f.state.store.session_version().unwrap(),
        0,
        "the committed session version moved"
    );
}

/// A confirm body without a code is not a valid code: refused, and the enrollment stays open.
#[actix_web::test]
async fn confirm_without_a_code_leaves_the_enrollment_open() {
    let f = Fixture::new().await;
    let started = f.setup(setup_body()).await;
    let token = started.cookie_value(SETUP_COOKIE);

    let res = f
        .send(with_setup(
            test::TestRequest::post()
                .uri("/api/setup/confirm")
                .set_json(json!({})),
            Some(&token),
        ))
        .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{}", res.text());
    assert_eq!(res.error_code(), "unauthorized");
    assert!(f.pending_exists());
    assert_eq!(f.stored_settings().client_id, "");
}

// ============================================================================================
// `/api/config` shape after the gate replacement
// ============================================================================================

/// The whole public landing contract: seven fields, no Azure prefill, and nothing that names a
/// credential. The wizard still reads the form's *defaults* locally (Task 7), because the API no
/// longer hands an anonymous caller the owner's configuration.
#[actix_web::test]
async fn config_defaults_on_a_fresh_install() {
    let f = Fixture::new().await;
    let res = f.send(test::TestRequest::get().uri("/api/config")).await;
    assert_eq!(res.status, StatusCode::OK);

    let body = res.json();
    assert_eq!(body["siteTitle"], "我的网盘");
    assert_eq!(body["siteLogo"], "");
    assert_eq!(body["publicAccess"], true, "a fresh install is public");
    assert_eq!(body["adminConfigured"], false);
    assert_eq!(body["authorized"], false);
    assert_eq!(body["setupRequired"], true);
    assert_eq!(body["migrationRequired"], false);

    let mut keys: Vec<&str> = body
        .as_object()
        .expect("config object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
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
    assert!(
        body.get("prefill").is_none(),
        "an anonymous caller must not receive the Azure prefill"
    );
}

/// A staged enrollment does not make the instance configured: `setupRequired` follows the committed
/// `clientId`, so a browser that walked away from the QR lands on the wizard again, not on /authorize.
#[actix_web::test]
async fn config_still_reports_setup_required_while_an_enrollment_is_pending() {
    let f = Fixture::new().await;
    assert!(f.setup(setup_body()).await.status.is_success());

    let body = f
        .send(test::TestRequest::get().uri("/api/config"))
        .await
        .json();
    assert_eq!(body["setupRequired"], true, "nothing is committed yet");
    assert_eq!(body["adminConfigured"], false, "no secret is committed");
    assert_eq!(body["authorized"], false);
    assert_eq!(body["publicAccess"], true);
}

#[actix_web::test]
async fn config_reports_authorized_once_a_refresh_token_exists() {
    let f = Fixture::new().await;
    f.state
        .store
        .set_str("meta:refresh_token", "refresh-token")
        .expect("seed refresh token");

    let body = f
        .send(test::TestRequest::get().uri("/api/config"))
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
    //   never configured             -> setupRequired    -> /setup (首次初始化向导)
    //   configured, no refresh token -> authorized:false -> 授权引导页 (/authorize)
    //
    // Keying `setupRequired` on `!authorized` collapsed the second row into the first, which made
    // `/authorize` unreachable and dumped an owner who changed their Azure credentials into a
    // first-run wizard whose blank fields *clear* what they just typed.
    let f = Fixture::new().await;

    let body = f
        .send(test::TestRequest::get().uri("/api/config"))
        .await
        .json();
    assert_eq!(body["setupRequired"], true, "no clientId yet: the wizard");
    assert_eq!(body["authorized"], false);

    // Complete the enrollment (a clientId now exists) but do not authorize: the wizard is closed and
    // the authorize page is the screen the guard must show.
    assert!(f.enroll().await.status.is_success());

    let body = f
        .send(test::TestRequest::get().uri("/api/config"))
        .await
        .json();
    assert_eq!(body["authorized"], false, "still no refresh token");
    assert_eq!(
        body["setupRequired"], false,
        "configured: /setup is closed, so the guard lands on /authorize"
    );
    // A committed enrollment leaves the site open and the admin enrolled.
    assert_eq!(body["publicAccess"], true);
    assert_eq!(body["adminConfigured"], true);

    // Authorising changes only `authorized`; the install stays configured.
    f.state
        .store
        .set_str("meta:refresh_token", "refresh-token")
        .expect("seed refresh token");
    let body = f
        .send(test::TestRequest::get().uri("/api/config"))
        .await
        .json();
    assert_eq!(body["authorized"], true);
    assert_eq!(body["setupRequired"], false);
}

#[actix_web::test]
async fn config_reflects_the_committed_setup_values() {
    let f = Fixture::new().await;
    assert!(f.enroll().await.status.is_success());

    let body = f
        .send(test::TestRequest::get().uri("/api/config"))
        .await
        .json();
    assert_eq!(body["siteTitle"], "我的云盘");
    assert_eq!(body["siteLogo"], "/logo.png");
    assert_eq!(body["publicAccess"], true, "setup commits public access");
    assert_eq!(body["adminConfigured"], true);
    assert_eq!(body["authorized"], false);
    assert_eq!(body["setupRequired"], false);
    assert_eq!(body["migrationRequired"], false);
}

/// A committed enrollment leaves the site public, so the drive stays readable without a session — the
/// documented replacement for "no site password means open" — while settings stay admin-only.
#[actix_web::test]
async fn a_committed_instance_is_public_and_reads_open_but_settings_stay_private() {
    let f = Fixture::new().await;
    let confirmed = f.enroll().await;
    assert!(confirmed.status.is_success(), "{}", confirmed.text());
    let session = confirmed.cookie_value(SESSION_COOKIE);

    // `/api/me` names both halves of the read rule; an anonymous caller may read, not administer.
    let me = f.send(test::TestRequest::get().uri("/api/me")).await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(
        me.json(),
        json!({"adminAuthenticated": false, "canRead": true})
    );

    let config = f.send(test::TestRequest::get().uri("/api/config")).await;
    assert_eq!(config.json()["publicAccess"], true);

    // Settings responses carry `no-store` too (spec §5.3): they name the tenant, client id and
    // callback address, which no shared proxy should keep. And they are admin-only now.
    let anonymous = f.send(test::TestRequest::get().uri("/api/settings")).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);

    let settings = f
        .send(
            test::TestRequest::get()
                .uri("/api/settings")
                .cookie(Cookie::new(SESSION_COOKIE, session)),
        )
        .await;
    assert_eq!(settings.status, StatusCode::OK);
    settings.no_store();
    assert_eq!(settings.json()["clientId"], CLIENT_ID);
    assert_eq!(settings.json()["publicAccess"], true);
    assert!(settings.json().get("siteAuthRequired").is_none());

    // `/api/list` reaches Graph, so only its gate is asserted: a public instance must not answer 401.
    let list = f
        .send(test::TestRequest::get().uri("/api/list?path=/"))
        .await;
    assert_ne!(list.status, StatusCode::UNAUTHORIZED, "{}", list.text());
}

#[actix_web::test]
async fn config_never_exposes_the_client_secret() {
    let f = Fixture::new().await;
    assert!(f.enroll().await.status.is_success());

    let res = f.send(test::TestRequest::get().uri("/api/config")).await;
    let body = res.text();
    assert!(!body.contains(CLIENT_SECRET));
    assert!(!body.contains("clientSecret"));
}

// ============================================================================================
// The shared JSON envelope, on the new routes too
// ============================================================================================

#[actix_web::test]
async fn malformed_json_is_reported_as_a_json_envelope() {
    let f = Fixture::new().await;
    let res = f
        .send(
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
    assert!(
        !res.json()["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .is_empty()
    );
}

#[actix_web::test]
async fn wrong_content_type_is_reported_as_a_json_envelope() {
    let f = Fixture::new().await;
    let res = f
        .send(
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
    let res = f.send(test::TestRequest::get().uri("/api/nope")).await;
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
    let res = f
        .send(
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
    let res = f
        .send(test::TestRequest::get().uri("/api/list?path=/a&path=/b"))
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert!(
        res.content_type().starts_with("application/json"),
        "content type was {:?}",
        res.content_type()
    );
    assert_eq!(res.error_code(), "bad_request");
    assert!(
        !res.json()["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .is_empty()
    );
}

#[actix_web::test]
async fn method_mismatch_is_reported_as_a_json_envelope() {
    let f = Fixture::new().await;
    // actix routes a known path with an unknown method into the default service, so this is the
    // same 404 envelope as an unknown path — the key point is that it is JSON, not an empty body.
    for (uri, method) in [
        ("/api/setup", test::TestRequest::put()),
        ("/api/setup/qr", test::TestRequest::post()),
        ("/api/setup/confirm", test::TestRequest::get()),
    ] {
        let res = f.send(method.uri(uri)).await;
        assert!(
            res.status.is_client_error(),
            "{uri}: unexpected status {}",
            res.status
        );
        assert!(
            res.content_type().starts_with("application/json"),
            "{uri}: content type was {:?}",
            res.content_type()
        );
        assert!(!res.error_code().is_empty(), "{uri} returned no error code");
    }
}
