use std::path::Path;

use anyhow::{Context, Result};
use base64::Engine;
use serde::{Deserialize, Serialize};
use sled::Db;

const SESSION_SECRET_KEY: &str = "meta:session_secret";
/// Length of the HMAC session key; anything else stored under `meta:session_secret` is corrupt.
const SESSION_SECRET_LEN: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamMode {
    Redirect,
    Proxy,
}

impl StreamMode {
    pub fn as_str(self) -> &'static str {
        match self {
            StreamMode::Redirect => "redirect",
            StreamMode::Proxy => "proxy",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [StreamMode::Redirect, StreamMode::Proxy]
            .into_iter()
            .find(|mode| mode.as_str() == value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub site_title: String,
    pub site_password: String,
    pub stream_mode: StreamMode,
    pub site_logo: String,
    pub tenant: String,
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            site_title: "我的网盘".to_string(),
            site_password: String::new(),
            stream_mode: StreamMode::Redirect,
            site_logo: String::new(),
            tenant: "organizations".to_string(),
            client_id: String::new(),
            client_secret: String::new(),
            redirect_uri: String::new(),
        }
    }
}

impl Settings {
    pub fn load(store: &Store) -> Result<Self> {
        let default = Settings::default();
        let stream_mode = store
            .get_str("meta:stream_mode")?
            .as_deref()
            .and_then(StreamMode::parse)
            .unwrap_or(default.stream_mode);
        Ok(Self {
            site_title: store
                .get_str("meta:site_title")?
                .unwrap_or(default.site_title),
            site_password: store
                .get_str("meta:site_password")?
                .unwrap_or(default.site_password),
            stream_mode,
            site_logo: store
                .get_str("meta:site_logo")?
                .unwrap_or(default.site_logo),
            tenant: store
                .get_str("meta:azure_tenant")?
                .unwrap_or(default.tenant),
            client_id: store
                .get_str("meta:azure_client_id")?
                .unwrap_or(default.client_id),
            client_secret: store
                .get_str("meta:azure_client_secret")?
                .unwrap_or(default.client_secret),
            redirect_uri: store
                .get_str("meta:azure_redirect_uri")?
                .unwrap_or(default.redirect_uri),
        })
    }

    pub fn save(&self, store: &Store) -> Result<()> {
        store.set_str("meta:site_title", &self.site_title)?;
        store.set_str("meta:site_password", &self.site_password)?;
        store.set_str("meta:stream_mode", self.stream_mode.as_str())?;
        store.set_str("meta:site_logo", &self.site_logo)?;
        store.set_str("meta:azure_tenant", &self.tenant)?;
        store.set_str("meta:azure_client_id", &self.client_id)?;
        store.set_str("meta:azure_client_secret", &self.client_secret)?;
        store.set_str("meta:azure_redirect_uri", &self.redirect_uri)?;
        store.db.flush()?;
        Ok(())
    }
}

pub struct Store {
    db: Db,
}

impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("create data dir {}", dir.display()))?;
        let db = sled::open(dir.join("app.db"))
            .with_context(|| format!("open sled db in {}", dir.display()))?;
        Ok(Self { db })
    }

    pub fn get_str(&self, key: &str) -> Result<Option<String>> {
        match self.db.get(key)? {
            Some(value) => Ok(Some(String::from_utf8(value.to_vec())?)),
            None => Ok(None),
        }
    }

    pub fn set_str(&self, key: &str, value: &str) -> Result<()> {
        self.db.insert(key, value.as_bytes())?;
        Ok(())
    }

    pub fn del(&self, key: &str) -> Result<()> {
        self.db.remove(key)?;
        Ok(())
    }

    pub fn scan_prefix(&self, prefix: &str) -> Result<Vec<(String, String)>> {
        let mut pairs = Vec::new();
        for entry in self.db.scan_prefix(prefix) {
            let (key, value) = entry?;
            pairs.push((
                String::from_utf8(key.to_vec())?,
                String::from_utf8(value.to_vec())?,
            ));
        }
        Ok(pairs)
    }

    pub fn ensure_session_secret(&self) -> Result<Vec<u8>> {
        if let Some(encoded) = self.get_str(SESSION_SECRET_KEY)? {
            // A stored value that does not decode to exactly 32 bytes is corrupt: never hand out
            // an HMAC key of the wrong length (an empty or truncated key is trivially forgeable).
            if let Ok(secret) = base64::engine::general_purpose::STANDARD.decode(encoded) {
                if secret.len() == SESSION_SECRET_LEN {
                    return Ok(secret);
                }
            }
        }
        let secret = rand::random::<[u8; SESSION_SECRET_LEN]>();
        self.set_str(
            SESSION_SECRET_KEY,
            &base64::engine::general_purpose::STANDARD.encode(secret),
        )?;
        Ok(secret.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(dir: &Path) -> Store {
        Store::open(dir).unwrap()
    }

    #[test]
    fn defaults_when_empty() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        let st = Settings::load(&s).unwrap();
        assert_eq!(st.site_title, "我的网盘");
        assert_eq!(st.tenant, "organizations");
        assert!(matches!(st.stream_mode, StreamMode::Redirect));
        assert_eq!(st.site_password, "");
        assert_eq!(st.site_logo, "");
        assert_eq!(st.client_id, "");
        assert_eq!(st.client_secret, "");
        assert_eq!(st.redirect_uri, "");
    }

    #[test]
    fn settings_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let saved = Settings {
            site_title: "我的云".into(),
            site_password: "pw".into(),
            stream_mode: StreamMode::Proxy,
            site_logo: "/logo.png".into(),
            tenant: "consumers".into(),
            client_id: "cid".into(),
            client_secret: "secret".into(),
            redirect_uri: "https://drive.example/callback".into(),
        };
        {
            let s = store(d.path());
            saved.save(&s).unwrap();
        }
        let s = store(d.path());
        assert_eq!(Settings::load(&s).unwrap(), saved);
    }

    #[test]
    fn save_uses_documented_keys() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        Settings::default().save(&s).unwrap();
        assert_eq!(
            s.get_str("meta:site_title").unwrap().as_deref(),
            Some("我的网盘")
        );
        assert_eq!(
            s.get_str("meta:azure_tenant").unwrap().as_deref(),
            Some("organizations")
        );
        assert_eq!(
            s.get_str("meta:stream_mode").unwrap().as_deref(),
            Some("redirect")
        );
        for key in [
            "meta:site_password",
            "meta:site_logo",
            "meta:azure_client_id",
            "meta:azure_client_secret",
            "meta:azure_redirect_uri",
        ] {
            assert_eq!(s.get_str(key).unwrap().as_deref(), Some(""));
        }
    }

    #[test]
    fn unknown_stream_mode_loads_as_redirect() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        s.set_str("meta:stream_mode", "hls").unwrap();
        assert!(matches!(
            Settings::load(&s).unwrap().stream_mode,
            StreamMode::Redirect
        ));
    }

    #[test]
    fn session_secret_stable_and_32_bytes() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        let secret = s.ensure_session_secret().unwrap();
        assert_eq!(secret.len(), 32);
        assert_eq!(s.ensure_session_secret().unwrap(), secret);
    }

    #[test]
    fn session_secret_persisted_as_base64_and_survives_reopen() {
        let d = tempfile::tempdir().unwrap();
        let secret = {
            let s = store(d.path());
            let secret = s.ensure_session_secret().unwrap();
            let stored = s.get_str("meta:session_secret").unwrap().unwrap();
            assert_eq!(
                base64::engine::general_purpose::STANDARD
                    .decode(stored)
                    .unwrap(),
                secret
            );
            secret
        };
        let s = store(d.path());
        assert_eq!(s.ensure_session_secret().unwrap(), secret);
    }

    /// Seeds `meta:session_secret` with `corrupt`, then asserts `ensure_session_secret`
    /// replaces it with a persisted 32-byte secret instead of handing the corrupt key back.
    fn assert_corrupt_secret_is_regenerated(corrupt: &[u8]) {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        let encoded = base64::engine::general_purpose::STANDARD.encode(corrupt);
        s.set_str("meta:session_secret", &encoded).unwrap();

        let secret = s.ensure_session_secret().unwrap();
        assert_eq!(secret.len(), 32);
        assert_ne!(secret.as_slice(), corrupt);

        let stored = s.get_str("meta:session_secret").unwrap().unwrap();
        assert_ne!(stored, encoded);
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(&stored)
                .unwrap(),
            secret
        );

        // Regenerated value is persisted, not recomputed per call.
        assert_eq!(s.ensure_session_secret().unwrap(), secret);
    }

    #[test]
    fn empty_session_secret_is_regenerated() {
        assert_corrupt_secret_is_regenerated(&[]);
    }

    #[test]
    fn short_session_secret_is_regenerated() {
        assert_corrupt_secret_is_regenerated(&[1, 2, 3, 4]);
    }

    #[test]
    fn get_set_del_str() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        assert_eq!(s.get_str("meta:missing").unwrap(), None);
        s.set_str("meta:k", "v").unwrap();
        assert_eq!(s.get_str("meta:k").unwrap().as_deref(), Some("v"));
        s.del("meta:k").unwrap();
        assert_eq!(s.get_str("meta:k").unwrap(), None);
        s.del("meta:k").unwrap();
    }

    #[test]
    fn scan_prefix_returns_matching_pairs_in_key_order() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        s.set_str("meta:b", "2").unwrap();
        s.set_str("meta:a", "1").unwrap();
        s.set_str("lock:x", "other").unwrap();
        assert_eq!(
            s.scan_prefix("meta:").unwrap(),
            vec![
                ("meta:a".to_string(), "1".to_string()),
                ("meta:b".to_string(), "2".to_string()),
            ]
        );
    }

    #[test]
    fn open_creates_app_db_inside_missing_dir() {
        let d = tempfile::tempdir().unwrap();
        let nested = d.path().join("nested/data");
        let _s = store(&nested);
        assert!(nested.join("app.db").is_dir());
    }

    #[test]
    fn stream_mode_serde_uses_lowercase_strings() {
        assert_eq!(
            serde_json::to_string(&StreamMode::Redirect).unwrap(),
            "\"redirect\""
        );
        assert_eq!(
            serde_json::to_string(&StreamMode::Proxy).unwrap(),
            "\"proxy\""
        );
        assert_eq!(
            serde_json::from_str::<StreamMode>("\"proxy\"").unwrap(),
            StreamMode::Proxy
        );
        assert!(serde_json::from_str::<StreamMode>("\"hls\"").is_err());
    }
}
