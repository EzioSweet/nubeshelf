//! Legacy-instance migration (spec §5.4) and host-local recovery (spec §5.7).
//!
//! Two flows share the enrollment state machine Task 3 built: `POST /api/admin/migrate` proves
//! ownership with the old site password, and `POST /api/admin/recover` redeems a one-time token
//! minted on the machine itself. Both stage a `PendingEnrollment` behind the `nubeshelf_enroll` cookie
//! and commit *nothing* until `POST /api/admin/enrollment/confirm` accepts a code from the newly
//! generated secret — the same two-phase shape the first-run wizard uses.
//!
//! The third flow, `EnrollmentKind::Reset`, is Task 6's and is covered in `tests/api_admin.rs`. What
//! this suite still pins about it is the boundary: a `Reset` record can be neither read nor confirmed
//! through the enrollment door without the admin session that started it.

use actix_web::cookie::Cookie;
use actix_web::http::StatusCode;
use actix_web::http::header::{self, HeaderMap};
use actix_web::web::Data;
use actix_web::{App, test as web_test};
use nubeshelf::admin::{
    ENROLLMENT_TTL_SECS, EnrollmentKind, PendingEnrollment, RECOVERY_TTL_SECS, hash_token,
    issue_recovery_token, store_pending, totp_for_secret,
};
use nubeshelf::store::{Settings, Store};
use nubeshelf::web::api::unix_now;
use nubeshelf::web::cookies::{sign_session, verify_session};
use nubeshelf::{AppState, build_app_state_with};
use serde_json::{Value, json};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use wiremock::MockServer;

const TENANT: &str = "contoso-tenant";
const CLIENT_ID: &str = "client-id-123";
const CLIENT_SECRET: &str = "client-secret-456";
const REDIRECT_URI: &str = "https://drive.example/api/auth/callback";
/// The legacy site password a pre-TOTP instance protects itself with.
const LEGACY_PASSWORD: &str = "old-password";
/// A fixed, valid Base32 TOTP secret, standing in for an authenticator the owner has lost.
const EXISTING_SECRET: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

const SITE_PASSWORD_KEY: &str = "meta:site_password";
const PENDING_KEY: &str = "meta:pending_enrollment";
const TICKET_KEY: &str = "meta:admin_recovery_ticket";
const SESSION_COOKIE: &str = "session";
/// The cookie name the migration/reset/recovery flows use (spec §5.3).
const ENROLL_COOKIE: &str = "nubeshelf_enroll";
/// The first-run wizard's cookie, which must never unlock these flows.
const SETUP_COOKIE: &str = "nubeshelf_setup";
const QR_PREFIX: &str = "data:image/svg+xml;base64,";

/// A distinct directly-connected peer per use, so one test's failure budget is never another's.
fn peer(n: u8) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, n)), 4321)
}

/// The code a correct authenticator shows during `step`, i.e. at `step * 30` seconds.
fn code_at(step: i64, secret: &str) -> String {
    totp_for_secret(secret)
        .expect("the fixture secret is usable")
        .generate((step * 30) as u64)
        .to_string()
}

fn current_step() -> i64 {
    unix_now().max(0) / 30
}

/// The code a correct authenticator shows right now.
fn code_now(secret: &str) -> String {
    code_at(current_step(), secret)
}

struct Fixture {
    state: Data<AppState>,
    server: MockServer,
    dir: tempfile::TempDir,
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
            dir,
        }
    }

    /// A pre-TOTP instance: Azure credentials and a legacy site password, and deliberately **no**
    /// `meta:public_access` key — the flag is derived from the password, exactly as an upgrade from
    /// the password-only build finds it (spec §5.1).
    async fn seed_legacy(&self) {
        let settings = Settings {
            site_password: LEGACY_PASSWORD.to_string(),
            tenant: TENANT.to_string(),
            client_id: CLIENT_ID.to_string(),
            client_secret: CLIENT_SECRET.to_string(),
            redirect_uri: REDIRECT_URI.to_string(),
            ..Settings::default()
        };
        // `save` writes `meta:site_password` too, so the legacy password is in the store as an
        // upgrade would leave it.
        settings.save(&self.state.store).expect("save settings");
        self.state
            .store
            .del("meta:public_access")
            .expect("no explicit access flag on a legacy instance");
        // The in-memory snapshot the handlers read: loaded the way a restart loads it, so
        // `public_access` is the migrated `false`.
        let loaded = Settings::load(&self.state.store).expect("reload settings");
        assert!(
            !loaded.public_access,
            "a password-protected legacy instance must read as private"
        );
        assert_eq!(loaded.site_password, LEGACY_PASSWORD);
        *self.state.settings.write().await = loaded;
    }

    /// An enrolled instance whose authenticator is lost: a TOTP secret, credentials, and no legacy
    /// password at all.
    async fn seed_enrolled(&self) {
        let settings = Settings {
            tenant: TENANT.to_string(),
            client_id: CLIENT_ID.to_string(),
            client_secret: CLIENT_SECRET.to_string(),
            redirect_uri: REDIRECT_URI.to_string(),
            ..Settings::default()
        };
        settings.save(&self.state.store).expect("save settings");
        *self.state.settings.write().await = settings;
        self.state
            .store
            .set_str("meta:admin_totp_secret", EXISTING_SECRET)
            .expect("seed the admin secret");
    }

    /// Drops the in-process state, runs the recovery CLI, and rebuilds the service over the same
    /// directory — the operator's real sequence, since sled holds an exclusive lock on the data dir.
    fn run_cli_recovery(self) -> (Self, String) {
        let Self { state, server, dir } = self;
        drop(state);
        let token =
            nubeshelf::cli::recovery(dir.path()).expect("the recovery command issues a token");
        let state = build_app_state_with(
            dir.path(),
            nubeshelf::graph::OAuthEndpoints { base: server.uri() },
            format!("{}/v1.0", server.uri()),
            100,
        )
        .expect("rebuild app state");
        (
            Self {
                state: Data::new(state),
                server,
                dir,
            },
            token,
        )
    }

    async fn send(&self, req: web_test::TestRequest) -> Res {
        send(&self.state, req).await
    }

    async fn get(&self, uri: &str) -> Res {
        self.send(web_test::TestRequest::get().uri(uri)).await
    }

    async fn migrate(&self, password: &str) -> Res {
        self.migrate_as(peer(1), password).await
    }

    async fn migrate_as(&self, from: SocketAddr, password: &str) -> Res {
        self.send(
            web_test::TestRequest::post()
                .uri("/api/admin/migrate")
                .peer_addr(from)
                .set_json(json!({ "password": password })),
        )
        .await
    }

    async fn recover(&self, token: &str) -> Res {
        self.recover_as(peer(1), token).await
    }

    async fn recover_as(&self, from: SocketAddr, token: &str) -> Res {
        self.send(
            web_test::TestRequest::post()
                .uri("/api/admin/recover")
                .peer_addr(from)
                .set_json(json!({ "token": token })),
        )
        .await
    }

    async fn enrollment_qr(&self, cookie: Option<&str>, session: Option<&str>) -> Res {
        let req = web_test::TestRequest::get().uri("/api/admin/enrollment");
        let req = with_cookie(req, ENROLL_COOKIE, cookie);
        self.send(with_cookie(req, SESSION_COOKIE, session)).await
    }

    async fn enrollment_confirm(&self, cookie: &str, code: &str) -> Res {
        self.enrollment_confirm_as(peer(1), cookie, code).await
    }

    async fn enrollment_confirm_as(&self, from: SocketAddr, cookie: &str, code: &str) -> Res {
        self.send(
            web_test::TestRequest::post()
                .uri("/api/admin/enrollment/confirm")
                .peer_addr(from)
                .cookie(Cookie::new(ENROLL_COOKIE, cookie.to_string()))
                .set_json(json!({ "code": code })),
        )
        .await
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

    async fn settings_as(&self, session: &str) -> Res {
        self.send(with_cookie(
            web_test::TestRequest::get().uri("/api/settings"),
            SESSION_COOKIE,
            Some(session),
        ))
        .await
    }

    /// The pending record as persisted.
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

    /// The code the new secret's authenticator shows right now.
    fn code(&self) -> String {
        code_now(&self.pending().secret)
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

    fn stored_password_key(&self) -> Option<String> {
        self.state
            .store
            .get_str(SITE_PASSWORD_KEY)
            .expect("read key")
    }

    fn stored_ticket(&self) -> Option<String> {
        self.state.store.get_str(TICKET_KEY).expect("read key")
    }

    /// A recovery token issued the way the CLI issues it, against this instance's store.
    fn issue_token(&self) -> String {
        issue_recovery_token(&self.state.store, &self.state.secret)
            .expect("issue a recovery token")
            .0
    }

    /// A session cookie minted at `ver` — the admin's, or one issued before a revocation.
    fn session_at(&self, ver: u64) -> String {
        sign_session(&self.state.secret, unix_now() + 60, ver)
    }

    fn session(&self) -> String {
        let ver = self.state.store.session_version().expect("session version");
        self.session_at(ver)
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

    /// The enrollment response's two fields, and no third: the secret and the `otpauth://` URI are
    /// never on the wire (spec §5.2).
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
}

fn with_cookie(
    req: web_test::TestRequest,
    name: &str,
    value: Option<&str>,
) -> web_test::TestRequest {
    match value {
        Some(value) => req.cookie(Cookie::new(name.to_string(), value.to_string())),
        None => req,
    }
}

/// One request through a freshly configured app, keeping the status, headers, cookies and body.
async fn send(state: &Data<AppState>, req: web_test::TestRequest) -> Res {
    let state = state.clone();
    let app = web_test::init_service(
        App::new().configure(move |cfg| nubeshelf::configure_app(cfg, state.clone())),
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

// ============================================================================================
// `migrationRequired`, and why the predicate is the legacy password
// ============================================================================================

/// The trigger is a *legacy site password*, not a stored `clientId`: a legacy instance that never
/// wrote one must still be offered the migration, and a virgin install (no clientId either) must
/// still go to the first-run wizard.
#[actix_web::test]
async fn migration_required_keys_on_the_legacy_password_not_the_client_id() {
    let f = Fixture::new().await;

    // A virgin install: no password, no client id, no secret. The wizard is the screen.
    let body = f.get("/api/config").await.json();
    assert_eq!(body["setupRequired"], true);
    assert_eq!(body["migrationRequired"], false);
    assert_eq!(body["adminConfigured"], false);

    // A legacy instance whose client id was never stored — the state the migration predicate must
    // not miss, because it is exactly the instance with no other way in.
    f.state
        .store
        .set_str(SITE_PASSWORD_KEY, LEGACY_PASSWORD)
        .expect("seed a legacy password");
    let body = f.get("/api/config").await.json();
    assert_eq!(
        body["migrationRequired"], true,
        "the password alone is the trigger"
    );
    assert_eq!(body["adminConfigured"], false);
    assert_eq!(
        body["setupRequired"], true,
        "and the wizard is still the landing while nothing is configured"
    );
}

/// A real upgraded instance: configured, private, and not yet enrolled.
#[actix_web::test]
async fn a_legacy_instance_reports_migration_required_and_stays_private() {
    let f = Fixture::new().await;
    f.seed_legacy().await;

    let config = f.get("/api/config").await;
    assert_eq!(config.status, StatusCode::OK);
    let body = config.json();
    assert_eq!(body["migrationRequired"], true);
    assert_eq!(body["adminConfigured"], false);
    assert_eq!(
        body["publicAccess"], false,
        "an upgrade must never widen access"
    );
    assert_eq!(body["setupRequired"], false, "it is configured already");

    // And it really is private: an anonymous read is refused.
    assert_eq!(
        f.get("/api/list?path=/").await.status,
        StatusCode::UNAUTHORIZED
    );
}

// ============================================================================================
// `POST /api/admin/migrate`
// ============================================================================================

/// A wrong legacy password is refused and stages nothing — no record, no cookie — and the refusal is
/// itself metered, so the old password cannot be brute-forced through this door.
#[actix_web::test]
async fn migrate_refuses_a_wrong_password_and_stages_nothing() {
    let f = Fixture::new().await;
    f.seed_legacy().await;

    for wrong in ["", "not-the-password", "OLD-PASSWORD", "old-password "] {
        let res = f.migrate(wrong).await;
        assert_eq!(
            res.status,
            StatusCode::UNAUTHORIZED,
            "password {wrong:?}: {}",
            res.text()
        );
        assert_eq!(res.error_code(), "unauthorized");
        assert!(!res.has_cookie(ENROLL_COOKIE), "password {wrong:?}");
    }
    assert!(
        !f.pending_exists(),
        "a wrong password must not stage a record"
    );
    assert_eq!(f.stored_password_key().as_deref(), Some(LEGACY_PASSWORD));
    assert_eq!(f.state.store.admin_secret().unwrap(), None);
}

/// The correct legacy password stages a migration enrollment and hands back a QR behind the
/// `nubeshelf_enroll` cookie. Nothing is committed yet: the instance still has its old password and no
/// secret at all.
#[actix_web::test]
async fn migrate_stages_a_qr_and_an_enroll_cookie() {
    let f = Fixture::new().await;
    f.seed_legacy().await;

    let res = f.migrate(LEGACY_PASSWORD).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    res.no_store();
    let (_, expires_at) = res.enrollment();
    assert!(
        (unix_now() + ENROLLMENT_TTL_SECS - 5..=unix_now() + ENROLLMENT_TTL_SECS)
            .contains(&expires_at),
        "expiresAt {expires_at} is not the pending deadline"
    );

    // The cookie: HttpOnly, Lax, path=/, and it dies with the pending record.
    let cookie = res.cookie(ENROLL_COOKIE).expect("nubeshelf_enroll cookie");
    assert_eq!(cookie.http_only(), Some(true));
    assert_eq!(cookie.same_site(), Some(actix_web::cookie::SameSite::Lax));
    assert_eq!(cookie.path(), Some("/"));
    assert_eq!(
        cookie.max_age().map(|age| age.whole_seconds()),
        Some(ENROLLMENT_TTL_SECS)
    );
    assert!(!res.has_cookie(SESSION_COOKIE), "no session before confirm");

    // Neither the new secret nor the `otpauth://` URI may appear anywhere in the answer.
    let text = res.text();
    assert!(!text.contains("otpauth"), "the otpauth URI leaked");
    assert!(
        !text.contains(LEGACY_PASSWORD),
        "the old password was echoed"
    );

    // The staged record: a migration, no settings (only setup carries those), and the hash of the
    // cookie token instead of the token.
    let pending = f.pending();
    assert!(!text.contains(&pending.secret), "the staged secret leaked");
    assert_eq!(pending.kind, EnrollmentKind::Migration);
    assert_eq!(pending.settings, None);
    assert!(pending.expires_at > unix_now());
    assert_eq!(
        pending.token_hash,
        hash_token(&f.state.secret, &res.cookie_value(ENROLL_COOKIE))
    );
    assert_eq!(f.state.store.admin_secret().unwrap(), None);
    assert_eq!(f.state.store.session_version().unwrap(), 0);
    assert_eq!(f.stored_password_key().as_deref(), Some(LEGACY_PASSWORD));

    // A second browser cannot take the slot over; the password is right, so this is a conflict
    // rather than a refusal.
    let again = f.migrate_as(peer(2), LEGACY_PASSWORD).await;
    assert_eq!(again.status, StatusCode::CONFLICT, "{}", again.text());
    assert_eq!(again.error_code(), "enrollment_in_progress");
    assert_eq!(
        f.pending().secret,
        pending.secret,
        "the live record keeps its secret"
    );
}

/// The migration QR is re-readable by the browser that started it, and by nobody else.
#[actix_web::test]
async fn the_migration_qr_is_readable_only_by_its_own_browser() {
    let f = Fixture::new().await;
    f.seed_legacy().await;
    let started = f.migrate(LEGACY_PASSWORD).await;
    let token = started.cookie_value(ENROLL_COOKIE);

    assert_eq!(
        f.enrollment_qr(None, None).await.status,
        StatusCode::UNAUTHORIZED
    );
    let wrong = f.enrollment_qr(Some("not-the-token"), None).await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong.error_code(), "unauthorized");

    // The first-run wizard's cookie is a different door and stays shut.
    let via_setup = f
        .send(with_cookie(
            web_test::TestRequest::get().uri("/api/admin/enrollment"),
            SETUP_COOKIE,
            Some(&token),
        ))
        .await;
    assert_eq!(via_setup.status, StatusCode::UNAUTHORIZED);

    let again = f.enrollment_qr(Some(&token), None).await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.text());
    again.no_store();
    let (qr, expires_at) = again.enrollment();
    assert_eq!(qr, started.json()["qrDataUrl"].as_str().unwrap());
    assert_eq!(expires_at, started.json()["expiresAt"].as_i64().unwrap());
}

/// A wrong code commits nothing and keeps the legacy password, so the owner can retype the next code
/// — and the instance is still exactly where it was.
#[actix_web::test]
async fn a_wrong_confirm_code_keeps_the_legacy_password() {
    let f = Fixture::new().await;
    f.seed_legacy().await;
    let token = f.migrate(LEGACY_PASSWORD).await.cookie_value(ENROLL_COOKIE);
    let secret = f.pending().secret;

    for code in ["000000", "12345", "abcdef", ""] {
        let res = f.enrollment_confirm(&token, code).await;
        assert_eq!(
            res.status,
            StatusCode::UNAUTHORIZED,
            "code {code:?}: {}",
            res.text()
        );
        assert_eq!(res.error_code(), "unauthorized", "code {code:?}");
        assert!(!res.has_cookie(SESSION_COOKIE), "code {code:?}");
    }

    assert_eq!(f.stored_password_key().as_deref(), Some(LEGACY_PASSWORD));
    assert_eq!(f.state.store.admin_secret().unwrap(), None);
    assert_eq!(f.state.store.session_version().unwrap(), 0);
    assert_eq!(f.state.store.last_totp_step().unwrap(), 0);
    assert!(
        f.pending_exists(),
        "a wrong code leaves the enrollment open"
    );
    assert_eq!(f.pending().secret, secret);
}

/// The commit: a new secret and a bumped session version replace the password, and the session
/// cookie minted for the response carries the *new* version — so every cookie issued before the
/// migration stops working.
#[actix_web::test]
async fn confirm_migrates_to_totp_and_revokes_older_sessions() {
    let f = Fixture::new().await;
    f.seed_legacy().await;
    // Well-formed and current at the version the instance is on, so the refusal asserted below can
    // only be about the version the migration commits — not about a malformed cookie.
    let stale = f.session_at(0);
    assert!(
        verify_session(&f.state.secret, &stale, unix_now(), 0).is_some(),
        "the fixture cookie must be a valid version-0 session"
    );

    let started = f.migrate(LEGACY_PASSWORD).await;
    let token = started.cookie_value(ENROLL_COOKIE);
    let secret = f.pending().secret;

    let res = f.enrollment_confirm(&token, &code_now(&secret)).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(res.json(), json!({ "ok": true }));
    res.no_store();
    assert!(
        res.cookie(ENROLL_COOKIE)
            .is_some_and(|cookie| cookie.value().is_empty()),
        "the enrollment cookie is cleared"
    );

    // The new second factor, at the next version, with the spent step recorded.
    assert_eq!(
        f.state.store.admin_secret().unwrap().as_deref(),
        Some(&*secret)
    );
    assert_eq!(f.state.store.session_version().unwrap(), 1);
    assert!(f.state.store.last_totp_step().unwrap() > 0);
    assert_eq!(
        f.stored_password_key(),
        None,
        "the legacy password key must be gone, not merely empty"
    );
    assert!(!f.pending_exists());

    // The private-instance flag is materialised: deleting the password would otherwise make
    // `Settings::load` derive "public" and silently open a site that was closed.
    assert!(
        !f.stored_settings().public_access,
        "the migration must not widen access"
    );
    assert_eq!(f.stored_settings().site_password, "");
    assert_eq!(
        f.get("/api/config").await.json()["migrationRequired"],
        false
    );

    // The response's session is minted at the new version …
    let session = res.cookie_value(SESSION_COOKIE);
    assert!(
        verify_session(&f.state.secret, &session, unix_now(), 1).is_some(),
        "the minted session must carry the committed version"
    );
    assert_eq!(f.settings_as(&session).await.status, StatusCode::OK);
    // … and a cookie from the previous version is refused.
    assert_eq!(
        f.settings_as(&stale).await.status,
        StatusCode::UNAUTHORIZED,
        "a pre-migration session must be revoked"
    );

    // The new authenticator works for logging in, one step ahead of the step the confirm spent.
    let login = f
        .login(peer(7), &code_at(current_step() + 1, &secret))
        .await;
    assert_eq!(login.status, StatusCode::OK, "{}", login.text());
}

/// The legacy password is gone for good: removed by the commit on disk *and* blanked in the in-memory
/// snapshot, so a settings write afterwards cannot write the old credential back.
///
/// `Settings::save` emits all nine keys, including `meta:site_password`, so a stale in-memory copy
/// would put the old password back on disk — a credential nobody can log in with, but one that
/// `Settings::load` still derives `public_access` from when `meta:public_access` is missing. The
/// migration therefore materialises that flag as part of the same batch, and this pins both halves:
/// the password value never returns, and the site stays private either way.
#[actix_web::test]
async fn a_settings_save_after_migration_does_not_resurrect_the_password() {
    let f = Fixture::new().await;
    f.seed_legacy().await;
    let token = f.migrate(LEGACY_PASSWORD).await.cookie_value(ENROLL_COOKIE);
    let secret = f.pending().secret;
    let confirmed = f.enrollment_confirm(&token, &code_now(&secret)).await;
    assert_eq!(confirmed.status, StatusCode::OK, "{}", confirmed.text());
    let session = confirmed.cookie_value(SESSION_COOKIE);

    // The in-memory snapshot must already be passwordless, and must still say "private": the public
    // flag was materialised, so it does not depend on the password key being gone.
    assert_eq!(f.state.settings.read().await.site_password, "");
    assert!(!f.state.settings.read().await.public_access);

    let res = f
        .send(
            web_test::TestRequest::put()
                .uri("/api/settings")
                .cookie(Cookie::new(SESSION_COOKIE, session.clone()))
                .set_json(json!({ "siteTitle": "改过的标题" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());

    // `Settings::save` writes every key, so `meta:site_password` reappears as an *empty* value. That
    // is not the old credential coming back: the point is that the legacy password itself is gone,
    // and both readers that could act on a password treat an empty value as "no password".
    let stored = f.stored_password_key();
    assert_ne!(
        stored.as_deref(),
        Some(LEGACY_PASSWORD),
        "a settings save resurrected the legacy password"
    );
    assert_eq!(
        stored.as_deref(),
        Some(""),
        "no password, present or absent"
    );
    assert_eq!(f.stored_settings().site_title, "改过的标题");
    assert!(
        !f.stored_settings().public_access,
        "a private site must stay private across the save"
    );
    assert_eq!(
        f.get("/api/config").await.json()["migrationRequired"],
        false,
        "an empty password key is not a migration trigger"
    );
    // And the logged-in path still works, so the save did not revoke the session it was made with.
    assert_eq!(f.settings_as(&session).await.status, StatusCode::OK);
}

/// An instance with no legacy password has no credential to prove ownership with, so the migration
/// door points at the local command instead of letting an anonymous caller start an enrollment.
#[actix_web::test]
async fn migrate_without_a_legacy_password_points_at_local_recovery() {
    let f = Fixture::new().await;
    f.seed_enrolled().await;
    // Deliberately the password-less legacy shape too: configured, no secret.
    f.state.store.del("meta:admin_totp_secret").unwrap();

    let res = f.migrate("anything").await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.text());
    assert_eq!(res.error_code(), "recovery_required");
    assert!(!res.has_cookie(ENROLL_COOKIE));
    assert!(!f.pending_exists());
}

/// And an instance that is already enrolled refuses to migrate at all — there is no password left to
/// migrate away from, and a second secret must not be installable through this door.
#[actix_web::test]
async fn migrate_is_closed_on_an_enrolled_instance() {
    let f = Fixture::new().await;
    f.seed_enrolled().await;
    // A leftover legacy password beside a committed secret is not a migratable instance.
    f.state
        .store
        .set_str(SITE_PASSWORD_KEY, LEGACY_PASSWORD)
        .unwrap();

    let res = f.migrate(LEGACY_PASSWORD).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.text());
    assert_eq!(res.error_code(), "unauthorized");
    assert!(!f.pending_exists());
}

// ============================================================================================
// The CLI: `nubeshelf admin recovery`
// ============================================================================================

/// The ticket the CLI leaves behind: the hash and a fifteen-minute deadline, never the token — and
/// no session-version bump, because generating a token must not log out an admin who may never
/// redeem it (the revocation that matters happens when the recovery is confirmed).
#[test]
fn the_cli_stores_only_a_hash_and_bumps_nothing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let before = unix_now();

    let token = nubeshelf::cli::recovery(dir.path()).expect("the recovery command issues a token");
    let after = unix_now();

    // The token is a 32-byte base64url value and nothing else was printed with it.
    assert_eq!(token.len(), 43, "32 bytes encode to 43 base64url chars");
    assert!(!token.contains('='));

    // Each read reopens the directory and drops it again: sled holds an exclusive lock, which is
    // exactly why the command requires the service to be stopped.
    let secret = {
        let store = Store::open(dir.path()).expect("reopen the data dir");
        let raw = store
            .get_str(TICKET_KEY)
            .expect("read the ticket")
            .expect("the CLI writes a ticket");
        assert!(
            !raw.contains(&token),
            "the raw token must never be stored: {raw}"
        );
        let ticket: Value = serde_json::from_str(&raw).expect("the ticket is one JSON value");
        let secret = store.ensure_session_secret().expect("session secret");
        assert_eq!(ticket["token_hash"], json!(hash_token(&secret, &token)));
        let expires_at = ticket["expires_at"].as_i64().expect("expires_at");
        assert!(
            (before + RECOVERY_TTL_SECS..=after + RECOVERY_TTL_SECS).contains(&expires_at),
            "expires_at {expires_at} is not fifteen minutes out"
        );

        // No revocation on issue: the admin stays logged in until a recovery is confirmed.
        assert_eq!(store.session_version().unwrap(), 0);
        assert_eq!(store.admin_secret().unwrap(), None);
        secret
    };

    // A second run replaces the first ticket: one ticket at a time, and the newest is the one the
    // operator is still holding.
    let second = nubeshelf::cli::recovery(dir.path()).expect("a second token");
    assert_ne!(second, token);
    let store = Store::open(dir.path()).expect("reopen again");
    let raw = store.get_str(TICKET_KEY).unwrap().unwrap();
    assert!(
        raw.contains(&hash_token(&secret, &second)),
        "second ticket: {raw}"
    );
    assert!(!raw.contains(&hash_token(&secret, &token)));
}

// ============================================================================================
// `POST /api/admin/recover`
// ============================================================================================

/// An unknown token is refused, and so is one whose fifteen minutes have passed — and the expired
/// ticket is dropped rather than left to be retried.
#[actix_web::test]
async fn recover_refuses_an_unknown_and_an_expired_token() {
    let f = Fixture::new().await;
    f.seed_legacy().await;

    // Nothing issued at all.
    let res = f.recover("no-ticket-was-ever-issued").await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{}", res.text());
    assert_eq!(res.error_code(), "unauthorized");
    assert!(!res.has_cookie(ENROLL_COOKIE));
    assert!(!f.pending_exists());

    // A ticket that exists but is past its deadline.
    let token = f.issue_token();
    let mut ticket: Value = serde_json::from_str(&f.stored_ticket().unwrap()).unwrap();
    ticket["expires_at"] = json!(unix_now() - 1);
    f.state
        .store
        .set_str(TICKET_KEY, &ticket.to_string())
        .expect("age the ticket");
    let res = f.recover_as(peer(2), &token).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{}", res.text());
    assert!(!res.has_cookie(ENROLL_COOKIE));
    assert!(!f.pending_exists());
    assert_eq!(
        f.stored_ticket(),
        None,
        "an expired ticket is dropped by the read"
    );
}

/// A valid token stages a recovery enrollment exactly once. The consume is atomic with the staging,
/// so the second redemption is refused even though the first enrollment has not been confirmed yet.
#[actix_web::test]
async fn recover_redeems_a_token_exactly_once() {
    let f = Fixture::new().await;
    f.seed_legacy().await;
    let token = f.issue_token();

    let res = f.recover(&token).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    res.no_store();
    let (_, expires_at) = res.enrollment();
    assert!(
        (unix_now() + ENROLLMENT_TTL_SECS - 5..=unix_now() + ENROLLMENT_TTL_SECS)
            .contains(&expires_at)
    );
    // Neither the redeemed token nor the new secret may appear anywhere in the answer: the token is
    // spent by now, but echoing it would still confirm the value a human pasted in.
    let text = res.text();
    assert!(!text.contains(&token), "the redeemed token was echoed");
    assert!(
        !text.contains(&f.pending().secret),
        "the staged secret leaked"
    );
    assert!(!text.contains("otpauth"), "the otpauth URI leaked");
    let cookie = res.cookie(ENROLL_COOKIE).expect("nubeshelf_enroll cookie");
    assert_eq!(cookie.http_only(), Some(true));
    assert_eq!(cookie.path(), Some("/"));
    assert_eq!(
        cookie.max_age().map(|age| age.whole_seconds()),
        Some(ENROLLMENT_TTL_SECS)
    );

    let pending = f.pending();
    assert_eq!(pending.kind, EnrollmentKind::Recovery);
    assert_eq!(pending.settings, None);
    assert_eq!(
        pending.token_hash,
        hash_token(&f.state.secret, &res.cookie_value(ENROLL_COOKIE))
    );
    assert_eq!(
        f.stored_ticket(),
        None,
        "redeeming must consume the ticket in the same write"
    );

    // The enrollment is live, and the token is still dead.
    let again = f.recover_as(peer(2), &token).await;
    assert_eq!(again.status, StatusCode::UNAUTHORIZED, "{}", again.text());
    assert!(!again.has_cookie(ENROLL_COOKIE));
    assert_eq!(
        f.pending().secret,
        pending.secret,
        "the live enrollment keeps its secret"
    );
}

/// The environment variable that turns [`recover_crash_child`] into the child of
/// [`the_redemption_survives_an_unclean_exit`], carrying the data dir to use.
const RECOVER_CRASH_CHILD_ENV: &str = "NUBESHELF_RECOVER_CRASH_CHILD";

/// The child half of [`the_redemption_survives_an_unclean_exit`]: issue a token the way the CLI
/// does, redeem it, then die the way a power cut would — no drop, no flush of the harness's own,
/// nothing that could stand in for the handler's.
///
/// A no-op unless `NUBESHELF_RECOVER_CRASH_CHILD` is set, so a normal run of this file runs nothing here.
#[actix_web::test]
async fn recover_crash_child() {
    let Some(dir) = std::env::var_os(RECOVER_CRASH_CHILD_ENV) else {
        return;
    };
    let dir = std::path::Path::new(&dir);
    // The operator's own order: the CLI writes the ticket while the service is stopped, and the
    // service then starts over the same directory and redeems it. `cli::recovery` opens and closes
    // its store, so sled's exclusive lock is free again by the time the app state is built.
    let token = nubeshelf::cli::recovery(dir).expect("the recovery command issues a token");
    let state = Data::new(
        build_app_state_with(
            dir,
            nubeshelf::graph::OAuthEndpoints {
                base: "http://127.0.0.1:1".to_string(),
            },
            "http://127.0.0.1:1/v1.0".to_string(),
            100,
        )
        .expect("build app state"),
    );
    let res = send(
        &state,
        web_test::TestRequest::post()
            .uri("/api/admin/recover")
            .peer_addr(peer(80))
            .set_json(json!({ "token": token })),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());

    // No unwinding, no `Drop`, no flush: the handler is the only thing that could have made the
    // redemption durable, which is exactly what is under test.
    std::process::abort();
}

/// A token reported as spent must not be spendable again after a crash — "兑换时原子消费令牌" — so
/// the redemption's batch has to be *flushed*, not merely applied.
///
/// `Store::flush`'s own docs say a batch alone may be lost on an unclean exit, and sled's default
/// flush interval is 500 ms. Both writes ride the one batch: losing it loses the ticket's removal
/// *and* the staged enrollment, which leaves the token redeemable again from any browser still
/// holding it. The child redeems and aborts; the parent reopens the data dir and looks.
#[actix_web::test]
async fn the_redemption_survives_an_unclean_exit() {
    let dir = tempfile::tempdir().expect("temp dir");
    let exe = std::env::current_exe().expect("test binary");
    let child = std::process::Command::new(exe)
        .args(["--exact", "recover_crash_child"])
        .env(RECOVER_CRASH_CHILD_ENV, dir.path())
        .output()
        .expect("spawn the crashing child");
    assert!(
        !child.status.success(),
        "the child was supposed to abort, not exit cleanly"
    );

    let store = Store::open(dir.path()).expect("reopen the data dir");
    assert_eq!(
        store.get_str(TICKET_KEY).expect("read the ticket"),
        None,
        "the redeemed ticket survived the crash, so the token can be redeemed a second time"
    );
    assert!(
        store.get_str(PENDING_KEY).expect("read pending").is_some(),
        "the staged enrollment did not survive the crash, so the redemption was lost with it"
    );
}

/// A valid token replaces an enrollment already in progress — the escape hatch for a browser that
/// walked away from a QR — and strands that enrollment's cookie with it.
#[actix_web::test]
async fn a_valid_token_replaces_a_pending_enrollment_and_strands_its_cookie() {
    let f = Fixture::new().await;
    f.seed_legacy().await;
    let migration = f.migrate(LEGACY_PASSWORD).await;
    let old_cookie = migration.cookie_value(ENROLL_COOKIE);
    let old_secret = f.pending().secret;

    let token = f.issue_token();
    let res = f.recover(&token).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let new_cookie = res.cookie_value(ENROLL_COOKIE);
    assert_ne!(new_cookie, old_cookie);

    let pending = f.pending();
    assert_eq!(pending.kind, EnrollmentKind::Recovery);
    assert_ne!(pending.secret, old_secret);

    // The migrated-over browser cannot read or confirm its old enrollment any more.
    assert_eq!(
        f.enrollment_qr(Some(&old_cookie), None).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        f.enrollment_confirm(&old_cookie, &code_now(&old_secret))
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    // The new one can.
    assert_eq!(
        f.enrollment_qr(Some(&new_cookie), None).await.status,
        StatusCode::OK
    );
}

/// Expiry is absolute for a token: once the enrollment it created has run out, that token is gone
/// for good and the operator has to run the command again.
#[actix_web::test]
async fn an_expired_recovery_enrollment_does_not_revive_the_token() {
    let f = Fixture::new().await;
    f.seed_legacy().await;
    let token = f.issue_token();
    assert_eq!(f.recover(&token).await.status, StatusCode::OK);

    f.expire_pending();
    let res = f.recover_as(peer(2), &token).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{}", res.text());
    assert!(!res.has_cookie(ENROLL_COOKIE));
    assert_eq!(f.stored_ticket(), None);

    // And a fresh token works, so the refusal was about that token, not about the instance.
    let fresh = f.issue_token();
    assert_eq!(f.recover_as(peer(3), &fresh).await.status, StatusCode::OK);
}

/// A redeemed token whose enrollment expires can no longer be confirmed either — but the token is
/// not the way back in; the CLI is.
#[actix_web::test]
async fn an_expired_recovery_enrollment_cannot_be_confirmed() {
    let f = Fixture::new().await;
    f.seed_legacy().await;
    let token = f.issue_token();
    let res = f.recover(&token).await;
    let cookie = res.cookie_value(ENROLL_COOKIE);
    let code = f.code();

    f.expire_pending();
    let expired = f.enrollment_confirm(&cookie, &code).await;
    assert_eq!(
        expired.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        expired.text()
    );
    assert_eq!(expired.error_code(), "enrollment_expired");
    assert_eq!(f.state.store.admin_secret().unwrap(), None);
    assert_eq!(f.state.store.session_version().unwrap(), 0);
}

/// The recovery's commit: the new secret replaces whatever the instance had, the legacy password is
/// gone, and the freshly minted session is immediately usable.
#[actix_web::test]
async fn recovery_confirm_installs_the_new_secret_and_drops_the_legacy_password() {
    let f = Fixture::new().await;
    f.seed_legacy().await;
    let token = f.issue_token();
    let started = f.recover(&token).await;
    let cookie = started.cookie_value(ENROLL_COOKIE);
    let secret = f.pending().secret;

    let res = f.enrollment_confirm(&cookie, &code_now(&secret)).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(
        f.state.store.admin_secret().unwrap().as_deref(),
        Some(&*secret)
    );
    assert_eq!(f.state.store.session_version().unwrap(), 1);
    assert_eq!(f.stored_password_key(), None);
    assert!(!f.pending_exists());
    assert_eq!(f.stored_ticket(), None);
    assert!(!f.stored_settings().public_access);

    let session = res.cookie_value(SESSION_COOKIE);
    assert_eq!(f.settings_as(&session).await.status, StatusCode::OK);
    assert_eq!(f.get("/api/config").await.json()["adminConfigured"], true);
}

/// The operator's real sequence for a lost authenticator: stop the service, run the command, restart,
/// paste the token, scan the new QR. The old secret keeps working until the confirmation, and the old
/// session dies exactly then — not when the token was printed.
#[actix_web::test]
async fn a_lost_authenticator_is_replaced_by_a_local_recovery() {
    let f = Fixture::new().await;
    f.seed_enrolled().await;
    let old_session = f.session();
    assert_eq!(f.settings_as(&old_session).await.status, StatusCode::OK);

    let (f, token) = f.run_cli_recovery();
    // The instance reloaded from disk: enrolled, unchanged version, still no revocation.
    assert_eq!(f.state.store.session_version().unwrap(), 0);
    assert_eq!(f.settings_as(&old_session).await.status, StatusCode::OK);

    let started = f.recover(&token).await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.text());
    assert_eq!(
        f.settings_as(&old_session).await.status,
        StatusCode::OK,
        "a staged recovery is not a revocation"
    );

    let cookie = started.cookie_value(ENROLL_COOKIE);
    let secret = f.pending().secret;
    let res = f.enrollment_confirm(&cookie, &code_now(&secret)).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());

    // The new secret is installed and the old one no longer authenticates anything.
    assert_eq!(
        f.state.store.admin_secret().unwrap().as_deref(),
        Some(&*secret)
    );
    assert_eq!(
        f.settings_as(&old_session).await.status,
        StatusCode::UNAUTHORIZED,
        "the confirmation is the revocation"
    );
    let old_code = f
        .login(peer(9), &code_at(current_step() + 1, EXISTING_SECRET))
        .await;
    assert_eq!(
        old_code.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        old_code.text()
    );
    let new_code = f
        .login(peer(9), &code_at(current_step() + 1, &secret))
        .await;
    assert_eq!(new_code.status, StatusCode::OK, "{}", new_code.text());
}

/// The recovery door is metered like every other credential check: five wrong tokens from one
/// address spend its budget, and the sixth attempt is refused *before* the token is even looked at —
/// which is why a correct token is what the refusal is asserted with.
#[actix_web::test]
async fn recover_is_rate_limited_per_address() {
    let f = Fixture::new().await;
    f.seed_legacy().await;
    let token = f.issue_token();

    for i in 0..5 {
        let res = f.recover_as(peer(1), "wrong-token").await;
        assert_eq!(
            res.status,
            StatusCode::UNAUTHORIZED,
            "attempt {i}: {}",
            res.text()
        );
    }
    let limited = f.recover_as(peer(1), &token).await;
    assert_eq!(
        limited.status,
        StatusCode::TOO_MANY_REQUESTS,
        "{}",
        limited.text()
    );
    assert_eq!(limited.error_code(), "rate_limited");
    assert!(!limited.has_cookie(ENROLL_COOKIE));
    assert!(!f.pending_exists(), "a refused attempt must stage nothing");
    assert!(
        f.stored_ticket().is_some(),
        "a refused attempt must not consume the ticket"
    );

    // Another address is unaffected, and the ticket is still good there.
    assert_eq!(f.recover_as(peer(2), &token).await.status, StatusCode::OK);
}

// ============================================================================================
// The Reset kind belongs to Task 6
// ============================================================================================

/// A `Reset` record can be forged in the store, and neither endpoint this task ships may act on it
/// without the credential a reset demands: the QR is admin-only, and so is the confirm.
///
/// Task 6 replaced the `400` this test used to assert with the real reset arm, whose gate is the
/// admin session *and* the session version the record captured. The invariant asserted here is the
/// one that belongs to this suite — a `Reset` record is not confirmable through the enrollment door
/// by a caller who does not hold that session — while the arm's own behaviour (rotating the secret,
/// bumping the version, revoking older sessions) is pinned in `tests/api_admin.rs`.
#[actix_web::test]
async fn a_forged_reset_record_cannot_be_read_or_confirmed() {
    let f = Fixture::new().await;
    f.seed_enrolled().await;
    let token = "a-reset-token-only-a-test-holds";
    let secret = nubeshelf::admin::new_secret();
    store_pending(
        &f.state.store,
        &PendingEnrollment {
            kind: EnrollmentKind::Reset,
            secret: secret.clone(),
            token_hash: hash_token(&f.state.secret, token),
            expires_at: unix_now() + ENROLLMENT_TTL_SECS,
            session_version: 0,
            settings: None,
        },
    )
    .expect("forge a reset record");

    // The QR is admin-only for a reset: an enrollment cookie is not enough.
    assert_eq!(
        f.enrollment_qr(Some(token), None).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        f.enrollment_qr(Some(token), Some("garbage")).await.status,
        StatusCode::UNAUTHORIZED
    );
    let as_admin = f.enrollment_qr(Some(token), Some(&f.session())).await;
    assert_eq!(as_admin.status, StatusCode::OK, "{}", as_admin.text());
    as_admin.no_store();
    let (_, expires_at) = as_admin.enrollment();
    assert!(
        (unix_now() + ENROLLMENT_TTL_SECS - 5..=unix_now() + ENROLLMENT_TTL_SECS)
            .contains(&expires_at),
        "expiresAt {expires_at} is the record's own deadline"
    );

    // The confirm demands the same session, and this request holds only the enrollment cookie — the
    // one credential every other kind is confirmable with. It is refused, and nothing changes.
    let res = f.enrollment_confirm(token, &code_now(&secret)).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{}", res.text());
    assert_eq!(res.error_code(), "unauthorized");
    assert_eq!(
        f.state.store.admin_secret().unwrap().as_deref(),
        Some(EXISTING_SECRET)
    );
    assert_eq!(f.state.store.session_version().unwrap(), 0);
}

/// A confirm with no enrollment cookie at all is a plain 401 — the caller is not the enrolled
/// browser — and it must not be a 409 or a 500.
#[actix_web::test]
async fn confirm_without_the_enrollment_cookie_is_unauthorized() {
    let f = Fixture::new().await;
    f.seed_legacy().await;
    let res = f
        .send(
            web_test::TestRequest::post()
                .uri("/api/admin/enrollment/confirm")
                .peer_addr(peer(1))
                .set_json(json!({ "code": "123456" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert_eq!(res.error_code(), "unauthorized");
    assert_eq!(f.state.store.admin_secret().unwrap(), None);
}
