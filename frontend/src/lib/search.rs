//! Directory search: the pure half of the browser toolbar's filter box.
//!
//! Filtering is client-side over the already-loaded listing (the store's
//! items arrive sorted; search only narrows them, never refetches). The
//! query is component state in `BrowserView`, reset on every directory
//! change — it filters *this* folder, it is not a URL-deep-linkable state
//! the way `?preview=` is.

use crate::types::Item;

/// The listing narrowed to entries whose name contains `query`
/// (case-insensitive, surrounding whitespace ignored). An empty or
/// all-whitespace query is no filter at all: the whole listing, in order.
pub fn filter_items(items: &[Item], query: &str) -> Vec<Item> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return items.to_vec();
    }
    items
        .iter()
        .filter(|item| item.name.to_lowercase().contains(&needle))
        .cloned()
        .collect()
}

/// Whether the `/` shortcut is blocked by whatever owns the screen
/// right now: an open preview (by query) or any modal dialog in the DOM
/// (preview overlay, lock modal). Focusing the search box underneath an
/// overlay would silently filter the listing behind it.
pub fn search_blocked_by_overlay(preview_active: bool, dialog_present: bool) -> bool {
    preview_active || dialog_present
}

/// Whether a `/` keypress should move focus into the search box: only for
/// the bare slash, and never while the visitor is already typing into an
/// input, textarea, select or other editable target (there the slash is
/// text the visitor meant to type).
pub fn should_focus_search(key: &str, target_editable: bool) -> bool {
    key == "/" && !target_editable
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ItemKind;

    fn item(name: &str) -> Item {
        Item {
            id: name.to_string(),
            name: name.to_string(),
            kind: ItemKind::File,
            size: Some(1),
            modified: None,
            progress: None,
        }
    }

    fn names(items: &[Item]) -> Vec<&str> {
        items.iter().map(|i| i.name.as_str()).collect()
    }

    #[test]
    fn empty_and_blank_queries_keep_everything_in_order() {
        let items = vec![item("b.txt"), item("A.md"), item("相册.jpg")];
        assert_eq!(
            names(&filter_items(&items, "")),
            ["b.txt", "A.md", "相册.jpg"]
        );
        assert_eq!(
            names(&filter_items(&items, "  ")),
            ["b.txt", "A.md", "相册.jpg"]
        );
    }

    #[test]
    fn match_is_case_insensitive_and_trimmed() {
        let items = vec![item("Ubuntu.iso"), item("notes.md"), item("UBUNTU.sum")];
        assert_eq!(
            names(&filter_items(&items, " ubuntu ")),
            ["Ubuntu.iso", "UBUNTU.sum"]
        );
    }

    #[test]
    fn chinese_substring_matches_and_nonmatch_is_empty() {
        let items = vec![item("我的相册"), item("照片.png")];
        assert_eq!(names(&filter_items(&items, "相册")), ["我的相册"]);
        assert!(filter_items(&items, "不存在").is_empty());
        assert!(filter_items(&[], "anything").is_empty());
    }

    #[test]
    fn shortcut_blocked_by_preview_or_any_dialog() {
        assert!(!search_blocked_by_overlay(false, false));
        assert!(search_blocked_by_overlay(true, false));
        assert!(search_blocked_by_overlay(false, true));
        assert!(search_blocked_by_overlay(true, true));
    }

    #[test]
    fn slash_focuses_only_outside_editable_targets() {
        assert!(should_focus_search("/", false));
        assert!(!should_focus_search("/", true));
        assert!(!should_focus_search("a", false));
        assert!(!should_focus_search("", false));
    }
}
