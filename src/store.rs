use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use base64::Engine;
use hmac::{Hmac, Mac};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::Sha256;
use sled::Db;

use crate::admin::RecoveryTicket;
use crate::util::{normalize_path, normalize_root_path};

const SESSION_SECRET_KEY: &str = "meta:session_secret";
/// Length of the HMAC session key; anything else stored under `meta:session_secret` is corrupt.
const SESSION_SECRET_LEN: usize = 32;

/// Whether anonymous visitors may read the drive. Stored as the literal `true` / `false`.
pub(crate) const PUBLIC_ACCESS_KEY: &str = "meta:public_access";
/// The configured root folder, stored as a normalized drive path; `"/"` is the whole drive.
pub(crate) const ROOT_PATH_KEY: &str = "meta:root_path";
/// The admin-configured protected folders (virtual paths under the configured root), as a JSON
/// array. Guards those subtrees behind the unified folder password.
pub(crate) const PROTECTED_FOLDERS_KEY: &str = "meta:protected_folders";
/// The PBKDF2 hash of the unified folder password, in the `pbkdf2:sha256$iters$salt$dk` format
/// [`hash_folder_password`] writes. Empty means no folder password is set.
pub(crate) const FOLDER_PASSWORD_HASH_KEY: &str = "meta:folder_password_hash";
/// Monotonic version of the folder password; bumping it invalidates every unlock cookie minted
/// before the bump, the same way `ADMIN_SESSION_VERSION_KEY` revokes admin sessions.
pub(crate) const FOLDER_PASSWORD_VERSION_KEY: &str = "meta:folder_password_version";
/// Monotonic admin session version; bumping it invalidates every cookie minted before the bump.
pub(crate) const ADMIN_SESSION_VERSION_KEY: &str = "meta:admin_session_version";
/// Base32 TOTP secret of the single admin; absent until enrollment completes.
pub(crate) const ADMIN_TOTP_SECRET_KEY: &str = "meta:admin_totp_secret";
/// The newest TOTP time step accepted, so a code cannot be replayed.
pub(crate) const ADMIN_LAST_TOTP_STEP_KEY: &str = "meta:admin_last_totp_step";
/// The legacy site password, removed by the enrollment commit.
pub(crate) const SITE_PASSWORD_KEY: &str = "meta:site_password";
/// The one-time recovery ticket `nubeshelf admin recovery` leaves behind (spec §5.1). One key, one
/// ticket: the CLI is the only writer, and a second run replaces the first because the newest ticket
/// is the one the operator is still holding.
pub(crate) const ADMIN_RECOVERY_TICKET_KEY: &str = "meta:admin_recovery_ticket";

/// The stored form of the public-access switch: the literal `true` / `false` and nothing else.
///
/// One function because three writers depend on the same bytes — the settings batch, the enrollment
/// commit, and the legacy migration that has to materialise the flag before it deletes the site
/// password `Settings::load` would otherwise derive it from.
pub(crate) fn public_access_literal(value: bool) -> &'static [u8] {
    if value {
        b"true"
    } else {
        b"false"
    }
}

const PROGRESS_PREFIX: &str = "progress:";

/// Milliseconds since the epoch, for the records stamped with their write time.
pub(crate) fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or_default()
}

/// Seconds since the epoch, for the deadlines compared against cookie `exp` values and TOTP steps.
pub(crate) fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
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

fn default_root_path() -> String {
    "/".to_string()
}

/// Reads the protected-folder list out of the store, leniently: a value that is not a JSON array of
/// strings, and any entry `normalize_path` rejects, simply never locks anything. The same policy as
/// `root_path`'s fallback — a corrupt list must not take the service down, and "not locked" is the
/// only failure mode a dropped entry can produce.
fn load_protected_folders(store: &Store) -> Vec<String> {
    let Some(raw) = store.get_str(PROTECTED_FOLDERS_KEY).ok().flatten() else {
        return Vec::new();
    };
    let Ok(entries) = serde_json::from_str::<Vec<String>>(&raw) else {
        return Vec::new();
    };
    let mut folders: Vec<String> = entries
        .into_iter()
        // A blank entry is dropped, not normalized: `normalize_path("")` is `"/"`, and silently
        // turning a corrupt entry into "protect everything" is the wrong failure direction. An
        // explicit `"/"` in the list still locks the whole drive, as the spec intends.
        .filter(|entry| !entry.trim().is_empty())
        .filter_map(|entry| normalize_path(&entry).ok())
        .collect();
    folders.sort();
    folders.dedup();
    folders
}

/// PBKDF2-HMAC-SHA256 iteration count for the folder password. 200k rounds costs a few tens of
/// milliseconds on a modern core — invisible at unlock time, expensive for offline guessing
/// against a leaked database.
const FOLDER_PASSWORD_ITERATIONS: u32 = 200_000;
/// Highest iteration count a stored hash may name and still be verified. Anything above is
/// corrupt data, not a stronger hash (see `parse_folder_password_hash`).
const FOLDER_PASSWORD_MAX_ITERATIONS: u32 = 1_000_000;
/// Longest folder password, in bytes, that can be set or verified. The unlock endpoint is
/// anonymous-reachable, so accepted password length is a work bound: past this, verification
/// is an immediate "no match" and setting one is a 400.
pub const MAX_FOLDER_PASSWORD_LEN: usize = 1024;
/// Salt length for [`hash_folder_password`]; a fresh random salt per hash, so two instances (or two
/// changes) with the same password never store the same hash.
const FOLDER_PASSWORD_SALT_LEN: usize = 16;
/// Derived-key length, and with it the payload of the stored format: one 32-byte block is all
/// PBKDF2 needs to produce.
const FOLDER_PASSWORD_DK_LEN: usize = 32;

/// Hashes a folder password for storage, in the self-describing
/// `pbkdf2:sha256$<iterations>$<salt_b64>$<dk_b64>` format [`verify_folder_password`] reads back,
/// so the iteration count can rise later without a flag day.
pub fn hash_folder_password(password: &str) -> String {
    let salt = rand::random::<[u8; FOLDER_PASSWORD_SALT_LEN]>();
    let dk = pbkdf2_hmac_sha256(password.as_bytes(), &salt, FOLDER_PASSWORD_ITERATIONS);
    format!(
        "pbkdf2:sha256${}${}${}",
        FOLDER_PASSWORD_ITERATIONS,
        base64::engine::general_purpose::STANDARD.encode(salt),
        base64::engine::general_purpose::STANDARD.encode(dk),
    )
}

/// Whether `password` matches a stored [`hash_folder_password`] value.
///
/// Anything that does not parse — wrong scheme, bad numbers, bad base64, a derived key of the wrong
/// length — is simply "no match": a corrupt hash must fail closed (nobody gets in) rather than
/// erroring the unlock endpoint open.
pub fn verify_folder_password(password: &str, stored: &str) -> bool {
    // Over the length cap nothing can match (the setter refuses such passwords), so fail
    // before doing any PBKDF2 work — the cap is the work bound.
    if password.len() > MAX_FOLDER_PASSWORD_LEN {
        return false;
    }
    let Some((iterations, salt, expected)) = parse_folder_password_hash(stored) else {
        return false;
    };
    let actual = pbkdf2_hmac_sha256(password.as_bytes(), &salt, iterations);
    // Constant-time compare, so the duration does not reveal how many leading bytes matched.
    let mut diff = 0u8;
    for (a, b) in actual.iter().zip(expected.iter()) {
        diff |= a ^ b;
    }
    diff == 0 && actual.len() == expected.len()
}

fn parse_folder_password_hash(stored: &str) -> Option<(u32, Vec<u8>, Vec<u8>)> {
    let mut parts = stored.split('$');
    if parts.next()? != "pbkdf2:sha256" {
        return None;
    }
    let iterations: u32 = parts.next()?.parse().ok()?;
    // Bounded above as well as below: a corrupt stored value naming billions of rounds would
    // turn every unlock attempt into a hang. The cap leaves 5x headroom over the 200k this
    // build writes, so raising the generated count later needs no format change.
    if iterations == 0 || iterations > FOLDER_PASSWORD_MAX_ITERATIONS {
        return None;
    }
    let salt = base64::engine::general_purpose::STANDARD
        .decode(parts.next()?)
        .ok()?;
    let expected = base64::engine::general_purpose::STANDARD
        .decode(parts.next()?)
        .ok()?;
    // The salt is exactly what `hash_folder_password` writes; anything else is not a hash this
    // build produced and is rejected rather than honored at an attacker-chosen length.
    if parts.next().is_some()
        || expected.len() != FOLDER_PASSWORD_DK_LEN
        || salt.len() != FOLDER_PASSWORD_SALT_LEN
    {
        return None;
    }
    Some((iterations, salt, expected))
}

/// PBKDF2 with HMAC-SHA256 as the PRF, one 32-byte block (the derived-key length is one block, so
/// block counter 1 is the whole computation). Hand-rolled on the `hmac` + `sha2` crates already in
/// the tree rather than a new dependency; the `U_1 = PRF(P, S || INT(1))` construction is the
/// standard one.
fn pbkdf2_hmac_sha256(
    password: &[u8],
    salt: &[u8],
    iterations: u32,
) -> [u8; FOLDER_PASSWORD_DK_LEN] {
    // The HMAC key schedule is built once and cloned per round. Rebuilding it per iteration
    // would re-hash the *password* on every round (HMAC hashes keys longer than its block
    // size), making verification cost O(iterations × password length) — an anonymous
    // CPU-exhaustion lever through the unlock endpoint. Cloning the initialized HMAC is
    // output-identical with O(1) setup per round.
    let template = Hmac::<Sha256>::new_from_slice(password).expect("hmac accepts any key length");
    fn prf(template: &Hmac<Sha256>, message: &[u8]) -> [u8; 32] {
        let mut mac = template.clone();
        mac.update(message);
        mac.finalize().into_bytes().into()
    }
    let mut block = Vec::with_capacity(salt.len() + 4);
    block.extend_from_slice(salt);
    block.extend_from_slice(&1u32.to_be_bytes());
    let mut u = prf(&template, &block);
    let mut t = u;
    for _ in 1..iterations {
        u = prf(&template, &u);
        for (acc, value) in t.iter_mut().zip(u.iter()) {
            *acc ^= value;
        }
    }
    t
}

/// serde is implemented for **persistence only**: Task 3 stores a whole pending `Settings` inside the
/// enrollment record, so it can be committed in one sled batch alongside the TOTP secret. It must
/// never be serialised into a response — the struct carries the site password and the Azure client
/// secret in plain text, which is why the API answers with `SettingsView` instead.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub site_title: String,
    pub site_password: String,
    /// Whether a visitor without an admin session may read files. `site_password` is on its way out
    /// (Task 4 replaces it with a TOTP admin login), and this flag is what replaces its "empty means
    /// open" rule.
    pub public_access: bool,
    pub stream_mode: StreamMode,
    pub site_logo: String,
    /// The folder the browser sees as its root, as a normalized drive path; "/" is the whole drive.
    #[serde(default = "default_root_path")]
    pub root_path: String,
    /// Folders (virtual paths under `root_path`) guarded by the unified folder password. Empty
    /// means nothing is locked.
    #[serde(default)]
    pub protected_folders: Vec<String>,
    /// The PBKDF2 hash of the unified folder password ([`hash_folder_password`]); empty means no
    /// password is set, in which case `protected_folders` locks nothing.
    #[serde(default)]
    pub folder_password_hash: String,
    /// Monotonic counter bumped on every folder-password change, so unlock cookies minted against
    /// an older password stop working at once.
    #[serde(default)]
    pub folder_password_version: u64,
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
/// `hasClientSecret`). Everything else, `public_access` included, is plain state and prints as such.
impl fmt::Debug for Settings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Settings")
            .field("site_title", &self.site_title)
            .field(
                "site_password",
                &format_args!("<set:{}>", !self.site_password.is_empty()),
            )
            .field("public_access", &self.public_access)
            .field("stream_mode", &self.stream_mode)
            .field("site_logo", &self.site_logo)
            .field("root_path", &self.root_path)
            .field("protected_folders", &self.protected_folders)
            .field(
                "folder_password_hash",
                &format_args!("<set:{}>", !self.folder_password_hash.is_empty()),
            )
            .field("folder_password_version", &self.folder_password_version)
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
            public_access: true,
            stream_mode: StreamMode::Redirect,
            site_logo: String::new(),
            root_path: "/".to_string(),
            protected_folders: Vec::new(),
            folder_password_hash: String::new(),
            folder_password_version: 0,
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
        let site_password = store
            .get_str("meta:site_password")?
            .unwrap_or(default.site_password);
        let public_access = match store.get_str(PUBLIC_ACCESS_KEY)? {
            // Only the two literals count; anything else in the key is corrupt and takes the
            // default, rather than silently locking every anonymous visitor out.
            Some(value) => match value.as_str() {
                "true" => true,
                "false" => false,
                _ => default.public_access,
            },
            // Written before this key existed: the site password was the only access switch, so a
            // protected instance migrates to private. An upgrade must never widen access.
            None => site_password.is_empty(),
        };
        Ok(Self {
            site_title: store
                .get_str("meta:site_title")?
                .unwrap_or(default.site_title),
            site_password,
            public_access,
            stream_mode,
            site_logo: store
                .get_str("meta:site_logo")?
                .unwrap_or(default.site_logo),
            root_path: match store.get_str(ROOT_PATH_KEY)? {
                Some(value) => {
                    normalize_root_path(&value).unwrap_or_else(|_| default.root_path.clone())
                }
                None => default.root_path.clone(),
            },
            protected_folders: load_protected_folders(store),
            folder_password_hash: store
                .get_str(FOLDER_PASSWORD_HASH_KEY)?
                .unwrap_or(default.folder_password_hash),
            folder_password_version: store
                .get_str(FOLDER_PASSWORD_VERSION_KEY)?
                .and_then(|value| value.parse().ok())
                .unwrap_or(default.folder_password_version),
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

    /// The thirteen settings keys, as one sled batch.
    ///
    /// Callers pass the batch they are already filling — Task 3 commits settings together with the
    /// enrollment record — so the whole set lands in a single write. `save` is the plain case.
    pub fn write_batch(&self, batch: &mut sled::Batch) {
        batch.insert(b"meta:site_title", self.site_title.as_bytes());
        batch.insert(b"meta:site_password", self.site_password.as_bytes());
        batch.insert(
            PUBLIC_ACCESS_KEY.as_bytes(),
            public_access_literal(self.public_access),
        );
        batch.insert(b"meta:stream_mode", self.stream_mode.as_str().as_bytes());
        batch.insert(b"meta:site_logo", self.site_logo.as_bytes());
        batch.insert(ROOT_PATH_KEY.as_bytes(), self.root_path.as_bytes());
        // The list is a single JSON value so it lands in the same batch as everything else: a
        // reader can never observe new folders guarded by the old password hash (or vice versa).
        batch.insert(
            PROTECTED_FOLDERS_KEY.as_bytes(),
            serde_json::to_vec(&self.protected_folders)
                .expect("a list of strings always serializes")
                .as_slice(),
        );
        batch.insert(
            FOLDER_PASSWORD_HASH_KEY.as_bytes(),
            self.folder_password_hash.as_bytes(),
        );
        batch.insert(
            FOLDER_PASSWORD_VERSION_KEY.as_bytes(),
            self.folder_password_version.to_string().as_bytes(),
        );
        batch.insert(b"meta:azure_tenant", self.tenant.as_bytes());
        batch.insert(b"meta:azure_client_id", self.client_id.as_bytes());
        batch.insert(b"meta:azure_client_secret", self.client_secret.as_bytes());
        batch.insert(b"meta:azure_redirect_uri", self.redirect_uri.as_bytes());
    }

    /// Applies every setting in one batch, so a reader can never observe a title from this write
    /// next to credentials from the last one (the hybrid the eight separate inserts allowed).
    pub fn save(&self, store: &Store) -> Result<()> {
        let mut batch = sled::Batch::default();
        self.write_batch(&mut batch);
        store.apply_batch(&batch)?;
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

    /// A single insert. Not durable on its own: sled may answer from its buffer and lose the write on
    /// an unclean exit, so callers that promise crash durability (a spent TOTP step, a committed
    /// enrollment) must follow it with [`Store::flush`].
    pub fn set_str(&self, key: &str, value: &str) -> Result<()> {
        self.db.insert(key, value.as_bytes())?;
        Ok(())
    }

    pub fn del(&self, key: &str) -> Result<()> {
        self.db.remove(key)?;
        Ok(())
    }

    /// Durably flushes the log, so a commit the caller has already reported as done survives a crash.
    ///
    /// `apply_batch` alone is not enough: sled may answer from its own buffer and lose the batch on an
    /// unclean exit, which for the enrollment commit would mean "confirmed" with nothing configured.
    pub fn flush(&self) -> Result<()> {
        self.db.flush()?;
        Ok(())
    }

    /// Applies a batch of writes and deletes as one atomic sled operation.
    pub fn apply_batch(&self, batch: &sled::Batch) -> Result<()> {
        // sled takes the batch by value, so callers that keep filling theirs pass a reference.
        self.db.apply_batch(batch.clone())?;
        Ok(())
    }

    /// The admin session version, `0` until the first enrollment writes one.
    ///
    /// A value that does not parse is an error, not a `0`: defaulting a corrupt version would
    /// invalidate every live session at once, and defaulting a corrupt time step would let an
    /// already-used TOTP code through.
    pub fn session_version(&self) -> Result<u64> {
        self.read_counter(ADMIN_SESSION_VERSION_KEY)
    }

    /// The Base32 TOTP secret of the admin, `None` while the instance is not yet enrolled.
    pub fn admin_secret(&self) -> Result<Option<String>> {
        self.get_str(ADMIN_TOTP_SECRET_KEY)
    }

    /// The newest TOTP time step accepted, `0` before the first successful code.
    pub fn last_totp_step(&self) -> Result<u64> {
        self.read_counter(ADMIN_LAST_TOTP_STEP_KEY)
    }

    /// The recovery ticket `nubeshelf admin recovery` wrote, if one is still on file.
    ///
    /// The rules match the pending-enrollment record, because the two are the same kind of object: a
    /// single JSON value, never the raw token, and a value that does not decode reads as **absent**
    /// rather than as an error. Absence is the safe answer — the instance still has to be entered
    /// through the CLI, and a corrupt byte must not be reported as "a ticket exists" and then
    /// consumed as one.
    ///
    /// Expiry is *not* checked here: whether a past deadline is an error or a silent "no ticket" is
    /// the caller's decision, so the record is returned and [`Store::delete_recovery_ticket`] is how
    /// the caller drops it.
    pub(crate) fn get_recovery_ticket(&self) -> Result<Option<RecoveryTicket>> {
        // `get_json_or_absent` is the lenient read, which is the policy this record wants: a broken
        // ticket must degrade to "run the command again", not to a 500 on the recovery route.
        self.get_json_or_absent(ADMIN_RECOVERY_TICKET_KEY)
    }

    /// Writes the recovery ticket as one value, so a half-written record is not observable.
    ///
    /// Not durable on its own: [`Store::flush`] is what makes the CLI's promise true, and the command
    /// flushes before it prints the token so a crash cannot show a human a token the store never kept.
    pub(crate) fn set_recovery_ticket(&self, ticket: &RecoveryTicket) -> Result<()> {
        self.set_json(ADMIN_RECOVERY_TICKET_KEY, ticket)
    }

    pub(crate) fn delete_recovery_ticket(&self) -> Result<()> {
        self.db.remove(ADMIN_RECOVERY_TICKET_KEY)?;
        Ok(())
    }

    fn read_counter(&self, key: &str) -> Result<u64> {
        match self.get_str(key)? {
            Some(value) => value
                .parse::<u64>()
                .with_context(|| format!("decode {key}")),
            None => Ok(0),
        }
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

    /// The lenient single-key read: an undecodable value is reported as absent rather than as an error.
    ///
    /// Used for the `progress:` keyspace, which §6.8 classes as discardable ("丢弃播放进度
    /// 不影响核心功能"). Progress is the most frequently written state in the app — every player tick
    /// can hit it — so a single torn row must degrade to "no progress" for that item instead of
    /// failing the request that reads it, which for the listing path would mean a 500 on `/api/list`.
    fn get_json_or_absent<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        match self.db.get(key)? {
            Some(value) => Ok(serde_json::from_slice(&value).ok()),
            None => Ok(None),
        }
    }

    pub(crate) fn set_json<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        let encoded = serde_json::to_vec(value).with_context(|| format!("encode {key}"))?;
        self.db.insert(key, encoded)?;
        Ok(())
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
    /// A row that fails to decode is skipped, mirroring the lenient single-key read: this feeds `progress`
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
            folder_password_hash: "folder-hash-marker".to_string(),
            ..Settings::default()
        };
        let printed = format!("{settings:?}");
        assert!(
            !printed.contains("hunter2"),
            "the site password leaked: {printed}"
        );
        assert!(
            !printed.contains("folder-hash-marker"),
            "the folder password hash leaked: {printed}"
        );
        assert!(
            printed.contains("folder_password_hash: <set:true>"),
            "the folder password set-ness flag missing: {printed}"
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

    /// `public_access` is a plain flag, not a credential: the hand-written `Debug` must still show it,
    /// or the impl stops being a usable diagnostic for the access model.
    #[test]
    fn debug_prints_public_access() {
        assert!(
            format!("{:?}", Settings::default()).contains("public_access: true"),
            "public_access missing from Debug"
        );
        let private = Settings {
            public_access: false,
            ..Settings::default()
        };
        assert!(
            format!("{private:?}").contains("public_access: false"),
            "public_access missing from Debug"
        );
    }

    /// Task 3 stores a whole pending `Settings` inside the enrollment record, so the struct has to
    /// survive a JSON round trip.
    #[test]
    fn settings_round_trip_through_json() {
        let saved = Settings {
            site_title: "我的云".into(),
            site_password: "pw".into(),
            public_access: false,
            stream_mode: StreamMode::Proxy,
            site_logo: "/logo.png".into(),
            root_path: "/".into(),
            protected_folders: vec!["/photos".into(), "/私密/文档".into()],
            folder_password_hash: hash_folder_password("folder-pw"),
            folder_password_version: 2,
            tenant: "consumers".into(),
            client_id: "cid".into(),
            client_secret: "secret".into(),
            redirect_uri: "https://drive.example/callback".into(),
        };
        let encoded = serde_json::to_string(&saved).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&encoded).unwrap(), saved);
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
        assert!(st.protected_folders.is_empty());
        assert_eq!(st.folder_password_hash, "");
        assert_eq!(st.folder_password_version, 0);
        assert_eq!(st.site_logo, "");
        assert_eq!(st.client_id, "");
        assert_eq!(st.client_secret, "");
        assert_eq!(st.redirect_uri, "");
        assert_eq!(st.root_path, "/");
    }

    #[test]
    fn settings_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let saved = Settings {
            site_title: "我的云".into(),
            site_password: "pw".into(),
            public_access: false,
            stream_mode: StreamMode::Proxy,
            site_logo: "/logo.png".into(),
            root_path: "/".into(),
            protected_folders: vec!["/photos".into(), "/私密/文档".into()],
            folder_password_hash: hash_folder_password("folder-pw"),
            folder_password_version: 2,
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
    fn root_path_defaults_and_missing_key_is_slash() {
        assert_eq!(Settings::default().root_path, "/");
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        assert_eq!(Settings::load(&s).unwrap().root_path, "/");
        // 空串与损坏值同样回退 "/"，不能起不来服务
        s.set_str("meta:root_path", "").unwrap();
        assert_eq!(Settings::load(&s).unwrap().root_path, "/");
        s.set_str("meta:root_path", "/a/../b").unwrap();
        assert_eq!(Settings::load(&s).unwrap().root_path, "/");
        // 合法但未归一的存量值在读出时归一
        s.set_str("meta:root_path", "/Photos/2024/").unwrap();
        assert_eq!(Settings::load(&s).unwrap().root_path, "/photos/2024");
    }

    #[test]
    fn root_path_roundtrips_through_save_load_and_json() {
        let saved = Settings {
            root_path: "/photos/2024".into(),
            ..Settings::default()
        };
        let d = tempfile::tempdir().unwrap();
        {
            let s = store(d.path());
            saved.save(&s).unwrap();
        }
        let s = store(d.path());
        assert_eq!(Settings::load(&s).unwrap(), saved);
        // 待绑定记录里的旧 JSON（无 root_path 字段）解码为 "/"
        let legacy: Settings = serde_json::from_str(
            r#"{"site_title":"t","site_password":"","public_access":true,"stream_mode":"redirect","site_logo":"","tenant":"organizations","client_id":"","client_secret":"","redirect_uri":""}"#,
        )
        .unwrap();
        assert_eq!(legacy.root_path, "/");
        // The folder-password fields did not exist in that JSON either: they take their defaults,
        // so an in-flight enrollment record from before the upgrade stays locked-by-nothing.
        assert!(legacy.protected_folders.is_empty());
        assert_eq!(legacy.folder_password_hash, "");
        assert_eq!(legacy.folder_password_version, 0);
    }

    /// The hand-rolled PBKDF2 must be the real PBKDF2: a self-consistent-but-wrong construction
    /// would still round-trip hash->verify, so pin it to the published known-answer vector
    /// (password "password", salt "salt", 1 iteration).
    #[test]
    fn pbkdf2_hmac_sha256_matches_the_known_answer_vector() {
        let dk = pbkdf2_hmac_sha256(b"password", b"salt", 1);
        let hex: String = dk.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(
            hex,
            "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b"
        );
    }

    #[test]
    fn folder_password_hash_verifies_only_the_exact_password() {
        let stored = hash_folder_password("folder-pw");
        assert!(stored.starts_with("pbkdf2:sha256$200000$"), "{stored}");
        assert!(verify_folder_password("folder-pw", &stored));
        // Trailing whitespace is part of the password: near-misses must not verify.
        assert!(!verify_folder_password("folder-pw ", &stored));
        assert!(!verify_folder_password(" folder-pw", &stored));
        assert!(!verify_folder_password("", &stored));
        assert!(!verify_folder_password("wrong", &stored));
        // A fresh random salt per hash: the same password never stores the same value twice.
        assert_ne!(stored, hash_folder_password("folder-pw"));
    }

    #[test]
    fn folder_password_verify_rejects_corrupt_hashes() {
        let stored = hash_folder_password("folder-pw");
        for corrupt in [
            "",
            "garbage",
            "pbkdf2:sha1$200000$AAAA$AAAA",
            "pbkdf2:sha256$0$AAAA$AAAA",
            "pbkdf2:sha256$NaN$AAAA$AAAA",
            "pbkdf2:sha256$200000$not-base64!$AAAA",
            "pbkdf2:sha256$200000$AAAA$AAAA",
            "pbkdf2:sha256$200000$AAAA$AAAA$extra",
        ] {
            assert!(
                !verify_folder_password("folder-pw", corrupt),
                "corrupt hash {corrupt:?} verified"
            );
        }
        // A well-formed hash with one character flipped is a wrong password, not a match.
        let mut tampered = stored.clone();
        let last = tampered.pop().unwrap();
        tampered.push(if last == 'A' { 'B' } else { 'A' });
        assert!(!verify_folder_password("folder-pw", &tampered));
    }

    /// The 1-iteration vector cannot catch a broken accumulation loop (there is no second round
    /// to XOR), so pin a published multi-iteration vector too (c=2, same inputs).
    #[test]
    fn pbkdf2_hmac_sha256_matches_a_multi_iteration_vector() {
        let dk = pbkdf2_hmac_sha256(b"password", b"salt", 2);
        let hex: String = dk.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(
            hex,
            "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43"
        );
    }

    /// A stored hash is data, and corrupt data must not be able to turn verification into
    /// unbounded work: iteration counts past the cap and non-standard salt lengths do not parse.
    #[test]
    fn folder_password_parse_bounds_iterations_and_salt() {
        let stored = hash_folder_password("folder-pw");
        let mut parts: Vec<&str> = stored.split('$').collect();
        assert_eq!(parts.len(), 4);

        parts[1] = "1000001";
        let huge_iterations = parts.join("$");
        assert!(parse_folder_password_hash(&huge_iterations).is_none());

        let mut parts: Vec<&str> = stored.split('$').collect();
        parts[2] = "";
        let empty_salt = parts.join("$");
        assert!(parse_folder_password_hash(&empty_salt).is_none());
        assert!(!verify_folder_password("folder-pw", &empty_salt));

        // And a hash this build writes still parses.
        assert!(parse_folder_password_hash(&stored).is_some());
    }

    /// Past [`MAX_FOLDER_PASSWORD_LEN`] a password can never verify, whatever hash it is
    /// checked against — the length cap is a work bound on the anonymous unlock endpoint, and
    /// `PUT /api/settings` refuses to set anything longer, so no legitimate password is lost.
    #[test]
    fn folder_password_verify_rejects_passwords_over_the_length_cap() {
        let too_long = "a".repeat(MAX_FOLDER_PASSWORD_LEN + 1);
        let stored = hash_folder_password(&too_long);
        assert!(!verify_folder_password(&too_long, &stored));
        // Exactly at the cap still verifies.
        let at_cap = "a".repeat(MAX_FOLDER_PASSWORD_LEN);
        let stored = hash_folder_password(&at_cap);
        assert!(verify_folder_password(&at_cap, &stored));
    }

    #[test]
    fn protected_folders_load_leniently_and_normalize() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        // Entries are normalized (case, trailing slash), invalid ones dropped, dupes removed,
        // and the list comes back sorted.
        s.set_str(
            "meta:protected_folders",
            r#"["/私密/文档/","/Photos","../escape","/photos","","  "]"#,
        )
        .unwrap();
        assert_eq!(
            Settings::load(&s).unwrap().protected_folders,
            vec!["/photos".to_string(), "/私密/文档".to_string()]
        );
        // An explicit "/" entry is deliberate (protect the whole drive) and survives the load.
        s.set_str("meta:protected_folders", r#"["/"]"#).unwrap();
        assert_eq!(Settings::load(&s).unwrap().protected_folders, vec!["/"]);
        // A wholly corrupt value locks nothing rather than failing the load.
        s.set_str("meta:protected_folders", "not json").unwrap();
        assert!(Settings::load(&s).unwrap().protected_folders.is_empty());
        s.set_str("meta:protected_folders", r#"{"a":1}"#).unwrap();
        assert!(Settings::load(&s).unwrap().protected_folders.is_empty());
        // A corrupt version counter reads as the default 0, like every other lenient reader here.
        s.set_str("meta:folder_password_version", "NaN").unwrap();
        assert_eq!(Settings::load(&s).unwrap().folder_password_version, 0);
    }

    #[test]
    fn public_access_defaults_to_true() {
        assert!(Settings::default().public_access);

        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        assert!(Settings::load(&s).unwrap().public_access);
    }

    /// A private drive has to stay private across a restart: `false` is persisted, not recomputed.
    #[test]
    fn public_access_false_survives_a_save_and_reload() {
        let d = tempfile::tempdir().unwrap();
        {
            let s = store(d.path());
            let settings = Settings {
                public_access: false,
                ..Settings::default()
            };
            settings.save(&s).unwrap();
            assert_eq!(
                s.get_str("meta:public_access").unwrap().as_deref(),
                Some("false")
            );
        }
        let s = store(d.path());
        assert!(!Settings::load(&s).unwrap().public_access);

        // And back to public, so the flag is not write-once.
        let public = Settings {
            public_access: true,
            ..Settings::default()
        };
        public.save(&s).unwrap();
        assert_eq!(
            s.get_str("meta:public_access").unwrap().as_deref(),
            Some("true")
        );
        assert!(Settings::load(&s).unwrap().public_access);
    }

    /// The key is written as the two literals `true` / `false` and nothing else, and a value that is
    /// neither is treated as the default rather than as "private" or a hard error.
    #[test]
    fn public_access_is_stored_as_a_plain_literal_and_a_corrupt_value_defaults_to_public() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        for (stored, expected) in [
            ("true", true),
            ("false", false),
            // Anything else is corrupt: a stray space, a JSON literal, a number, an empty value.
            ("TRUE", true),
            (" true", true),
            ("true ", true),
            ("1", true),
            ("0", true),
            (r#""false""#, true),
            ("", true),
            ("not-a-bool", true),
        ] {
            s.set_str("meta:public_access", stored).unwrap();
            assert_eq!(
                Settings::load(&s).unwrap().public_access,
                expected,
                "value {stored:?}"
            );
        }
    }

    /// An upgrade must never silently make a private drive public. Before this key existed, the only
    /// access switch was "is a site password set", so that is what the migration reads.
    #[test]
    fn a_legacy_instance_without_the_key_migrates_from_the_site_password() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());

        // Legacy and password-protected -> private.
        s.set_str("meta:site_password", "hunter2").unwrap();
        assert!(!Settings::load(&s).unwrap().public_access);

        // Legacy and open -> public.
        s.del("meta:site_password").unwrap();
        assert!(Settings::load(&s).unwrap().public_access);

        // An empty password is the same as no password.
        s.set_str("meta:site_password", "").unwrap();
        assert!(Settings::load(&s).unwrap().public_access);

        // Once the key exists it is authoritative, even against a password-protected legacy row.
        s.set_str("meta:site_password", "hunter2").unwrap();
        s.set_str("meta:public_access", "true").unwrap();
        assert!(Settings::load(&s).unwrap().public_access);
        s.set_str("meta:public_access", "false").unwrap();
        s.del("meta:site_password").unwrap();
        assert!(!Settings::load(&s).unwrap().public_access);
    }

    #[test]
    fn admin_meta_readers_default_when_absent() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        assert_eq!(s.session_version().unwrap(), 0);
        assert_eq!(s.admin_secret().unwrap(), None);
        assert_eq!(s.last_totp_step().unwrap(), 0);
    }

    #[test]
    fn admin_meta_readers_return_what_was_written() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        s.set_str("meta:admin_session_version", "7").unwrap();
        s.set_str("meta:admin_totp_secret", "JBSWY3DPEHPK3PXP")
            .unwrap();
        s.set_str("meta:admin_last_totp_step", "123456789").unwrap();
        assert_eq!(s.session_version().unwrap(), 7);
        assert_eq!(
            s.admin_secret().unwrap().as_deref(),
            Some("JBSWY3DPEHPK3PXP")
        );
        assert_eq!(s.last_totp_step().unwrap(), 123_456_789);
    }

    /// A corrupt counter must not read as zero — that would replay an accepted TOTP step and reset
    /// every admin session — so the readers report the error rather than guessing.
    #[test]
    fn corrupt_admin_counters_are_an_error_not_a_default() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        s.set_str("meta:admin_session_version", "not-a-number")
            .unwrap();
        assert!(
            s.session_version().is_err(),
            "a corrupt session version read as Ok"
        );

        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        s.set_str("meta:admin_last_totp_step", "-1").unwrap();
        assert!(
            s.last_totp_step().is_err(),
            "a corrupt time step read as Ok"
        );
    }

    #[test]
    fn apply_batch_writes_and_deletes_in_one_call() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        s.set_str("meta:old", "gone").unwrap();

        let mut batch = sled::Batch::default();
        batch.insert(b"meta:a", b"1");
        batch.insert(b"meta:b", b"2");
        batch.remove(b"meta:old");
        s.apply_batch(&batch).unwrap();

        assert_eq!(s.get_str("meta:a").unwrap().as_deref(), Some("1"));
        assert_eq!(s.get_str("meta:b").unwrap().as_deref(), Some("2"));
        assert_eq!(s.get_str("meta:old").unwrap(), None);
    }

    /// An empty batch is a no-op, so a caller that filtered everything out cannot wipe state.
    #[test]
    fn apply_batch_with_no_operations_changes_nothing() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        s.set_str("meta:a", "1").unwrap();
        s.apply_batch(&sled::Batch::default()).unwrap();
        assert_eq!(s.get_str("meta:a").unwrap().as_deref(), Some("1"));
    }

    /// The point of the batch: one `save` lands as a single write, so a reader can never observe a
    /// settings set made of some old keys and some new ones.
    #[test]
    fn save_writes_all_thirteen_settings_keys() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        Settings::default().save(&s).unwrap();
        let keys: Vec<String> = s
            .scan_prefix("meta:")
            .unwrap()
            .into_iter()
            .map(|(key, _)| key)
            .filter(|key| key != "meta:session_secret")
            .collect();
        assert_eq!(
            keys,
            vec![
                "meta:azure_client_id",
                "meta:azure_client_secret",
                "meta:azure_redirect_uri",
                "meta:azure_tenant",
                "meta:folder_password_hash",
                "meta:folder_password_version",
                "meta:protected_folders",
                "meta:public_access",
                "meta:root_path",
                "meta:site_logo",
                "meta:site_password",
                "meta:site_title",
                "meta:stream_mode",
            ]
        );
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
