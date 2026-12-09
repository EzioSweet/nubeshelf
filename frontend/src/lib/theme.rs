//! The theme choice: what the two words mean, and how they survive a reload.
//!
//! The stylesheet is the only place colours are defined: its `:root` block *is* the dark
//! theme, and `[data-theme="light"]` overrides the same tokens. So "dark" is the absence of
//! the attribute, not a value written on it — see [`theme_attribute`].
//!
//! The same key is read by an inline script in the HTML shell before the bundle loads, which
//! is what stops a remembered light theme from flashing dark on every navigation.
//! [`THEME_STORAGE_KEY`] must agree byte for byte with that script.
//!
//! Parsing is a pure function over an optional string so it can be tested without a DOM; the
//! browser `Storage` adapter (which must also swallow throwing accesses) lives with the
//! component layer and implements [`StorageLike`].

/// The theme choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

/// The key this app's theme lives under; namespaced so a shared origin cannot collide.
pub const THEME_STORAGE_KEY: &str = "nubeshelf:theme";

/// The theme a visitor who never chose one gets — the one `:root` already paints.
pub const DEFAULT_THEME: Theme = Theme::Dark;

/// A storage access failure (private mode, quota, a throwing platform binding).
///
/// The pure decision functions never throw and never panic on it: they fall back to the
/// default (reads) or silently forget (writes). Adapters map their platform error onto this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StorageError;

impl std::fmt::Display for StorageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("storage unavailable")
    }
}

impl std::error::Error for StorageError {}

/// The slice of browser `Storage` this module needs, so a test can hand it a map and the
/// component layer can hand it `localStorage`.
pub trait StorageLike {
    fn get_item(&self, key: &str) -> Result<Option<String>, StorageError>;
    fn set_item(&self, key: &str, value: &str) -> Result<(), StorageError>;
    fn remove_item(&self, key: &str) -> Result<(), StorageError>;
}

/// True for exactly the two themes the stylesheet defines.
pub fn is_theme(value: Option<&str>) -> bool {
    matches!(value, Some("dark") | Some("light"))
}

/// Reads a stored value as a theme, defaulting when it is anything else.
///
/// A stale or hand-edited key must not leave the page half-lit: an unrecognised value falls
/// back to the default rather than writing `data-theme="neon"`, which would match no rule.
pub fn parse_theme(value: Option<&str>) -> Theme {
    match value {
        Some("light") => Theme::Light,
        _ => DEFAULT_THEME,
    }
}

/// The other theme, for the toggle.
pub fn next_theme(current: Theme) -> Theme {
    match current {
        Theme::Dark => Theme::Light,
        Theme::Light => Theme::Dark,
    }
}

/// The value to put on `<html data-theme>`, or `None` to remove the attribute.
///
/// Dark is the stylesheet's own default, so writing it would be a second source of truth.
pub fn theme_attribute(theme: Theme) -> Option<&'static str> {
    match theme {
        Theme::Dark => None,
        Theme::Light => Some("light"),
    }
}

/// Reads the stored theme; a failing or absent storage reads as the default.
pub fn read_theme<S: StorageLike>(storage: Option<&S>) -> Theme {
    let Some(storage) = storage else {
        return DEFAULT_THEME;
    };
    match storage.get_item(THEME_STORAGE_KEY) {
        Ok(value) => parse_theme(value.as_deref()),
        Err(_) => DEFAULT_THEME,
    }
}

/// Remembers a theme: writes the non-default one, clears the key for the default.
///
/// Clearing rather than storing `"dark"` is what lets a future default change take effect for
/// people who never chose. A failing storage is swallowed — the choice simply will not
/// survive the reload.
pub fn write_theme<S: StorageLike>(theme: Theme, storage: Option<&S>) {
    let Some(storage) = storage else {
        return;
    };
    match theme_attribute(theme) {
        None => {
            let _ = storage.remove_item(THEME_STORAGE_KEY);
        }
        Some(attribute) => {
            let _ = storage.set_item(THEME_STORAGE_KEY, attribute);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    #[derive(Default)]
    struct MapStorage {
        data: RefCell<HashMap<String, String>>,
    }

    impl MapStorage {
        fn get(&self, key: &str) -> Option<String> {
            self.data.borrow().get(key).cloned()
        }
        fn is_empty(&self) -> bool {
            self.data.borrow().is_empty()
        }
    }

    impl StorageLike for MapStorage {
        fn get_item(&self, key: &str) -> Result<Option<String>, StorageError> {
            Ok(self.get(key))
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

    /// Private-mode stand-in: every operation fails.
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
    fn is_and_parse_theme() {
        assert!(is_theme(Some("dark")));
        assert!(is_theme(Some("light")));
        assert!(!is_theme(Some("auto")));
        assert!(!is_theme(Some("")));
        assert!(!is_theme(None));
        assert!(!is_theme(Some("DARK")));
        assert_eq!(parse_theme(Some("light")), Theme::Light);
        assert_eq!(parse_theme(Some("dark")), Theme::Dark);
        assert_eq!(parse_theme(Some("DARK")), Theme::Dark);
        assert_eq!(parse_theme(Some("neon")), Theme::Dark);
        assert_eq!(parse_theme(Some("")), Theme::Dark);
        assert_eq!(parse_theme(None), Theme::Dark);
        assert_eq!(DEFAULT_THEME, Theme::Dark);
    }

    #[test]
    fn next_and_attribute() {
        assert_eq!(next_theme(Theme::Dark), Theme::Light);
        assert_eq!(next_theme(Theme::Light), Theme::Dark);
        assert_eq!(theme_attribute(Theme::Dark), None);
        assert_eq!(theme_attribute(Theme::Light), Some("light"));
    }

    #[test]
    fn read_write_round_trip() {
        let store = MapStorage::default();
        assert_eq!(read_theme(Some(&store)), Theme::Dark);
        write_theme(Theme::Light, Some(&store));
        assert_eq!(store.get(THEME_STORAGE_KEY), Some("light".to_string()));
        assert_eq!(read_theme(Some(&store)), Theme::Light);
        // Dark is the default: writing it clears the key rather than storing "dark".
        write_theme(Theme::Dark, Some(&store));
        assert!(store.is_empty());
        assert_eq!(read_theme(Some(&store)), Theme::Dark);
        // No storage at all reads as default and writes are no-ops.
        assert_eq!(read_theme(None::<&MapStorage>), Theme::Dark);
        write_theme(Theme::Light, None::<&MapStorage>);
    }

    #[test]
    fn illegal_stored_value_falls_back() {
        let store = MapStorage::default();
        store
            .data
            .borrow_mut()
            .insert(THEME_STORAGE_KEY.to_string(), "neon".to_string());
        assert_eq!(read_theme(Some(&store)), Theme::Dark);
    }

    #[test]
    fn throwing_storage_is_swallowed() {
        let denied = DeniedStorage;
        assert_eq!(read_theme(Some(&denied)), Theme::Dark);
        write_theme(Theme::Light, Some(&denied));
        write_theme(Theme::Dark, Some(&denied));
    }

    #[test]
    fn storage_key_is_namespaced() {
        assert_eq!(THEME_STORAGE_KEY, "nubeshelf:theme");
    }
}
