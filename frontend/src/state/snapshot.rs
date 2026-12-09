//! The snapshot body the state endpoints take, and the one way to build it
//! from a listing entry.
//!
//! A port of the old Solid `frontend/src/stores/snapshot.ts`. Both
//! `POST /api/favorites` and `POST /api/recent` accept the same four fields —
//! the backend decodes one `ItemBody` for both (`src/web/api.rs`) — so there
//! is one builder here. The `itemId` is the OneDrive item id and the only key
//! the server knows; `path` is a *snapshot*: display and navigation, nothing
//! more. A file renamed after it was saved keeps its old path in the row, so
//! clicking it lands on a 404 — that is the accepted cost of storing a path
//! rather than re-resolving an id (spec §6.8), not a bug to paper over here.

use crate::lib::path::normalize_drive_path;
use crate::types::{Item, ItemKind, ItemSnapshot};

/// The listing kind as the free-string wire value the snapshot carries.
pub fn kind_str(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Folder => "folder",
        ItemKind::Image => "image",
        ItemKind::Video => "video",
        ItemKind::Audio => "audio",
        ItemKind::File => "file",
    }
}

/// The row to send for a listing entry opened at `path`.
///
/// `path` is normalised so the root is `/` rather than `""`: an empty path
/// renders as a blank row and navigates nowhere, and a favourited drive root
/// is a perfectly ordinary thing to have saved. Display spelling is kept —
/// normalisation only shapes slashes, it does not case-fold.
pub fn item_snapshot(item: &Item, path: &str) -> ItemSnapshot {
    ItemSnapshot {
        item_id: item.id.clone(),
        name: item.name.clone(),
        path: normalize_drive_path(path),
        kind: kind_str(item.kind).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ItemKind;

    fn item(kind: ItemKind, name: &str) -> Item {
        Item {
            id: "01ABCDEF".to_string(),
            name: name.to_string(),
            kind,
            size: Some(82237),
            modified: Some("2024-02-12T00:00:00Z".to_string()),
            progress: None,
        }
    }

    #[test]
    fn item_snapshot_is_the_four_field_body_keyed_by_id() {
        let snap = item_snapshot(&item(ItemKind::Video, "clip.mp4"), "/相册/clip.mp4");
        assert_eq!(
            snap.item_id, "01ABCDEF",
            "the id is the key, never the path"
        );
        assert_eq!(snap.name, "clip.mp4");
        assert_eq!(snap.path, "/相册/clip.mp4");
        assert_eq!(snap.kind, "video");
    }

    #[test]
    fn item_snapshot_keeps_folder_kind_and_normalizes_root() {
        let folder = item_snapshot(&item(ItemKind::Folder, "根目录"), "");
        assert_eq!(folder.kind, "folder");
        assert_eq!(folder.path, "/", "an empty path normalizes to the root");
    }

    #[test]
    fn item_snapshot_drops_doubled_slash_and_keeps_display_spelling() {
        let snap = item_snapshot(&item(ItemKind::Video, "My Clip.mp4"), "/相册//My Clip.mp4");
        assert_eq!(snap.path, "/相册/My Clip.mp4");
    }

    #[test]
    fn kind_str_covers_every_listing_kind() {
        assert_eq!(kind_str(ItemKind::Folder), "folder");
        assert_eq!(kind_str(ItemKind::Image), "image");
        assert_eq!(kind_str(ItemKind::Video), "video");
        assert_eq!(kind_str(ItemKind::Audio), "audio");
        assert_eq!(kind_str(ItemKind::File), "file");
    }
}
