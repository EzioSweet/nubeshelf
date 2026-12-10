use std::sync::{Arc, Mutex as SyncMutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::Client;
use serde::Deserialize;
use tokio::sync::{Mutex, RwLock};
use url::{Url, form_urlencoded};

use crate::store::{Settings, Store};

use super::GraphError;

pub const REFRESH_TOKEN_KEY: &str = "meta:refresh_token";
const SCOPE: &str = "Files.Read offline_access";
/// Refresh this many seconds before the access token actually expires.
const EXPIRY_SKEW_SECS: i64 = 300;
const DEFAULT_EXPIRES_IN: i64 = 3600;
const PRODUCTION_BASE: &str = "https://login.microsoftonline.com";
/// Upper bound on a single token request, so a hung endpoint cannot block every caller forever.
const DEFAULT_TOKEN_TIMEOUT: Duration = Duration::from_secs(15);
/// Everything not unreserved, so a tenant is encoded as a single path segment.
const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

pub struct OAuthEndpoints {
    pub base: String,
}

impl OAuthEndpoints {
    pub fn microsoft() -> Self {
        Self {
            base: PRODUCTION_BASE.to_string(),
        }
    }

    /// Builds `{base}/{tenant}/oauth2/v2.0/{action}`; the tenant is percent-encoded as a path segment.
    fn endpoint(&self, tenant: &str, action: &str) -> Option<Url> {
        let mut url = Url::parse(self.base.trim_end_matches('/')).ok()?;
        url.path_segments_mut()
            .ok()?
            .extend([tenant, "oauth2", "v2.0", action]);
        Some(url)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedToken {
    pub access_token: String,
    pub expires_at: i64,
}

impl CachedToken {
    fn is_fresh(&self, now: i64) -> bool {
        now < self.expires_at.saturating_sub(EXPIRY_SKEW_SECS)
    }
}

/// The settings fields an access token is bound to; changing any of them invalidates the cache.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Credentials {
    tenant: String,
    client_id: String,
    client_secret: String,
}

impl Credentials {
    fn from_settings(settings: &Settings) -> Self {
        Self {
            tenant: settings.tenant.clone(),
            client_id: settings.client_id.clone(),
            client_secret: settings.client_secret.clone(),
        }
    }
}

/// A cached access token plus the credentials it was minted for, so changing the tenant or client
/// in the settings discards it instead of serving a token from the previous registration.
struct CacheEntry {
    credentials: Credentials,
    token: CachedToken,
}

#[derive(Debug, Deserialize)]
struct TokenGrant {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<i64>,
}

impl TokenGrant {
    fn into_cached(self, now: i64) -> CachedToken {
        let expires_at = now.saturating_add(self.expires_in.unwrap_or(DEFAULT_EXPIRES_IN));
        CachedToken {
            access_token: self.access_token,
            expires_at,
        }
    }
}

pub struct TokenManager {
    http: Client,
    store: Arc<Store>,
    settings: Arc<RwLock<Settings>>,
    endpoints: OAuthEndpoints,
    timeout: Duration,
    /// Last settings seen by an async path, so the sync `authorize_url` never has to wait on the lock.
    settings_snapshot: SyncMutex<Option<Settings>>,
    cached: Mutex<Option<CacheEntry>>,
    grant_lock: Mutex<()>,
}

impl TokenManager {
    pub fn new(
        http: Client,
        store: Arc<Store>,
        settings: Arc<RwLock<Settings>>,
        endpoints: OAuthEndpoints,
    ) -> Self {
        Self::with_timeout(http, store, settings, endpoints, DEFAULT_TOKEN_TIMEOUT)
    }

    /// Same as `new` with an explicit per-request timeout; tests use a short one.
    pub fn with_timeout(
        http: Client,
        store: Arc<Store>,
        settings: Arc<RwLock<Settings>>,
        endpoints: OAuthEndpoints,
        timeout: Duration,
    ) -> Self {
        Self {
            http,
            store,
            settings,
            endpoints,
            timeout,
            settings_snapshot: SyncMutex::new(None),
            cached: Mutex::new(None),
            grant_lock: Mutex::new(()),
        }
    }

    /// Records the current settings for the sync `authorize_url`; Task 12 calls this after saving.
    pub fn update_settings(&self, settings: &Settings) {
        *self.snapshot() = Some(settings.clone());
    }

    pub fn authorize_url(&self, redirect_uri: &str, state: &str) -> String {
        let settings = self.current_settings();
        let base = self.authorize_base(&settings.tenant);
        let mut query = form_urlencoded::Serializer::new(String::new());
        query
            .append_pair("client_id", &settings.client_id)
            .append_pair("response_type", "code")
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("scope", SCOPE)
            .append_pair("state", state);
        format!("{base}?{}", query.finish())
    }

    /// `{base}/{tenant}/oauth2/v2.0/authorize`, falling back to the production base when the
    /// configured base cannot be turned into a URL.
    fn authorize_base(&self, tenant: &str) -> String {
        if let Some(mut url) = self
            .endpoints
            .endpoint(tenant, "authorize")
            .or_else(|| OAuthEndpoints::microsoft().endpoint(tenant, "authorize"))
        {
            url.set_query(None);
            url.set_fragment(None);
            return url.to_string();
        }
        let tenant = utf8_percent_encode(tenant, PATH_SEGMENT);
        format!("{PRODUCTION_BASE}/{tenant}/oauth2/v2.0/authorize")
    }

    /// `try_read` for a live value, else the last recorded snapshot, else the defaults.
    fn current_settings(&self) -> Settings {
        match self.settings.try_read() {
            Ok(settings) => settings.clone(),
            Err(_) => self.snapshot().clone().unwrap_or_default(),
        }
    }

    fn snapshot(&self) -> MutexGuard<'_, Option<Settings>> {
        self.settings_snapshot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub async fn exchange_code(&self, code: &str, redirect_uri: &str) -> Result<(), GraphError> {
        let _grant = self.grant_lock.lock().await;
        let (token_url, form, credentials) = self
            .prepare_token_request(vec![
                ("grant_type", "authorization_code".to_string()),
                ("code", code.to_string()),
                ("redirect_uri", redirect_uri.to_string()),
            ])
            .await?;
        let grant = request_token(&self.http, token_url, &form, self.timeout).await?;
        persist_refresh_token(&self.store, &grant)?;
        self.store_token(grant, credentials).await;
        Ok(())
    }

    pub async fn access_token(&self) -> Result<String, GraphError> {
        if let Some(access_token) = self.cached_access_token().await {
            return Ok(access_token);
        }

        let _grant = self.grant_lock.lock().await;
        if let Some(access_token) = self.cached_access_token().await {
            return Ok(access_token);
        }

        let refresh_token = self
            .stored_refresh_token()?
            .ok_or(GraphError::NotConfigured)?;
        let (token_url, form, credentials) = self
            .prepare_token_request(vec![
                ("grant_type", "refresh_token".to_string()),
                ("refresh_token", refresh_token),
            ])
            .await?;

        // Run the POST and the rotation write in their own task: if the caller is dropped after
        // Microsoft rotated the refresh token but before the sled write, the stored token would be
        // dead forever. The task owns everything it needs, so only the result is lost.
        let http = self.http.clone();
        let store = Arc::clone(&self.store);
        let timeout = self.timeout;
        let task = tokio::spawn(async move {
            let grant = request_token(&http, token_url, &form, timeout).await?;
            persist_refresh_token(&store, &grant)?;
            Ok::<TokenGrant, GraphError>(grant)
        });
        let grant = task.await.map_err(|error| {
            GraphError::Upstream(format!("token request task failed: {error}"))
        })??;
        Ok(self.store_token(grant, credentials).await.access_token)
    }

    async fn cached_access_token(&self) -> Option<String> {
        let credentials = self.credentials().await;
        let cached = self.cached.lock().await;
        cached
            .as_ref()
            .filter(|entry| entry.credentials == credentials)
            .map(|entry| &entry.token)
            .filter(|token| token.is_fresh(now()))
            .map(|token| token.access_token.clone())
    }

    /// Stores a freshly granted token and returns a clone of its cached form.
    async fn store_token(&self, grant: TokenGrant, credentials: Credentials) -> CachedToken {
        let token = grant.into_cached(now());
        *self.cached.lock().await = Some(CacheEntry {
            credentials,
            token: token.clone(),
        });
        token
    }

    async fn credentials(&self) -> Credentials {
        let settings = self.settings.read().await;
        Credentials::from_settings(&settings)
    }

    fn stored_refresh_token(&self) -> Result<Option<String>, GraphError> {
        self.store
            .get_str(REFRESH_TOKEN_KEY)
            .map_err(|error| GraphError::Upstream(error.to_string()))
    }

    /// Resolves the token URL, the full form and the credentials snapshot for a grant request, and
    /// keeps the sync settings snapshot up to date with what was just read.
    async fn prepare_token_request(
        &self,
        params: Vec<(&str, String)>,
    ) -> Result<(Url, Vec<(String, String)>, Credentials), GraphError> {
        let (token_url, credentials) = {
            let settings = self.settings.read().await;
            self.update_settings(&settings);
            (
                self.endpoints.endpoint(&settings.tenant, "token"),
                Credentials::from_settings(&settings),
            )
        };
        if credentials.client_id.is_empty() || credentials.client_secret.is_empty() {
            return Err(GraphError::NotConfigured);
        }
        let token_url = token_url.ok_or_else(|| {
            GraphError::Upstream(format!("invalid oauth base url {}", self.endpoints.base))
        })?;

        let mut form: Vec<(String, String)> = params
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect();
        form.push(("client_id".to_string(), credentials.client_id.clone()));
        form.push((
            "client_secret".to_string(),
            credentials.client_secret.clone(),
        ));
        form.push(("scope".to_string(), SCOPE.to_string()));

        Ok((token_url, form, credentials))
    }
}

/// POSTs a token grant, bounded by `timeout` so a hung endpoint cannot pin the grant lock forever.
async fn request_token(
    http: &Client,
    token_url: Url,
    form: &[(String, String)],
    timeout: Duration,
) -> Result<TokenGrant, GraphError> {
    let response = match tokio::time::timeout(timeout, http.post(token_url).form(form).send()).await
    {
        Ok(response) => response.map_err(|error| GraphError::Upstream(error.to_string()))?,
        Err(_) => return Err(GraphError::Upstream("token request timed out".to_string())),
    };

    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(match status.as_u16() {
            400 | 401 | 403 => GraphError::Unauthorized,
            _ => GraphError::Upstream(format!("token endpoint returned {status}: {body}")),
        });
    }

    let grant: TokenGrant = response
        .json()
        .await
        .map_err(|error| GraphError::Upstream(format!("invalid token response: {error}")))?;
    if grant.access_token.is_empty() {
        return Err(GraphError::Upstream(
            "token response without access_token".to_string(),
        ));
    }
    Ok(grant)
}

/// Writes a rotated refresh token before the access token is used, so a rotated token is never lost
/// to a crash or a cancelled caller.
fn persist_refresh_token(store: &Store, grant: &TokenGrant) -> Result<(), GraphError> {
    if let Some(refresh_token) = grant
        .refresh_token
        .as_deref()
        .filter(|refresh_token| !refresh_token.is_empty())
    {
        store
            .set_str(REFRESH_TOKEN_KEY, refresh_token)
            .map_err(|error| GraphError::Upstream(error.to_string()))?;
    }
    Ok(())
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or_default()
}
