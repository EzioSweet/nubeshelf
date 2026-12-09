//! Folder-lock decisions are now a pure function over the admin's protected-folder list and the
//! visitor's global unlock verdict — no Graph probe, no cache. These tests pin that semantics:
//! deepest protected ancestor wins, exact-segment membership, normalization on both sides, and
//! the global (not per-directory) unlock.

use std::sync::Arc;

use nubeshelf::cache::Caches;
use nubeshelf::graph::{Item, ItemKind, ListResult};
use nubeshelf::web::guard::{filter_hidden, locked_at, nearest_protected};

fn list(paths: &[&str]) -> Vec<String> {
    paths.iter().map(|path| path.to_string()).collect()
}

/// Spec case 1: the only protection sits on an ancestor, so every path below it is locked by it.
#[test]
fn locked_at_reports_the_locking_ancestor() {
    assert_eq!(
        locked_at("/a/b", &list(&["/a"]), false),
        Some("/a".to_string())
    );
    assert_eq!(
        nearest_protected("/a/b", &list(&["/a"])),
        Some("/a".to_string())
    );
}

/// A protected folder locks itself, not only its contents.
#[test]
fn dir_with_its_own_protection_is_locked() {
    assert_eq!(
        locked_at("/a", &list(&["/a"]), false),
        Some("/a".to_string())
    );
}

/// A `.password`-era root lock becomes a `/` list entry, which protects the whole drive.
#[test]
fn root_protection_blocks_the_root_listing_and_every_path() {
    assert_eq!(locked_at("/", &list(&["/"]), false), Some("/".to_string()));
    assert_eq!(
        locked_at("/a/b", &list(&["/"]), false),
        Some("/".to_string())
    );
}

/// The walk is deepest first, so the nearest protected ancestor wins over shallower ones.
#[test]
fn the_deepest_protection_wins() {
    let protected = list(&["/", "/a", "/a/b"]);
    assert_eq!(
        locked_at("/a/b/c/d", &protected, false),
        Some("/a/b".to_string())
    );
    assert_eq!(
        nearest_protected("/a/x", &protected),
        Some("/a".to_string())
    );
    assert_eq!(nearest_protected("/z", &protected), Some("/".to_string()));
}

/// Unlocking is global now: one correct password opens every protected folder, so `unlocked`
/// clears all of them at once — there is no per-directory unlock left to fall short of a nested
/// lock. `nearest_protected` (the unlock endpoint's resolver) still reports the target.
#[test]
fn a_global_unlock_opens_every_protected_folder() {
    let protected = list(&["/a", "/a/b"]);
    assert_eq!(locked_at("/a/b/x", &protected, true), None);
    assert_eq!(locked_at("/a", &protected, true), None);
    assert_eq!(
        nearest_protected("/a/b/x", &protected),
        Some("/a/b".to_string())
    );
}

/// Membership is by exact path segment, never by string prefix: `/a/b` does not lock `/a/bc`.
#[test]
fn a_sibling_sharing_a_prefix_is_not_locked() {
    assert_eq!(locked_at("/a/bc", &list(&["/a/b"]), false), None);
    assert_eq!(locked_at("/a/bc/x", &list(&["/a/b"]), false), None);
    assert_eq!(
        locked_at("/a/b/x", &list(&["/a/b"]), false),
        Some("/a/b".to_string())
    );
}

#[test]
fn nothing_protected_reports_none() {
    assert_eq!(locked_at("/a/b", &[], false), None);
    assert_eq!(locked_at("/", &[], false), None);
    assert_eq!(nearest_protected("/a/b", &[]), None);
}

/// Case and trailing-slash variants normalize on both the path and the list entry, and the
/// reported ancestor is the normalized form.
#[test]
fn case_and_trailing_slash_variants_match() {
    assert_eq!(
        locked_at("/A/B", &list(&["/a"]), false),
        Some("/a".to_string())
    );
    assert_eq!(
        locked_at("/a/b/", &list(&["/A/"]), false),
        Some("/a".to_string())
    );
}

#[test]
fn filter_hidden_drops_every_dot_name() {
    let items = vec![
        item(".password"),
        item(".hidden"),
        item("photos"),
        item("a.txt"),
    ];

    let names: Vec<String> = filter_hidden(items)
        .into_iter()
        .map(|item| item.name)
        .collect();

    assert_eq!(names, ["photos".to_string(), "a.txt".to_string()]);
}

#[tokio::test]
async fn caches_round_trip_each_namespace() {
    let caches = Caches::new();

    caches
        .urls
        .insert("/a".to_string(), "https://cdn/a".to_string())
        .await;
    caches
        .thumbs
        .insert("/a.png".to_string(), Some("https://cdn/a.png".to_string()))
        .await;
    caches
        .lists
        .insert(
            "/".to_string(),
            Arc::new(ListResult {
                items: vec![item("a.txt")],
                truncated: false,
            }),
        )
        .await;

    assert_eq!(
        caches.urls.get("/a").await.as_deref(),
        Some("https://cdn/a")
    );
    assert_eq!(
        caches.thumbs.get("/a.png").await.flatten().as_deref(),
        Some("https://cdn/a.png")
    );
    assert_eq!(caches.lists.get("/").await.unwrap().items.len(), 1);
    assert!(caches.urls.get("/b").await.is_none());
    assert!(caches.thumbs.get("/b.png").await.is_none());
}

fn item(name: &str) -> Item {
    Item {
        id: name.to_string(),
        name: name.to_string(),
        kind: ItemKind::File,
        size: None,
        modified: None,
    }
}
