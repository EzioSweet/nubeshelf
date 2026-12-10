//! The lightbox's arrow keys, as pure functions over the current listing.
//!
//! "Next image" means the next *image* in the directory on screen, in the
//! order the listing is displayed in — not the next entry. The listing
//! arrives already sorted from the store, so the order handed here *is* the
//! order on screen; re-sorting here would make the arrows disagree with
//! the tiles. The same function drives the ← / → keys and the chevrons.

use crate::lib::path::{display_name, same_name};
use crate::types::{Item, ItemKind};

/// The images of a listing, in the order given.
pub fn image_sequence(items: &[Item]) -> Vec<Item> {
    items
        .iter()
        .filter(|item| item.kind == ItemKind::Image)
        .cloned()
        .collect()
}

/// The image `delta` steps from `path`, wrapping at both ends.
///
/// `delta` is ±1 in practice; anything larger is clamped to a single step,
/// and zero stays put. The current entry is found by the **last segment**
/// of `path` (a listing is one directory deep, so within it a name
/// identifies an entry), case-folded the way the server folds it.
///
/// Returns `None` when the listing holds no image at all. When `path`
/// names no image in this listing (a deep link whose listing has not
/// arrived), the answer is the **first** image in either direction.
pub fn next_image(items: &[Item], path: &str, delta: isize) -> Option<Item> {
    let images = image_sequence(items);
    if images.is_empty() {
        return None;
    }
    let wanted = display_name(path);
    let index = images.iter().position(|item| same_name(&item.name, wanted));
    let Some(index) = index else {
        return images.into_iter().next();
    };
    if delta == 0 {
        return images.into_iter().nth(index);
    }
    let step: isize = if delta > 0 { 1 } else { -1 };
    let len = images.len() as isize;
    let next = ((index as isize + step) % len + len) % len;
    images.into_iter().nth(next as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lib::sort::{SortBy, SortDir, sort_items};
    use crate::types::ItemKind;

    fn item(name: &str, kind: ItemKind) -> Item {
        Item {
            id: format!("id-{name}"),
            name: name.to_string(),
            kind,
            size: Some(10),
            modified: None,
            progress: None,
        }
    }

    fn names(items: &[Item]) -> Vec<String> {
        items.iter().map(|each| each.name.clone()).collect()
    }

    #[test]
    fn sequence_keeps_only_images_in_given_order() {
        let items = vec![
            item("a.jpg", ItemKind::Image),
            item("b.mp4", ItemKind::Video),
            item("c.png", ItemKind::Image),
        ];
        assert_eq!(names(&image_sequence(&items)), vec!["a.jpg", "c.png"]);
        assert!(
            image_sequence(&[
                item("2024", ItemKind::Folder),
                item("notes.txt", ItemKind::File),
                item("clip.mov", ItemKind::Video),
            ])
            .is_empty()
        );
        assert!(image_sequence(&[]).is_empty());
    }

    #[test]
    fn steps_and_wraps_at_both_ends() {
        let items = vec![
            item("a.jpg", ItemKind::Image),
            item("b.jpg", ItemKind::Image),
            item("c.jpg", ItemKind::Image),
        ];
        assert_eq!(
            next_image(&items, "/相册/a.jpg", 1).map(|each| each.name),
            Some("b.jpg".into())
        );
        assert_eq!(
            next_image(&items, "/相册/b.jpg", 1).map(|each| each.name),
            Some("c.jpg".into())
        );
        assert_eq!(
            next_image(&items, "/相册/c.jpg", -1).map(|each| each.name),
            Some("b.jpg".into())
        );
        assert_eq!(
            next_image(&items, "/相册/b.jpg", -1).map(|each| each.name),
            Some("a.jpg".into())
        );
        assert_eq!(
            next_image(&items, "/相册/c.jpg", 1).map(|each| each.name),
            Some("a.jpg".into()),
            "wraps forward"
        );
        assert_eq!(
            next_image(&items, "/相册/a.jpg", -1).map(|each| each.name),
            Some("c.jpg".into()),
            "wraps backward"
        );
    }

    #[test]
    fn single_image_stays_no_images_is_none_and_delta_is_clamped() {
        let only = vec![item("solo.jpg", ItemKind::Image)];
        assert_eq!(
            next_image(&only, "/相册/solo.jpg", 1).map(|each| each.name),
            Some("solo.jpg".into())
        );
        assert_eq!(
            next_image(&only, "/相册/solo.jpg", -1).map(|each| each.name),
            Some("solo.jpg".into())
        );

        let none = vec![
            item("song.mp3", ItemKind::Audio),
            item("notes.txt", ItemKind::File),
        ];
        assert_eq!(next_image(&none, "/相册/song.mp3", 1), None);
        assert_eq!(next_image(&[], "/相册/a.jpg", 1), None);

        let items = vec![
            item("a.jpg", ItemKind::Image),
            item("b.jpg", ItemKind::Image),
            item("c.jpg", ItemKind::Image),
        ];
        assert_eq!(
            next_image(&items, "/相册/a.jpg", 5).map(|each| each.name),
            Some("b.jpg".into()),
            "big delta is one step"
        );
        assert_eq!(
            next_image(&items, "/相册/c.jpg", -5).map(|each| each.name),
            Some("b.jpg".into())
        );
        assert_eq!(
            next_image(&items, "/相册/b.jpg", 0).map(|each| each.name),
            Some("b.jpg".into()),
            "zero stays"
        );
    }

    #[test]
    fn skips_non_images_and_lands_on_first_when_current_is_absent() {
        let mixed = vec![
            item("a.jpg", ItemKind::Image),
            item("movie.mp4", ItemKind::Video),
            item("docs", ItemKind::Folder),
            item("b.jpg", ItemKind::Image),
        ];
        assert_eq!(
            next_image(&mixed, "/相册/a.jpg", 1).map(|each| each.name),
            Some("b.jpg".into())
        );
        assert_eq!(
            next_image(&mixed, "/相册/b.jpg", -1).map(|each| each.name),
            Some("a.jpg".into())
        );

        let items = vec![
            item("a.jpg", ItemKind::Image),
            item("b.jpg", ItemKind::Image),
            item("c.jpg", ItemKind::Image),
        ];
        assert_eq!(
            next_image(&items, "/相册/gone.jpg", 1).map(|each| each.name),
            Some("a.jpg".into())
        );
        assert_eq!(
            next_image(&items, "/相册/gone.jpg", -1).map(|each| each.name),
            Some("a.jpg".into())
        );
    }

    #[test]
    fn follows_display_order_and_case_folded_names() {
        let raw = vec![
            item("a.jpg", ItemKind::Image),
            item("b.jpg", ItemKind::Image),
            item("c.jpg", ItemKind::Image),
        ];
        let desc = sort_items(&raw, SortBy::Name, SortDir::Desc);
        assert_eq!(names(&desc), vec!["c.jpg", "b.jpg", "a.jpg"]);
        assert_eq!(
            next_image(&desc, "/相册/c.jpg", 1).map(|each| each.name),
            Some("b.jpg".into())
        );
        assert_eq!(
            next_image(&desc, "/相册/a.jpg", -1).map(|each| each.name),
            Some("b.jpg".into())
        );

        // Name-only matching: the directory part is not re-checked.
        assert_eq!(
            next_image(&raw, "/别的/a.jpg", 1).map(|each| each.name),
            Some("b.jpg".into())
        );

        let folded = vec![
            item("A.JPG", ItemKind::Image),
            item("b.jpg", ItemKind::Image),
        ];
        assert_eq!(
            next_image(&folded, "/相册/a.jpg", 1).map(|each| each.name),
            Some("b.jpg".into())
        );
    }
}
