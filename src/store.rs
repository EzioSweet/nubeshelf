use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use base64::Engine;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sled::Db;

const SESSION_SECRET_KEY: &str = "meta:session_secret";
/// Length of the HMAC session key; anything else stored under `meta:session_secret` is corrupt.
const SESSION_SECRET_LEN: usize = 32;

const PROGRESS_PREFIX: &str = "progress:";
const FAVORITE_PREFIX: &str = "fav:";
const RECENT_PREFIX: &str = "recent:";
/// Newest visited files kept; older ones are evicted on write.
const RECENT_LIMIT: usize = 200;

/// Milliseconds since the epoch, for the records stamped with their write time.
pub(crate) fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or_default()
}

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

#[derive(Clone, PartialEq, Eq)]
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

/// Written by hand rather than derived, because `Settings` holds two secrets.
///
/// A derived `Debug` prints the site password and the Azure client secret into any `{:?}` — including
/// the message of an `unwrap()`/`assert_eq!` failure, which is exactly how a credential ends up in a
/// terminal, a CI log, or an issue report. Both fields are replaced by whether one is set, which is
/// all a diagnostic ever needs to know (and is the same shape `/api/settings` exposes as
/// `hasClientSecret`).
impl fmt::Debug for Settings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Settings")
            .field("site_title", &self.site_title)
            .field(
                "site_password",
                &format_args!("<set:{}>", !self.site_password.is_empty()),
            )
            .field("stream_mode", &self.stream_mode)
            .field("site_logo", &self.site_logo)
            .field("tenant", &self.tenant)
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &format_args!("<set:{}>", !self.client_secret.is_empty()),
            )
            .field("redirect_uri", &self.redirect_uri)
            .finish()
    }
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

/// Where a media file was left off. Stored under `progress:{item id}`; the camelCase wire shape
/// belongs to the API layer, not here.
///
/// `updated_at` is the write time in milliseconds, as pinned by §6.8. It is persisted but not sent
/// on the wire: `GET /api/progress` and the list item's `progress` carry only position and
/// duration, which is the shape the frontend is written against.
///
/// `updated_at` defaults so records written before the field existed still decode; without it the
/// lenient progress reads below would silently drop every pre-existing row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub position_ms: u64,
    pub duration_ms: u64,
    #[serde(default)]
    pub updated_at: i64,
}

/// A snapshot of a favorited item, so the favorites panel can render without touching Graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Favorite {
    pub item_id: String,
    pub name: String,
    pub path: String,
    pub kind: String,
    pub added_at: i64,
}

/// A snapshot of a recently opened item; only the newest [`RECENT_LIMIT`] are kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recent {
    pub item_id: String,
    pub name: String,
    pub path: String,
    pub kind: String,
    pub opened_at: i64,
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

    /// One JSON value per key, so a decode failure names the key that carries it.
    ///
    /// # Corruption policy
    ///
    /// This read is the **strict** half of a deliberate fork with [`Store::list_json`], which is
    /// **lenient** and skips undecodable entries. The two disagree on purpose:
    ///
    /// - A prefix listing feeds a whole panel at once, so one bad row must not hide every other
    ///   row; skipping it is the only way the panel stays usable.
    /// - This read serves a caller that either has exactly one answer to give or is about to merge
    ///   what it read into a write (see [`Store::add_favorite`]). There, failing loudly is better
    ///   than overwriting a row we could not read; the caller can still delete the key by id.
    ///
    /// Keyspaces §6.8 declares non-critical use [`Store::get_json_or_absent`] instead, and
    /// [`Store::get_progress`] is the example.
    fn get_json<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        match self.db.get(key)? {
            Some(value) => Ok(Some(
                serde_json::from_slice(&value).with_context(|| format!("decode {key}"))?,
            )),
            None => Ok(None),
        }
    }

    /// The lenient single-key read: an undecodable value is reported as absent rather than as an error.
    ///
    /// Used for the `progress:` keyspace, which §6.8 classes as discardable ("丢弃进度/收藏/最近访问
    /// 不影响核心功能"). Progress is the most frequently written state in the app — every player tick
    /// can hit it — so a single torn row must degrade to "no progress" for that item instead of
    /// failing the request that reads it, which for the listing path would mean a 500 on `/api/list`.
    fn get_json_or_absent<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        match self.db.get(key)? {
            Some(value) => Ok(serde_json::from_slice(&value).ok()),
            None => Ok(None),
        }
    }

    fn set_json<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        let encoded = serde_json::to_vec(value).with_context(|| format!("encode {key}"))?;
        self.db.insert(key, encoded)?;
        Ok(())
    }

    /// Decodes every value under `prefix`; a corrupt entry is skipped rather than failing the
    /// whole listing, so one bad record cannot make the favorites panel unreadable.
    fn list_json<T: DeserializeOwned>(&self, prefix: &str) -> Result<Vec<T>> {
        let mut values = Vec::new();
        for entry in self.db.scan_prefix(prefix) {
            let (_, value) = entry?;
            if let Ok(decoded) = serde_json::from_slice(&value) {
                values.push(decoded);
            }
        }
        Ok(values)
    }

    /// Stores a playback position, stamped with the write time in `updated_at`.
    pub fn set_progress(&self, item_id: &str, position_ms: u64, duration_ms: u64) -> Result<()> {
        self.set_json(
            &format!("{PROGRESS_PREFIX}{item_id}"),
            &Progress {
                position_ms,
                duration_ms,
                updated_at: now_millis(),
            },
        )
    }

    /// The stored position for one item. A row that fails to decode is reported as absent, matching
    /// [`Store::list_progress`] so both read paths degrade a corrupt record the same way.
    pub fn get_progress(&self, item_id: &str) -> Result<Option<Progress>> {
        self.get_json_or_absent(&format!("{PROGRESS_PREFIX}{item_id}"))
    }

    pub fn del_progress(&self, item_id: &str) -> Result<()> {
        self.db.remove(format!("{PROGRESS_PREFIX}{item_id}"))?;
        Ok(())
    }

    /// Progress for the given page of items, keyed by item id.
    ///
    /// Point lookups only: the caller passes the ids actually shown, so this costs one read per
    /// media item on the page and never scans the whole progress keyspace.
    ///
    /// A row that fails to decode is skipped, mirroring the private `list_json`: this feeds `progress`
    /// for `/api/list`, and a corrupt row must leave that item at `progress: null` rather than turn
    /// the core directory listing into a 500.
    pub fn list_progress(&self, ids: &[String]) -> Result<HashMap<String, Progress>> {
        let mut found = HashMap::new();
        for item_id in ids {
            if let Some(progress) = self.get_progress(item_id)? {
                found.insert(item_id.clone(), progress);
            }
        }
        Ok(found)
    }

    /// Idempotent upsert on `fav:{id}`: re-adding an existing favorite updates the snapshot but
    /// keeps the original `added_at`, so the list does not reorder under the user.
    pub fn add_favorite(&self, favorite: Favorite) -> Result<()> {
        let key = format!("{FAVORITE_PREFIX}{}", favorite.item_id);
        let favorite = match self.get_json::<Favorite>(&key)? {
            Some(existing) => Favorite {
                added_at: existing.added_at,
                ..favorite
            },
            None => favorite,
        };
        self.set_json(&key, &favorite)
    }

    pub fn remove_favorite(&self, item_id: &str) -> Result<()> {
        self.db.remove(format!("{FAVORITE_PREFIX}{item_id}"))?;
        Ok(())
    }

    pub fn list_favorites(&self) -> Result<Vec<Favorite>> {
        let mut favorites = self.list_json::<Favorite>(FAVORITE_PREFIX)?;
        favorites.sort_by(|left, right| {
            right
                .added_at
                .cmp(&left.added_at)
                .then_with(|| right.item_id.cmp(&left.item_id))
        });
        Ok(favorites)
    }

    /// Records a visit and evicts the oldest records beyond [`RECENT_LIMIT`].
    ///
    /// The trim scans `recent:` rather than the whole database, and that prefix is itself capped at
    /// the limit by this function, so the scan stays at `RECENT_LIMIT + 1` entries on every write.
    pub fn touch_recent(&self, recent: Recent) -> Result<()> {
        let key = format!("{RECENT_PREFIX}{}", recent.item_id);
        let just_written = recent.item_id.clone();
        self.set_json(&key, &recent)?;

        let mut recents = self.list_json::<Recent>(RECENT_PREFIX)?;
        if recents.len() <= RECENT_LIMIT {
            return Ok(());
        }
        // Newest first. The record just written wins a timestamp tie outright (it *is* the newest
        // visit), and the remaining ties are broken by id so eviction is deterministic rather than
        // dependent on sled's key order.
        recents.sort_by(|left, right| {
            right
                .opened_at
                .cmp(&left.opened_at)
                .then_with(|| (right.item_id == just_written).cmp(&(left.item_id == just_written)))
                .then_with(|| right.item_id.cmp(&left.item_id))
        });
        for stale in recents.into_iter().skip(RECENT_LIMIT) {
            self.db
                .remove(format!("{RECENT_PREFIX}{}", stale.item_id))?;
        }
        Ok(())
    }

    pub fn list_recent(&self) -> Result<Vec<Recent>> {
        let mut recents = self.list_json::<Recent>(RECENT_PREFIX)?;
        recents.sort_by(|left, right| {
            right
                .opened_at
                .cmp(&left.opened_at)
                .then_with(|| right.item_id.cmp(&left.item_id))
        });
        Ok(recents)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(dir: &Path) -> Store {
        Store::open(dir).unwrap()
    }

    #[test]
    fn debug_never_prints_a_secret() {
        // A derived `Debug` would put both secrets into any `{:?}` — an `unwrap_err()` message, a
        // failed `assert_eq!`, a stray log line. The hand-written impl replaces each with "is it set".
        let settings = Settings {
            site_password: "hunter2".to_string(),
            client_secret: "azure-secret".to_string(),
            client_id: "client-id-visible".to_string(),
            ..Settings::default()
        };
        let printed = format!("{settings:?}");
        assert!(
            !printed.contains("hunter2"),
            "the site password leaked: {printed}"
        );
        assert!(
            !printed.contains("azure-secret"),
            "the secret leaked: {printed}"
        );
        // The non-secrets are still there, or the impl would be a black box instead of a diagnostic.
        assert!(
            printed.contains("client-id-visible"),
            "client id missing: {printed}"
        );
        assert!(
            printed.contains("set:true"),
            "the set-ness flag missing: {printed}"
        );
        // And an empty secret reads as unset, not as a blank string that could be mistaken for one.
        let bare = format!("{:?}", Settings::default());
        assert!(
            bare.contains("set:false"),
            "empty secret not marked unset: {bare}"
        );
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

    fn favorite(item_id: &str, added_at: i64) -> Favorite {
        Favorite {
            item_id: item_id.to_string(),
            name: format!("name-{item_id}"),
            path: format!("/{item_id}"),
            kind: "video".to_string(),
            added_at,
        }
    }

    fn recent(item_id: &str, opened_at: i64) -> Recent {
        Recent {
            item_id: item_id.to_string(),
            name: format!("name-{item_id}"),
            path: format!("/{item_id}"),
            kind: "video".to_string(),
            opened_at,
        }
    }

    #[test]
    fn progress_roundtrip_and_delete() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        assert_eq!(s.get_progress("v1").unwrap(), None);

        let before = now_millis();
        s.set_progress("v1", 1_000, 5_000).unwrap();
        let stored = s.get_progress("v1").unwrap().expect("progress stored");
        assert_eq!(stored.position_ms, 1_000);
        assert_eq!(stored.duration_ms, 5_000);
        assert!((before..=now_millis()).contains(&stored.updated_at));

        s.set_progress("v1", 2_000, 5_000).unwrap();
        assert_eq!(s.get_progress("v1").unwrap().unwrap().position_ms, 2_000);

        s.del_progress("v1").unwrap();
        assert_eq!(s.get_progress("v1").unwrap(), None);
        s.del_progress("v1").unwrap();
    }

    #[test]
    fn progress_is_stored_as_json_under_the_documented_key() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        let before = now_millis();
        s.set_progress("v1", 1_000, 5_000).unwrap();
        let after = now_millis();

        let stored = s
            .get_str("progress:v1")
            .unwrap()
            .expect("progress:v1 written");
        let value: serde_json::Value = serde_json::from_str(&stored).unwrap();
        assert_eq!(value["position_ms"], 1_000);
        assert_eq!(value["duration_ms"], 5_000);
        // §6.8 pins `updatedAt` in the persisted record, stamped with the write time. It stays out
        // of the wire shape (see ProgressDto), so it is asserted here rather than in an API test.
        let updated_at = value["updated_at"].as_i64().expect("updated_at persisted");
        assert!((before..=after).contains(&updated_at));
    }

    /// A row written before `updated_at` existed must still decode, or the lenient reads below would
    /// drop every pre-existing position on upgrade.
    #[test]
    fn progress_written_without_updated_at_still_decodes() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        s.set_str("progress:legacy", r#"{"position_ms":42,"duration_ms":99}"#)
            .unwrap();
        let stored = s
            .get_progress("legacy")
            .unwrap()
            .expect("legacy row decodes");
        assert_eq!(stored.position_ms, 42);
        assert_eq!(stored.duration_ms, 99);
        assert_eq!(stored.updated_at, 0);
    }

    #[test]
    fn list_progress_returns_only_the_known_ids() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        s.set_progress("a", 10, 100).unwrap();
        s.set_progress("b", 20, 200).unwrap();

        let ids = ["a".to_string(), "b".to_string(), "c".to_string()];
        let found = s.list_progress(&ids).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found["a"].position_ms, 10);
        assert_eq!(found["b"].duration_ms, 200);
        assert!(!found.contains_key("c"));
        assert!(s.list_progress(&[]).unwrap().is_empty());
    }

    /// A row under `progress:` that does not decode must not take the listing down with it: §6.8
    /// classes progress as non-critical state, so it degrades to "no progress" for that item.
    #[test]
    fn list_progress_skips_a_corrupt_row_and_keeps_the_good_rows() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        s.set_progress("good", 10, 100).unwrap();
        s.set_str("progress:corrupt", "not json at all").unwrap();
        s.set_progress("good2", 20, 200).unwrap();

        let ids = [
            "good".to_string(),
            "corrupt".to_string(),
            "good2".to_string(),
        ];
        let found = s.list_progress(&ids).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found["good"].position_ms, 10);
        assert_eq!(found["good2"].duration_ms, 200);
        assert!(!found.contains_key("corrupt"));
    }

    /// The single-item read applies the same rule as [`Store::list_progress`]: a corrupt row is
    /// "no progress", not an error.
    #[test]
    fn get_progress_treats_a_corrupt_row_as_absent() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        s.set_str("progress:corrupt", "{\"position_ms\":").unwrap();
        assert_eq!(s.get_progress("corrupt").unwrap(), None);
    }

    #[test]
    fn favorites_are_idempotent_and_keep_the_original_added_at() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        s.add_favorite(favorite("1", 100)).unwrap();
        s.add_favorite(favorite("1", 200)).unwrap();

        let favorites = s.list_favorites().unwrap();
        assert_eq!(favorites.len(), 1);
        assert_eq!(favorites[0].added_at, 100);
        assert_eq!(favorites[0].path, "/1");

        s.remove_favorite("1").unwrap();
        assert!(s.list_favorites().unwrap().is_empty());
        s.remove_favorite("1").unwrap();
    }

    #[test]
    fn favorites_are_listed_newest_first() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        for (item_id, added_at) in [("a", 100), ("b", 300), ("c", 200)] {
            s.add_favorite(favorite(item_id, added_at)).unwrap();
        }
        let favorites = s.list_favorites().unwrap();
        let ids: Vec<String> = favorites.iter().map(|fav| fav.item_id.clone()).collect();
        assert_eq!(ids, ["b", "c", "a"]);
    }

    #[test]
    fn recent_upserts_one_entry_per_item_and_moves_it_to_the_front() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        s.touch_recent(recent("a", 100)).unwrap();
        s.touch_recent(recent("b", 200)).unwrap();
        s.touch_recent(recent("a", 300)).unwrap();

        let recents = s.list_recent().unwrap();
        assert_eq!(recents.len(), 2);
        assert_eq!(recents[0].item_id, "a");
        assert_eq!(recents[0].opened_at, 300);
        assert_eq!(recents[1].item_id, "b");
    }

    #[test]
    fn recent_trims_to_the_two_hundred_newest_and_deletes_the_oldest() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        for i in 0..205 {
            s.touch_recent(recent(&format!("id{i:03}"), 1_000 + i))
                .unwrap();
        }

        let recents = s.list_recent().unwrap();
        assert_eq!(recents.len(), 200);
        assert_eq!(recents[0].item_id, "id204");
        assert_eq!(recents[199].item_id, "id005");
        assert_eq!(s.scan_prefix("recent:").unwrap().len(), 200);
        assert_eq!(s.get_str("recent:id004").unwrap(), None);
        assert!(s.get_str("recent:id005").unwrap().is_some());
    }

    #[test]
    fn recent_trim_keeps_the_record_it_just_wrote_on_a_tie() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        for i in 0..200 {
            s.touch_recent(recent(&format!("id{i:03}"), 1_000)).unwrap();
        }
        assert_eq!(s.scan_prefix("recent:").unwrap().len(), 200);

        s.touch_recent(recent("new", 1_000)).unwrap();

        assert_eq!(s.scan_prefix("recent:").unwrap().len(), 200);
        // The record just written wins the tie, so a write can never evict itself.
        assert!(s.get_str("recent:new").unwrap().is_some());
        // Everything else ties as well, so the highest item id goes — deterministically, instead of
        // depending on which key sled happens to iterate last.
        assert_eq!(s.get_str("recent:id000").unwrap(), None);
        assert!(s.get_str("recent:id001").unwrap().is_some());
    }

    #[test]
    fn recent_trim_evicts_a_record_written_with_an_old_timestamp() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        for i in 0..200 {
            s.touch_recent(recent(&format!("id{i:03}"), 10_000 + i))
                .unwrap();
        }

        s.touch_recent(recent("stale", 1)).unwrap();

        assert_eq!(s.scan_prefix("recent:").unwrap().len(), 200);
        assert_eq!(s.get_str("recent:stale").unwrap(), None);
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
