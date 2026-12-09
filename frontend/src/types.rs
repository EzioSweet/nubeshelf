//! The wire types of the JSON API, mirroring `src/web/api.rs` field for field.
//!
//! Every field is camelCase: the backend serialises with
//! `#[serde(rename_all = "camelCase")]`, so these structs do the same. Nothing here is
//! configurable at runtime — the backend reads no config file and no environment variable,
//! so the frontend reads none either.

use serde::{Deserialize, Serialize};

/// How media reaches the browser: a Graph direct link, or relayed through this server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamMode {
    Redirect,
    Proxy,
}

/// The five kinds the backend classifies a drive item into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    Folder,
    Image,
    Video,
    Audio,
    File,
}

/// How far into a media file playback had reached.
///
/// The backend stores an `updatedAt` alongside these two numbers, but deliberately does not
/// put it on the wire, so it is absent here too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub position_ms: u64,
    pub duration_ms: u64,
}

/// A single drive entry as returned by the listing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    pub name: String,
    pub kind: ItemKind,
    /// `None` for a folder.
    pub size: Option<u64>,
    /// ISO 8601, `None` when the drive does not report one.
    pub modified: Option<String>,
    /// Only ever set for image/video/audio; a folder or an ordinary file has no playback position.
    pub progress: Option<Progress>,
}

/// `GET /api/settings` — the stored settings, for the admin page.
///
/// Admin-only, so it may carry the registration: `hasClientSecret` is the only trace of the
/// Azure secret. One field per field of the backend's `SettingsView`, and no more.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    pub site_title: String,
    pub site_logo: String,
    pub root_path: String,
    /// Whether anonymous visitors may read files. Directory locks apply in both positions.
    pub public_access: bool,
    pub stream_mode: StreamMode,
    pub tenant: String,
    pub client_id: String,
    /// The secret itself is never sent down; this is the only trace of it on the wire.
    pub has_client_secret: bool,
    pub redirect_uri: String,
    /// Virtual paths guarded by the unified folder password, in the same view as `root_path`.
    pub protected_folders: Vec<String>,
    /// Whether a folder password is set; the hash itself is never sent down.
    pub has_folder_password: bool,
}

/// `GET /api/config` — the landing state machine's whole input, and public.
///
/// Seven fields and deliberately no Azure prefill: what names the tenant, client id and
/// callback address belongs to `/api/settings`, which is admin-only. Nothing here is a
/// secret, so an anonymous visitor may read it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    pub site_title: String,
    pub site_logo: String,
    /// `false` makes every anonymous read answer 401 `unauthorized`, a normal configuration
    /// rather than an expired session.
    pub public_access: bool,
    /// An authenticator has been bound.
    pub admin_configured: bool,
    /// The instance was never configured at all.
    pub setup_required: bool,
    /// A legacy site password is still the only credential.
    pub migration_required: bool,
    /// A refresh token exists — a later fact than a `clientId`.
    pub authorized: bool,
}

/// `GET /api/me` — is this browser the admin, and may it read files.
///
/// `canRead` is `publicAccess || adminAuthenticated`, so a single call answers both halves
/// of the guard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeResponse {
    pub admin_authenticated: bool,
    pub can_read: bool,
}

/// A pending TOTP enrollment: the QR to scan, and when the record expires.
///
/// Exactly two fields: the secret and the `otpauth://` URI stay server-side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Enrollment {
    pub qr_data_url: String,
    /// Unix seconds. Past this the pending record is gone and the code cannot be confirmed.
    pub expires_at: i64,
}

/// `GET /api/list`. When `locked` is true the directory demands a password: `items` is empty
/// and `locked_at` names the ancestor that wants unlocking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListResponse {
    pub path: String,
    pub locked: bool,
    pub locked_at: Option<String>,
    pub truncated: bool,
    pub items: Vec<Item>,
}

/// One whole-drive search hit (`GET /api/search`): the listing fields
/// plus the full virtual path the hit was found at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchItem {
    pub id: String,
    pub name: String,
    pub kind: ItemKind,
    /// `None` for a folder.
    pub size: Option<u64>,
    pub modified: Option<String>,
    pub path: String,
    pub progress: Option<Progress>,
}

/// `GET /api/search`'s answer. While the background index builds (or
/// rebuilds after a root change), `ready` is false and `items` empty —
/// the caller polls. `error` carries the last build failure's sentence
/// when nothing is in flight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResponse {
    pub ready: bool,
    pub building: bool,
    pub error: Option<String>,
    pub items: Vec<SearchItem>,
    pub truncated: bool,
    pub index_complete: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_kind_uses_lowercase_wire_names() {
        for (kind, wire) in [
            (ItemKind::Folder, "\"folder\""),
            (ItemKind::Image, "\"image\""),
            (ItemKind::Video, "\"video\""),
            (ItemKind::Audio, "\"audio\""),
            (ItemKind::File, "\"file\""),
        ] {
            assert_eq!(serde_json::to_string(&kind).unwrap(), wire);
            assert_eq!(serde_json::from_str::<ItemKind>(wire).unwrap(), kind);
        }
    }

    #[test]
    fn stream_mode_uses_lowercase_wire_names() {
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
    }

    #[test]
    fn config_matches_backend_wire_shape() {
        let config: Config = serde_json::from_str(
            r#"{"siteTitle":"云","siteLogo":"🗂️","publicAccess":true,"adminConfigured":false,"setupRequired":true,"migrationRequired":false,"authorized":false}"#,
        )
        .unwrap();
        assert_eq!(config.site_title, "云");
        assert_eq!(config.site_logo, "🗂️");
        assert!(config.public_access);
        assert!(!config.admin_configured);
        assert!(config.setup_required);
        assert!(!config.migration_required);
        assert!(!config.authorized);
        let wire = serde_json::to_string(&config).unwrap();
        assert!(wire.contains("\"siteTitle\""), "{wire}");
        assert!(wire.contains("\"publicAccess\""), "{wire}");
        assert!(wire.contains("\"adminConfigured\""), "{wire}");
        assert!(wire.contains("\"migrationRequired\""), "{wire}");
        assert!(!wire.contains("site_title"), "{wire}");
    }

    #[test]
    fn me_response_matches_wire_shape() {
        let me: MeResponse =
            serde_json::from_str(r#"{"adminAuthenticated":true,"canRead":true}"#).unwrap();
        assert!(me.admin_authenticated);
        assert!(me.can_read);
        let wire = serde_json::to_string(&me).unwrap();
        assert!(wire.contains("\"adminAuthenticated\""), "{wire}");
        assert!(wire.contains("\"canRead\""), "{wire}");
    }

    #[test]
    fn settings_view_matches_wire_shape() {
        let view: SettingsView = serde_json::from_str(
            r#"{"siteTitle":"t","siteLogo":"","rootPath":"/photos","publicAccess":false,"streamMode":"proxy","tenant":"tenant-id","clientId":"client-id","hasClientSecret":true,"redirectUri":"https://example/cb","protectedFolders":["/photos/2024"],"hasFolderPassword":true}"#,
        )
        .unwrap();
        assert_eq!(view.site_title, "t");
        assert_eq!(view.root_path, "/photos");
        assert!(!view.public_access);
        assert_eq!(view.stream_mode, StreamMode::Proxy);
        assert_eq!(view.client_id, "client-id");
        assert!(view.has_client_secret);
        assert_eq!(view.redirect_uri, "https://example/cb");
        assert_eq!(view.protected_folders, vec!["/photos/2024".to_string()]);
        assert!(view.has_folder_password);
        let wire = serde_json::to_string(&view).unwrap();
        assert!(wire.contains("\"streamMode\":\"proxy\""), "{wire}");
        assert!(wire.contains("\"hasClientSecret\":true"), "{wire}");
        assert!(wire.contains("\"redirectUri\""), "{wire}");
        assert!(
            wire.contains("\"protectedFolders\":[\"/photos/2024\"]"),
            "{wire}"
        );
        assert!(wire.contains("\"hasFolderPassword\":true"), "{wire}");
    }

    #[test]
    fn enrollment_matches_wire_shape() {
        let enrollment: Enrollment = serde_json::from_str(
            r#"{"qrDataUrl":"data:image/png;base64,x","expiresAt":1800000000}"#,
        )
        .unwrap();
        assert_eq!(enrollment.qr_data_url, "data:image/png;base64,x");
        assert_eq!(enrollment.expires_at, 1_800_000_000);
    }

    #[test]
    fn progress_uses_u64_millis() {
        let progress: Progress =
            serde_json::from_str(r#"{"positionMs":61000,"durationMs":3661000}"#).unwrap();
        assert_eq!(
            progress,
            Progress {
                position_ms: 61_000,
                duration_ms: 3_661_000,
            }
        );
        // Deliberately no updatedAt on the wire.
        let wire = serde_json::to_string(&progress).unwrap();
        assert_eq!(wire, r#"{"positionMs":61000,"durationMs":3661000}"#);
    }

    #[test]
    fn item_and_list_response_match_wire_shape() {
        let list: ListResponse = serde_json::from_str(
            r#"{"path":"/相册","locked":false,"lockedAt":null,"truncated":false,"items":[{"id":"1","name":"a.mp4","kind":"video","size":123,"modified":"2024-06-01T00:00:00Z","progress":{"positionMs":5,"durationMs":9}},{"id":"2","name":"sub","kind":"folder","size":null,"modified":null,"progress":null}]}"#,
        )
        .unwrap();
        assert_eq!(list.path, "/相册");
        assert!(!list.locked);
        assert_eq!(list.locked_at, None);
        assert!(!list.truncated);
        assert_eq!(list.items.len(), 2);
        assert_eq!(list.items[0].kind, ItemKind::Video);
        assert_eq!(list.items[0].size, Some(123));
        assert_eq!(
            list.items[0].progress,
            Some(Progress {
                position_ms: 5,
                duration_ms: 9,
            })
        );
        assert_eq!(list.items[1].kind, ItemKind::Folder);
        assert_eq!(list.items[1].size, None);
        assert_eq!(list.items[1].modified, None);
        assert_eq!(list.items[1].progress, None);
    }

    #[test]
    fn locked_list_response_matches_wire_shape() {
        let list: ListResponse = serde_json::from_str(
            r#"{"path":"/a/b","locked":true,"lockedAt":"/a","truncated":false,"items":[]}"#,
        )
        .unwrap();
        assert!(list.locked);
        assert_eq!(list.locked_at.as_deref(), Some("/a"));
        assert!(list.items.is_empty());
    }
}
