//! The listing's sort, as a pure function over the items the server sent.
//!
//! Three rules, all of them the browser's own (the backend returns a directory in whatever
//! order Graph gives it):
//!
//! 1. **Folders first**, always, under every key and both directions.
//! 2. **Names compare case-insensitively**, so `C.png` sits between `b.png` and `d.png` rather
//!    than above both.
//! 3. **Equal entries keep the server's order** (stable sort; comparators return `Equal`
//!    rather than breaking a tie by name).
//!
//! A `None` size or modified date is treated as *unknown*, not as zero or as the epoch, and
//! is parked at the end whatever the direction.

use crate::types::{Item, ItemKind};
use std::cmp::Ordering;

/// The key a listing can be sorted by; the labels live in `FileList`'s
/// headings (list mode) and the browser view's grid-mode toolbar dropdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortBy {
    Name,
    Size,
    Modified,
}

/// Ascending, or reversed. Folders stay first either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortDir {
    #[default]
    Asc,
    Desc,
}

fn apply_dir(ordering: Ordering, dir: SortDir) -> Ordering {
    match dir {
        SortDir::Asc => ordering,
        SortDir::Desc => ordering.reverse(),
    }
}

/// Folders before files; the only rule that no key or direction can override.
fn by_kind(a: &Item, b: &Item) -> Ordering {
    match (a.kind == ItemKind::Folder, b.kind == ItemKind::Folder) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => Ordering::Equal,
    }
}

/// Compares two values that may be unknown, with unknowns last in both directions.
/// Two unknowns compare equal, which keeps their relative (server) order.
fn compare_optional<T: Ord>(a: &Option<T>, b: &Option<T>, dir: SortDir) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => apply_dir(x.cmp(y), dir),
    }
}

/// The direction a freshly chosen key starts in: A→Z for a name, largest
/// first for a size, newest first for a date.
pub fn default_dir(by: SortBy) -> SortDir {
    match by {
        SortBy::Name => SortDir::Asc,
        SortBy::Size | SortBy::Modified => SortDir::Desc,
    }
}

/// What a click on a sortable list header does to the current sort: clicking
/// the active column reverses it; clicking another column switches to that
/// key in its [`default_dir`].
pub fn sort_after_header_click(current: (SortBy, SortDir), clicked: SortBy) -> (SortBy, SortDir) {
    if clicked == current.0 {
        let dir = match current.1 {
            SortDir::Asc => SortDir::Desc,
            SortDir::Desc => SortDir::Asc,
        };
        (clicked, dir)
    } else {
        (clicked, default_dir(clicked))
    }
}

/// Sorts a listing for display.
///
/// Returns a new vector — the caller keeps the response untouched so a re-sort cannot drift
/// from what the server sent. The sort is stable: equal entries keep their input order.
pub fn sort_items(items: &[Item], by: SortBy, dir: SortDir) -> Vec<Item> {
    let mut sorted: Vec<Item> = items.to_vec();
    sorted.sort_by(|a, b| {
        let kind_order = by_kind(a, b);
        if kind_order != Ordering::Equal {
            return kind_order;
        }
        match by {
            SortBy::Name => {
                // `to_lowercase` is locale-independent (the TS original used
                // `toLocaleLowerCase`); Rust has no locale-aware fold, which keeps the
                // result deterministic across machines.
                let left = a.name.to_lowercase();
                let right = b.name.to_lowercase();
                apply_dir(left.cmp(&right), dir)
            }
            SortBy::Size => compare_optional(&a.size, &b.size, dir),
            // ISO 8601 timestamps compare correctly as strings, so no Date parsing.
            SortBy::Modified => compare_optional(&a.modified, &b.modified, dir),
        }
    });
    sorted
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Item, ItemKind};

    fn item(name: &str) -> Item {
        Item {
            id: name.to_string(),
            name: name.to_string(),
            kind: ItemKind::File,
            size: None,
            modified: None,
            progress: None,
        }
    }

    fn folder(name: &str) -> Item {
        Item {
            kind: ItemKind::Folder,
            ..item(name)
        }
    }

    fn with_size(mut entry: Item, size: Option<u64>) -> Item {
        entry.size = size;
        entry
    }

    fn with_modified(mut entry: Item, modified: Option<&str>) -> Item {
        entry.modified = modified.map(str::to_string);
        entry
    }

    fn names(items: &[Item]) -> Vec<String> {
        items.iter().map(|entry| entry.name.clone()).collect()
    }

    #[test]
    fn folders_always_first() {
        let sorted = sort_items(
            &[item("zzz.txt"), folder("视频"), item("aaa.txt")],
            SortBy::Name,
            SortDir::Asc,
        );
        assert_eq!(names(&sorted), vec!["视频", "aaa.txt", "zzz.txt"]);
        // Under every key and direction.
        let mixed = vec![
            with_size(item("a.bin"), Some(10)),
            with_size(folder("z"), Some(1)),
            with_size(item("m.bin"), Some(5)),
        ];
        for by in [SortBy::Name, SortBy::Size, SortBy::Modified] {
            for dir in [SortDir::Asc, SortDir::Desc] {
                let sorted = sort_items(&mixed, by, dir);
                assert_eq!(sorted[0].name, "z", "{by:?}/{dir:?}");
            }
        }
        // A folder's case never decides its place among files.
        let sorted = sort_items(&[folder("Zed"), item("apple")], SortBy::Name, SortDir::Asc);
        assert_eq!(names(&sorted), vec!["Zed", "apple"]);
    }

    #[test]
    fn names_ignore_case() {
        let sorted = sort_items(
            &[item("b.png"), item("C.png"), item("a.png"), item("D.png")],
            SortBy::Name,
            SortDir::Asc,
        );
        assert_eq!(names(&sorted), vec!["a.png", "b.png", "C.png", "D.png"]);
        // Descending reverses the name order.
        let sorted = sort_items(
            &[item("b.png"), item("C.png"), item("a.png"), item("D.png")],
            SortBy::Name,
            SortDir::Desc,
        );
        assert_eq!(names(&sorted), vec!["D.png", "C.png", "b.png", "a.png"]);
    }

    #[test]
    fn equal_entries_keep_server_order() {
        let tied = vec![
            with_size(item("Report"), Some(7)),
            with_size(item("report"), Some(7)),
            with_size(item("REPORT"), Some(7)),
        ];
        assert_eq!(
            names(&sort_items(&tied, SortBy::Name, SortDir::Asc)),
            vec!["Report", "report", "REPORT"]
        );
        assert_eq!(
            names(&sort_items(&tied, SortBy::Size, SortDir::Desc)),
            vec!["Report", "report", "REPORT"]
        );
        // Chinese names by code point, identical names stable.
        let shuffled = vec![item("资料"), item("相册"), item("报告"), item("资料")];
        let sorted = sort_items(&shuffled, SortBy::Name, SortDir::Asc);
        assert_eq!(names(&sorted), vec!["报告", "相册", "资料", "资料"]);
    }

    #[test]
    fn size_sort_nulls_last_both_directions() {
        let items = vec![
            with_size(item("c"), Some(30)),
            with_size(item("n"), None),
            with_size(item("a"), Some(5)),
            with_size(item("m"), None),
        ];
        assert_eq!(
            names(&sort_items(&items, SortBy::Size, SortDir::Asc)),
            vec!["a", "c", "n", "m"]
        );
        assert_eq!(
            names(&sort_items(&items, SortBy::Size, SortDir::Desc)),
            vec!["c", "a", "n", "m"]
        );
        // A folder's null size is unknown, not zero (and folders still come first).
        let sorted = sort_items(
            &[
                with_size(item("big.bin"), Some(100)),
                folder("sub"),
                with_size(item("small.bin"), Some(1)),
            ],
            SortBy::Size,
            SortDir::Desc,
        );
        assert_eq!(names(&sorted), vec!["sub", "big.bin", "small.bin"]);
    }

    #[test]
    fn modified_sort_nulls_last_both_directions() {
        let items = vec![
            with_modified(item("b"), Some("2024-06-01T00:00:00Z")),
            with_modified(item("x"), None),
            with_modified(item("a"), Some("2020-01-01T00:00:00Z")),
            with_modified(item("c"), Some("2025-01-01T00:00:00Z")),
        ];
        assert_eq!(
            names(&sort_items(&items, SortBy::Modified, SortDir::Asc)),
            vec!["a", "b", "c", "x"]
        );
        assert_eq!(
            names(&sort_items(&items, SortBy::Modified, SortDir::Desc)),
            vec!["c", "b", "a", "x"]
        );
    }

    #[test]
    fn header_click_toggles_current_column_and_uses_default_dir_for_new_column() {
        // 当前列取反
        assert_eq!(
            sort_after_header_click((SortBy::Name, SortDir::Asc), SortBy::Name),
            (SortBy::Name, SortDir::Desc)
        );
        assert_eq!(
            sort_after_header_click((SortBy::Size, SortDir::Desc), SortBy::Size),
            (SortBy::Size, SortDir::Asc)
        );
        // 新列用默认方向：名称升、大小/修改降
        assert_eq!(
            sort_after_header_click((SortBy::Size, SortDir::Desc), SortBy::Name),
            (SortBy::Name, SortDir::Asc)
        );
        assert_eq!(
            sort_after_header_click((SortBy::Name, SortDir::Asc), SortBy::Size),
            (SortBy::Size, SortDir::Desc)
        );
        assert_eq!(
            sort_after_header_click((SortBy::Name, SortDir::Asc), SortBy::Modified),
            (SortBy::Modified, SortDir::Desc)
        );
    }

    #[test]
    fn does_not_mutate_input_and_handles_empty() {
        let original = vec![item("b"), item("a")];
        let snapshot = names(&original);
        let _ = sort_items(&original, SortBy::Name, SortDir::Asc);
        assert_eq!(names(&original), snapshot);
        assert!(sort_items(&[], SortBy::Name, SortDir::Asc).is_empty());
    }
}
