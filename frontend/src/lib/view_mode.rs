//! The browser's grid/list preference, remembered between visits.
//!
//! Same shape as [`crate::lib::theme`]: the parsing is a pure function over an optional string
//! so it can be tested without a DOM, and the storage access goes through the supplied
//! [`StorageLike`]. The view reads it once on mount and writes it on every toggle.

use crate::lib::theme::StorageLike;

/// The layout choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewMode {
    #[default]
    Grid,
    List,
}

/// The layout a visitor who never chose one gets: thumbnails, which is what a drive is for.
pub const DEFAULT_VIEW_MODE: ViewMode = ViewMode::Grid;

/// Namespaced like the theme key, so a shared origin cannot collide.
pub const VIEW_MODE_STORAGE_KEY: &str = "nubeshelf:viewMode";

/// True for exactly the two layouts the view renders.
pub fn is_view_mode(value: Option<&str>) -> bool {
    matches!(value, Some("grid") | Some("list"))
}

/// Reads a stored value as a view mode, defaulting when it is anything else.
pub fn parse_view_mode(value: Option<&str>) -> ViewMode {
    match value {
        Some("list") => ViewMode::List,
        _ => DEFAULT_VIEW_MODE,
    }
}

/// The remembered layout; a failing or absent storage reads as the default.
pub fn read_view_mode<S: StorageLike>(storage: Option<&S>) -> ViewMode {
    let Some(storage) = storage else {
        return DEFAULT_VIEW_MODE;
    };
    match storage.get_item(VIEW_MODE_STORAGE_KEY) {
        Ok(value) => parse_view_mode(value.as_deref()),
        Err(_) => DEFAULT_VIEW_MODE,
    }
}

/// Remembers a layout; a storage that refuses to be written is ignored.
///
/// Unlike the theme, both layouts are stored verbatim: an explicit "grid" means the visitor
/// chose grid, so there is no default worth clearing the key for.
pub fn write_view_mode<S: StorageLike>(mode: ViewMode, storage: Option<&S>) {
    let Some(storage) = storage else {
        return;
    };
    let value = match mode {
        ViewMode::Grid => "grid",
        ViewMode::List => "list",
    };
    let _ = storage.set_item(VIEW_MODE_STORAGE_KEY, value);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lib::theme::THEME_STORAGE_KEY;
    use crate::lib::theme::{StorageError, StorageLike};
    use std::cell::RefCell;
    use std::collections::HashMap;

    #[derive(Default)]
    struct MapStorage {
        data: RefCell<HashMap<String, String>>,
    }

    impl MapStorage {
        fn dump(&self) -> HashMap<String, String> {
            self.data.borrow().clone()
        }
    }

    impl StorageLike for MapStorage {
        fn get_item(&self, key: &str) -> Result<Option<String>, StorageError> {
            Ok(self.data.borrow().get(key).cloned())
        }
        fn set_item(&self, key: &str, value: &str) -> Result<(), StorageError> {
            self.data
                .borrow_mut()
                .insert(key.to_string(), value.to_string());
            Ok(())
        }
        fn remove_item(&self, key: &str) -> Result<(), StorageError> {
            self.data.borrow_mut().remove(key);
            Ok(())
        }
    }

    struct DeniedStorage;

    impl StorageLike for DeniedStorage {
        fn get_item(&self, _key: &str) -> Result<Option<String>, StorageError> {
            Err(StorageError)
        }
        fn set_item(&self, _key: &str, _value: &str) -> Result<(), StorageError> {
            Err(StorageError)
        }
        fn remove_item(&self, _key: &str) -> Result<(), StorageError> {
            Err(StorageError)
        }
    }

    #[test]
    fn is_and_parse_view_mode() {
        assert!(is_view_mode(Some("grid")));
        assert!(is_view_mode(Some("list")));
        assert!(!is_view_mode(Some("table")));
        assert!(!is_view_mode(Some("")));
        assert!(!is_view_mode(None));
        assert_eq!(parse_view_mode(Some("list")), ViewMode::List);
        assert_eq!(parse_view_mode(Some("grid")), ViewMode::Grid);
        assert_eq!(parse_view_mode(Some("GRID")), ViewMode::Grid);
        assert_eq!(parse_view_mode(Some("table")), ViewMode::Grid);
        assert_eq!(parse_view_mode(None), ViewMode::Grid);
        assert_eq!(DEFAULT_VIEW_MODE, ViewMode::Grid);
    }

    #[test]
    fn read_write_round_trip() {
        let store = MapStorage::default();
        assert_eq!(read_view_mode(Some(&store)), ViewMode::Grid);
        write_view_mode(ViewMode::List, Some(&store));
        assert_eq!(
            store.dump(),
            HashMap::from([(VIEW_MODE_STORAGE_KEY.to_string(), "list".to_string())])
        );
        assert_eq!(read_view_mode(Some(&store)), ViewMode::List);
        // Unlike theme, explicit grid is stored too (it is a choice, not a default marker).
        write_view_mode(ViewMode::Grid, Some(&store));
        assert_eq!(
            store.dump(),
            HashMap::from([(VIEW_MODE_STORAGE_KEY.to_string(), "grid".to_string())])
        );
        assert_eq!(read_view_mode(None::<&MapStorage>), ViewMode::Grid);
        write_view_mode(ViewMode::List, None::<&MapStorage>);
    }

    #[test]
    fn illegal_stored_value_and_throwing_storage() {
        let store = MapStorage::default();
        store
            .data
            .borrow_mut()
            .insert(VIEW_MODE_STORAGE_KEY.to_string(), "table".to_string());
        assert_eq!(read_view_mode(Some(&store)), ViewMode::Grid);
        let denied = DeniedStorage;
        assert_eq!(read_view_mode(Some(&denied)), ViewMode::Grid);
        write_view_mode(ViewMode::List, Some(&denied));
    }

    #[test]
    fn storage_key_is_namespaced_and_distinct() {
        assert!(VIEW_MODE_STORAGE_KEY.starts_with("nubeshelf:"));
        assert_ne!(VIEW_MODE_STORAGE_KEY, THEME_STORAGE_KEY);
        assert_eq!(VIEW_MODE_STORAGE_KEY, "nubeshelf:viewMode");
    }
}
