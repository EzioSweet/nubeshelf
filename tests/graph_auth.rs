use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use nubeshelf::graph::{GraphError, OAuthEndpoints, TokenManager};
use nubeshelf::store::{Settings, Store};
use serde_json::{Value, json};
use tokio::sync::RwLock;
use url::Url;
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const TENANT: &str = "contoso-tenant";
const CLIENT_ID: &str = "client-id-123";
const CLIENT_SECRET: &str = "client-secret-456";
const REDIRECT_URI: &str = "https://drive.example/api/auth/callback";
const TOKEN_PATH: &str = "/contoso-tenant/oauth2/v2.0/token";
const REFRESH_TOKEN_KEY: &str = "meta:refresh_token";

struct Fixture {
    server: MockServer,
    store: Arc<Store>,
    settings: Arc<RwLock<Settings>>,
    tokens: Arc<TokenManager>,
    _dir: tempfile::TempDir,
}

impl Fixture {
    async fn new() -> Self {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(dir.path()).unwrap());
        let settings = Settings {
            tenant: TENANT.to_string(),
            client_id: CLIENT_ID.to_string(),
            client_secret: CLIENT_SECRET.to_string(),
            redirect_uri: REDIRECT_URI.to_string(),
            ..Settings::default()
        };
        settings.save(&store).unwrap();
        let settings = Arc::new(RwLock::new(settings));
        let tokens = Arc::new(TokenManager::new(
            reqwest::Client::new(),
            Arc::clone(&store),
            Arc::clone(&settings),
            OAuthEndpoints { base: server.uri() },
        ));
        Self {
            server,
            store,
            settings,
            tokens,
            _dir: dir,
        }
    }

    fn seed_refresh_token(&self, value: &str) {
        self.store.set_str(REFRESH_TOKEN_KEY, value).unwrap();
    }

    fn stored_refresh_token(&self) -> Option<String> {
        self.store.get_str(REFRESH_TOKEN_KEY).unwrap()
    }

    async fn mount_token_endpoint(&self, body: Value, times: u64) {
        Mock::given(method("POST"))
            .and(path(TOKEN_PATH))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .expect(times)
            .mount(&self.server)
            .await;
    }

    /// Same as `mount_token_endpoint` but answers slowly, so concurrent callers really overlap.
    async fn mount_slow_token_endpoint(&self, body: Value, times: u64) {
        Mock::given(method("POST"))
            .and(path(TOKEN_PATH))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(body)
                    .set_delay(std::time::Duration::from_millis(200)),
            )
            .expect(times)
            .mount(&self.server)
            .await;
    }

    async fn request_bodies(&self) -> Vec<String> {
        self.server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|request| String::from_utf8_lossy(&request.body).to_string())
            .collect()
    }
}

/// Returns a distinct access/refresh token pair per call so token rotation is observable.
struct RotatingTokens {
    calls: Arc<AtomicUsize>,
}

impl Respond for RotatingTokens {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        ResponseTemplate::new(200).set_body_json(json!({
            "access_token": format!("at{call}"),
            "refresh_token": format!("rt{call}"),
            "expires_in": 60,
        }))
    }
}

#[tokio::test]
async fn refresh_persists_rotated_refresh_token() {
    let fixture = Fixture::new().await;
    fixture.seed_refresh_token("rt1");
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .and(body_string_contains("grant_type=refresh_token"))
        .and(body_string_contains("refresh_token=rt1"))
        .and(body_string_contains("client_id=client-id-123"))
        .and(body_string_contains("client_secret=client-secret-456"))
        .and(body_string_contains("scope=Files.Read+offline_access"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "at",
            "refresh_token": "rt2",
            "expires_in": 3600,
        })))
        .expect(1)
        .mount(&fixture.server)
        .await;

    assert_eq!(fixture.tokens.access_token().await.unwrap(), "at");
    assert_eq!(fixture.stored_refresh_token().as_deref(), Some("rt2"));
}

#[tokio::test]
async fn refresh_without_rotated_refresh_token_keeps_stored_one() {
    let fixture = Fixture::new().await;
    fixture.seed_refresh_token("rt1");
    fixture
        .mount_token_endpoint(json!({"access_token": "at", "expires_in": 3600}), 1)
        .await;

    assert_eq!(fixture.tokens.access_token().await.unwrap(), "at");
    assert_eq!(fixture.stored_refresh_token().as_deref(), Some("rt1"));
}

#[tokio::test]
async fn concurrent_calls_issue_exactly_one_refresh() {
    let fixture = Fixture::new().await;
    fixture.seed_refresh_token("rt1");
    fixture
        .mount_slow_token_endpoint(
            json!({"access_token": "at", "refresh_token": "rt2", "expires_in": 3600}),
            1,
        )
        .await;

    let (first, second) =
        tokio::join!(fixture.tokens.access_token(), fixture.tokens.access_token());
    assert_eq!(first.unwrap(), "at");
    assert_eq!(second.unwrap(), "at");
    assert_eq!(fixture.stored_refresh_token().as_deref(), Some("rt2"));
    assert_eq!(fixture.request_bodies().await.len(), 1);
}

#[tokio::test]
async fn many_concurrent_callers_issue_exactly_one_refresh() {
    let fixture = Fixture::new().await;
    fixture.seed_refresh_token("rt1");
    fixture
        .mount_slow_token_endpoint(json!({"access_token": "at", "expires_in": 3600}), 1)
        .await;

    let mut handles = Vec::new();
    for _ in 0..8 {
        let tokens = Arc::clone(&fixture.tokens);
        handles.push(tokio::spawn(
            async move { tokens.access_token().await.unwrap() },
        ));
    }
    for handle in handles {
        assert_eq!(handle.await.unwrap(), "at");
    }
    assert_eq!(fixture.request_bodies().await.len(), 1);
}

#[tokio::test]
async fn valid_cached_token_is_reused_without_refreshing() {
    let fixture = Fixture::new().await;
    fixture.seed_refresh_token("rt1");
    fixture
        .mount_token_endpoint(
            json!({"access_token": "at", "refresh_token": "rt2", "expires_in": 3600}),
            1,
        )
        .await;

    assert_eq!(fixture.tokens.access_token().await.unwrap(), "at");
    assert_eq!(fixture.tokens.access_token().await.unwrap(), "at");
    assert_eq!(fixture.request_bodies().await.len(), 1);
}

#[tokio::test]
async fn every_refresh_persists_rotated_token_and_sends_the_latest() {
    let fixture = Fixture::new().await;
    fixture.seed_refresh_token("rt-initial");
    let calls = Arc::new(AtomicUsize::new(0));
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .respond_with(RotatingTokens {
            calls: Arc::clone(&calls),
        })
        .expect(2)
        .mount(&fixture.server)
        .await;

    assert_eq!(fixture.tokens.access_token().await.unwrap(), "at0");
    assert_eq!(fixture.stored_refresh_token().as_deref(), Some("rt0"));
    assert_eq!(fixture.tokens.access_token().await.unwrap(), "at1");
    assert_eq!(fixture.stored_refresh_token().as_deref(), Some("rt1"));

    let bodies = fixture.request_bodies().await;
    assert_eq!(bodies.len(), 2);
    assert!(bodies[0].contains("refresh_token=rt-initial"));
    assert!(bodies[1].contains("refresh_token=rt0"));
}

#[tokio::test]
async fn missing_refresh_token_is_not_configured() {
    let fixture = Fixture::new().await;

    assert!(matches!(
        fixture.tokens.access_token().await,
        Err(GraphError::NotConfigured)
    ));
}

#[tokio::test]
async fn rejected_refresh_is_unauthorized() {
    let fixture = Fixture::new().await;
    fixture.seed_refresh_token("rt1");
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "error": "invalid_grant",
        })))
        .expect(1)
        .mount(&fixture.server)
        .await;

    assert!(matches!(
        fixture.tokens.access_token().await,
        Err(GraphError::Unauthorized)
    ));
}

#[tokio::test]
async fn failing_token_endpoint_is_upstream() {
    let fixture = Fixture::new().await;
    fixture.seed_refresh_token("rt1");
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .respond_with(ResponseTemplate::new(503).set_body_string("unavailable"))
        .expect(1)
        .mount(&fixture.server)
        .await;

    assert!(matches!(
        fixture.tokens.access_token().await,
        Err(GraphError::Upstream(_))
    ));
}

#[tokio::test]
async fn malformed_token_response_is_upstream() {
    let fixture = Fixture::new().await;
    fixture.seed_refresh_token("rt1");
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
        .expect(1)
        .mount(&fixture.server)
        .await;

    assert!(matches!(
        fixture.tokens.access_token().await,
        Err(GraphError::Upstream(_))
    ));
}

#[tokio::test]
async fn exchange_code_persists_refresh_token() {
    let fixture = Fixture::new().await;
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "at",
            "refresh_token": "rt-exchange",
            "expires_in": 3600,
        })))
        .expect(1)
        .mount(&fixture.server)
        .await;

    fixture
        .tokens
        .exchange_code("the-code", REDIRECT_URI)
        .await
        .unwrap();
    assert_eq!(
        fixture.stored_refresh_token().as_deref(),
        Some("rt-exchange")
    );

    let bodies = fixture.request_bodies().await;
    assert_eq!(bodies.len(), 1);
    let form = &bodies[0];
    for expected in [
        "grant_type=authorization_code",
        "code=the-code",
        "redirect_uri=https%3A%2F%2Fdrive.example%2Fapi%2Fauth%2Fcallback",
        "client_id=client-id-123",
        "client_secret=client-secret-456",
        "scope=Files.Read+offline_access",
    ] {
        assert!(form.contains(expected), "{expected} missing from {form}");
    }
}

#[tokio::test]
async fn exchange_code_rejection_is_unauthorized_and_stores_nothing() {
    let fixture = Fixture::new().await;
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": "invalid_request",
        })))
        .expect(1)
        .mount(&fixture.server)
        .await;

    assert!(matches!(
        fixture.tokens.exchange_code("bad", REDIRECT_URI).await,
        Err(GraphError::Unauthorized)
    ));
    assert_eq!(fixture.stored_refresh_token(), None);
}

#[tokio::test]
async fn authorize_url_carries_expected_query_params() {
    let fixture = Fixture::new().await;

    let url = fixture.tokens.authorize_url(REDIRECT_URI, "state-123");
    let parsed = Url::parse(&url).unwrap();
    assert_eq!(parsed.path(), "/contoso-tenant/oauth2/v2.0/authorize");

    let params: HashMap<String, String> = parsed
        .query_pairs()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
    assert_eq!(params.get("client_id").map(String::as_str), Some(CLIENT_ID));
    assert_eq!(
        params.get("response_type").map(String::as_str),
        Some("code")
    );
    assert_eq!(
        params.get("redirect_uri").map(String::as_str),
        Some(REDIRECT_URI)
    );
    assert_eq!(
        params.get("scope").map(String::as_str),
        Some("Files.Read offline_access")
    );
    assert_eq!(params.get("state").map(String::as_str), Some("state-123"));
}

#[tokio::test]
async fn authorize_url_follows_tenant_changes() {
    let fixture = Fixture::new().await;

    let parsed = Url::parse(&fixture.tokens.authorize_url(REDIRECT_URI, "s")).unwrap();
    assert_eq!(parsed.host_str(), Some("127.0.0.1"));
    assert!(parsed.path().starts_with(&format!("/{TENANT}/")));

    assert_eq!(
        OAuthEndpoints::microsoft().base,
        "https://login.microsoftonline.com"
    );
    let production = TokenManager::new(
        reqwest::Client::new(),
        Arc::clone(&fixture.store),
        Arc::new(RwLock::new(Settings {
            tenant: "consumers".to_string(),
            client_id: CLIENT_ID.to_string(),
            ..Settings::default()
        })),
        OAuthEndpoints::microsoft(),
    );
    let production_url = production.authorize_url(REDIRECT_URI, "s");
    assert!(
        production_url
            .starts_with("https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize?")
    );
}

#[tokio::test]
async fn authorize_url_encodes_redirect_uri_and_state() {
    let fixture = Fixture::new().await;

    let redirect = "https://drive.example/api/auth/callback?next=/a b&x=1";
    let state = "a&b=c d";
    let parsed = Url::parse(&fixture.tokens.authorize_url(redirect, state)).unwrap();
    let params: HashMap<String, String> = parsed
        .query_pairs()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();

    assert_eq!(params.len(), 5);
    assert_eq!(
        params.get("redirect_uri").map(String::as_str),
        Some(redirect)
    );
    assert_eq!(params.get("state").map(String::as_str), Some(state));
}

#[tokio::test]
async fn token_request_follows_tenant_changes() {
    let fixture = Fixture::new().await;
    fixture.seed_refresh_token("rt1");
    {
        let mut settings = fixture.settings.write().await;
        settings.tenant = "other-tenant".to_string();
    }
    Mock::given(method("POST"))
        .and(path("/other-tenant/oauth2/v2.0/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "at",
            "expires_in": 3600,
        })))
        .expect(1)
        .mount(&fixture.server)
        .await;

    assert_eq!(fixture.tokens.access_token().await.unwrap(), "at");
}

#[tokio::test]
async fn exchange_code_caches_the_returned_access_token() {
    let fixture = Fixture::new().await;
    fixture
        .mount_token_endpoint(
            json!({"access_token": "at", "refresh_token": "rt-exchange", "expires_in": 3600}),
            1,
        )
        .await;

    fixture
        .tokens
        .exchange_code("the-code", REDIRECT_URI)
        .await
        .unwrap();

    assert_eq!(fixture.tokens.access_token().await.unwrap(), "at");
    assert_eq!(fixture.request_bodies().await.len(), 1);
}

#[tokio::test]
async fn token_expiring_within_the_skew_is_refreshed_again() {
    let fixture = Fixture::new().await;
    fixture.seed_refresh_token("rt1");
    fixture
        .mount_token_endpoint(json!({"access_token": "at", "expires_in": 100}), 2)
        .await;

    assert_eq!(fixture.tokens.access_token().await.unwrap(), "at");
    assert_eq!(fixture.tokens.access_token().await.unwrap(), "at");
    assert_eq!(fixture.request_bodies().await.len(), 2);
}

#[tokio::test]
async fn changing_client_id_discards_the_cached_token() {
    let fixture = Fixture::new().await;
    fixture.seed_refresh_token("rt1");
    fixture
        .mount_token_endpoint(json!({"access_token": "at", "expires_in": 3600}), 2)
        .await;

    assert_eq!(fixture.tokens.access_token().await.unwrap(), "at");
    {
        let mut settings = fixture.settings.write().await;
        settings.client_id = "another-client-id".to_string();
    }
    assert_eq!(fixture.tokens.access_token().await.unwrap(), "at");

    let bodies = fixture.request_bodies().await;
    assert_eq!(bodies.len(), 2);
    assert!(bodies[1].contains("client_id=another-client-id"));
}

#[tokio::test]
async fn authorize_url_uses_the_snapshot_when_the_lock_is_busy() {
    let fixture = Fixture::new().await;
    let updated = Settings {
        tenant: "snapshot-tenant".to_string(),
        client_id: "snapshot-client".to_string(),
        ..Settings::default()
    };
    fixture.tokens.update_settings(&updated);

    // Hold the write lock so `try_read` fails and the snapshot is the only available source.
    let settings = Arc::clone(&fixture.settings);
    let (locked_tx, locked_rx) = tokio::sync::oneshot::channel();
    let holder = tokio::spawn(async move {
        let _guard = settings.write().await;
        locked_tx.send(()).unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
    });
    locked_rx.await.unwrap();

    let url = fixture.tokens.authorize_url(REDIRECT_URI, "state-1");
    assert!(
        url.contains("/snapshot-tenant/oauth2/v2.0/authorize"),
        "unexpected url: {url}"
    );
    assert!(
        url.contains("client_id=snapshot-client"),
        "unexpected url: {url}"
    );
    holder.await.unwrap();
}

#[tokio::test]
async fn hung_token_endpoint_times_out_instead_of_blocking_callers() {
    let fixture = Fixture::new().await;
    fixture.seed_refresh_token("rt1");
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_secs(30))
                .set_body_json(json!({"access_token": "at", "expires_in": 3600})),
        )
        .mount(&fixture.server)
        .await;
    let tokens = TokenManager::with_timeout(
        reqwest::Client::new(),
        Arc::clone(&fixture.store),
        Arc::clone(&fixture.settings),
        OAuthEndpoints {
            base: fixture.server.uri(),
        },
        Duration::from_millis(200),
    );

    let started = Instant::now();
    let result = tokens.access_token().await;
    assert!(matches!(result, Err(GraphError::Upstream(_))), "{result:?}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "timed out too slowly: {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn cancelled_refresh_still_persists_rotated_token() {
    let fixture = Fixture::new().await;
    fixture.seed_refresh_token("rt1");
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .respond_with(
            ResponseTemplate::new(200).set_delay(Duration::from_millis(300)).set_body_json(
                json!({"access_token": "at", "refresh_token": "rt-rotated", "expires_in": 3600}),
            ),
        )
        .expect(1)
        .mount(&fixture.server)
        .await;

    // The caller gives up immediately; Microsoft may still rotate the token behind it.
    let tokens = Arc::clone(&fixture.tokens);
    let cancelled = tokio::time::timeout(Duration::from_millis(1), tokens.access_token()).await;
    assert!(cancelled.is_err(), "the call was expected to be cancelled");

    let deadline = Instant::now() + Duration::from_secs(2);
    while fixture.stored_refresh_token().as_deref() != Some("rt-rotated") {
        assert!(
            Instant::now() < deadline,
            "rotated refresh token was lost: {:?}",
            fixture.stored_refresh_token()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn authorize_url_falls_back_to_production_base_for_an_unusable_base() {
    let fixture = Fixture::new().await;
    let tokens = TokenManager::new(
        reqwest::Client::new(),
        Arc::clone(&fixture.store),
        Arc::new(RwLock::new(Settings {
            tenant: "organizations".to_string(),
            client_id: CLIENT_ID.to_string(),
            ..Settings::default()
        })),
        OAuthEndpoints {
            base: "not a url".to_string(),
        },
    );

    let url = tokens.authorize_url(REDIRECT_URI, "state-1");
    assert!(
        url.contains("/organizations/oauth2/v2.0/authorize"),
        "unexpected url: {url}"
    );
    assert!(
        url.contains(&format!("client_id={CLIENT_ID}")),
        "unexpected url: {url}"
    );
}

#[tokio::test]
async fn missing_client_credentials_is_not_configured() {
    let fixture = Fixture::new().await;
    fixture.seed_refresh_token("rt1");
    {
        let mut settings = fixture.settings.write().await;
        settings.client_secret.clear();
    }

    assert!(matches!(
        fixture.tokens.access_token().await,
        Err(GraphError::NotConfigured)
    ));
    assert!(fixture.request_bodies().await.is_empty());
}
