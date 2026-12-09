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

/// The body both `POST /api/favorites` and `POST /api/recent` accept.
///
/// The backend decodes one `ItemBody` for the two endpoints and stores the four fields
/// verbatim, which is why `kind` is a free string here while `Item.kind` is the closed
/// five-way union: the server never validates it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemSnapshot {
    pub item_id: String,
    pub name: String,
    pub path: String,
    pub kind: String,
}

/// A favourited item; the panel shows this snapshot rather than re-resolving the item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Favorite {
    pub item_id: String,
    pub name: String,
    pub path: String,
    pub kind: String,
    pub added_at: i64,
}

/// A recently opened item, deduplicated per file over a short window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recent {
    pub item_id: String,
    pub name: String,
    pub path: String,
    pub kind: String,
    pub opened_at: i64,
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
            r#"{"siteTitle":"t","siteLogo":"","rootPath":"/photos","publicAccess":false,"streamMode":"proxy","tenant":"tenant-id","clientId":"client-id","hasClientSecret":true,"redirectUri":"https://example/cb"}"#,
        )
        .unwrap();
        assert_eq!(view.site_title, "t");
        assert_eq!(view.root_path, "/photos");
        assert!(!view.public_access);
        assert_eq!(view.stream_mode, StreamMode::Proxy);
        assert_eq!(view.client_id, "client-id");
        assert!(view.has_client_secret);
        assert_eq!(view.redirect_uri, "https://example/cb");
        let wire = serde_json::to_string(&view).unwrap();
        assert!(wire.contains("\"streamMode\":\"proxy\""), "{wire}");
        assert!(wire.contains("\"hasClientSecret\":true"), "{wire}");
        assert!(wire.contains("\"redirectUri\""), "{wire}");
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

    #[test]
    fn snapshot_favorite_recent_keep_kind_as_free_string() {
        let snapshot: ItemSnapshot = serde_json::from_str(
            r#"{"itemId":"i1","name":"a.mp4","path":"/相册/a.mp4","kind":"video"}"#,
        )
        .unwrap();
        assert_eq!(snapshot.item_id, "i1");
        assert_eq!(snapshot.kind, "video");
        // A kind the listing never produces must round-trip verbatim (backend stores it unvalidated).
        let weird = ItemSnapshot {
            item_id: "i2".to_string(),
            name: "x".to_string(),
            path: "/x".to_string(),
            kind: "hologram".to_string(),
        };
        let wire = serde_json::to_string(&weird).unwrap();
        assert!(wire.contains("\"itemId\":\"i2\""), "{wire}");
        assert!(wire.contains("\"kind\":\"hologram\""), "{wire}");
        assert_eq!(serde_json::from_str::<ItemSnapshot>(&wire).unwrap(), weird);

        let favorite: Favorite = serde_json::from_str(
            r#"{"itemId":"i1","name":"a.mp4","path":"/a.mp4","kind":"video","addedAt":1700000000000}"#,
        )
        .unwrap();
        assert_eq!(favorite.added_at, 1_700_000_000_000);
        assert_eq!(favorite.kind, "video");

        let recent: Recent = serde_json::from_str(
            r#"{"itemId":"i1","name":"a.mp4","path":"/a.mp4","kind":"video","openedAt":1700000001000}"#,
        )
        .unwrap();
        assert_eq!(recent.opened_at, 1_700_000_001_000);
        assert!(serde_json::to_string(&recent)
            .unwrap()
            .contains("\"openedAt\":1700000001000"));
        assert!(serde_json::to_string(&favorite)
            .unwrap()
            .contains("\"addedAt\":1700000000000"));
    }
}
