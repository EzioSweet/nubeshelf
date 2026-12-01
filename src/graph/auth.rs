use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::Client;
use serde::Deserialize;
use tokio::sync::{Mutex, RwLock};
use url::Url;

use crate::store::{Settings, Store};

use super::GraphError;

pub const REFRESH_TOKEN_KEY: &str = "meta:refresh_token";
const SCOPE: &str = "Files.Read offline_access";
/// Refresh this many seconds before the access token actually expires.
const EXPIRY_SKEW_SECS: i64 = 300;
const DEFAULT_EXPIRES_IN: i64 = 3600;

pub struct OAuthEndpoints {
    pub base: String,
}

impl OAuthEndpoints {
    pub fn microsoft() -> Self {
        Self {
            base: "https://login.microsoftonline.com".to_string(),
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
        Self {
            http,
            store,
            settings,
            endpoints,
            cached: Mutex::new(None),
            grant_lock: Mutex::new(()),
        }
    }

    pub fn authorize_url(&self, redirect_uri: &str, state: &str) -> String {
        // Synchronous by contract, so the async RwLock can only be polled without waiting; under
        // contention fall back to the persisted settings, which the settings API writes.
        let settings = match self.settings.try_read() {
            Ok(settings) => settings.clone(),
            Err(_) => Settings::load(&self.store).unwrap_or_default(),
        };
        let mut url = self
            .endpoints
            .endpoint(&settings.tenant, "authorize")
            .unwrap_or_else(|| Url::parse(&self.endpoints.base).expect("valid oauth base url"));
        url.query_pairs_mut()
            .append_pair("client_id", &settings.client_id)
            .append_pair("response_type", "code")
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("scope", SCOPE)
            .append_pair("state", state);
        url.to_string()
    }

    pub async fn exchange_code(&self, code: &str, redirect_uri: &str) -> Result<(), GraphError> {
        let _grant = self.grant_lock.lock().await;
        let (grant, credentials) = self
            .post_token(vec![
                ("grant_type", "authorization_code".to_string()),
                ("code", code.to_string()),
                ("redirect_uri", redirect_uri.to_string()),
            ])
            .await?;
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
        let (grant, credentials) = self
            .post_token(vec![
                ("grant_type", "refresh_token".to_string()),
                ("refresh_token", refresh_token),
            ])
            .await?;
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

    /// Posts a token grant; returns the grant together with the credentials it was minted under so
    /// the cache entry is labelled with the settings snapshot the request actually used.
    async fn post_token(
        &self,
        params: Vec<(&str, String)>,
    ) -> Result<(TokenGrant, Credentials), GraphError> {
        let (token_url, credentials) = {
            let settings = self.settings.read().await;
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

        let mut form = params;
        form.push(("client_id", credentials.client_id.clone()));
        form.push(("client_secret", credentials.client_secret.clone()));
        form.push(("scope", SCOPE.to_string()));

        let response = self
            .http
            .post(token_url)
            .form(&form)
            .send()
            .await
            .map_err(|error| GraphError::Upstream(error.to_string()))?;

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

        if let Some(refresh_token) = grant
            .refresh_token
            .as_deref()
            .filter(|refresh_token| !refresh_token.is_empty())
        {
            self.store
                .set_str(REFRESH_TOKEN_KEY, refresh_token)
                .map_err(|error| GraphError::Upstream(error.to_string()))?;
        }

        Ok((grant, credentials))
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or_default()
}
