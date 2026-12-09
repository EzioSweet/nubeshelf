//! Flat two-dimensional SVG icons, replacing the emoji glyphs.
//!
//! One small inline-SVG set (no icon font, no network): flat filled
//! shapes on a 24×24 grid, sized by the host's font-size (`1em`), tinted
//! by `currentColor` so the surrounding neumorphic states (muted →
//! accent on hover, danger when copied-failed) carry straight through.
//! Secondary planes use `fill-opacity`; cut-outs use the theme base
//! colour via inline style so they stay cut out in both themes.

use yew::prelude::*;

use crate::components::viewer::preview::ARCHIVE_EXTENSIONS;
use crate::types::{Item, ItemKind};

/// Which flat glyph to draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlatIconKind {
    Folder,
    Image,
    Video,
    Audio,
    File,
    Archive,
    Search,
    Copy,
    Check,
}

#[derive(Properties, PartialEq)]
pub struct FlatIconProps {
    pub kind: FlatIconKind,
    #[prop_or_default]
    pub class: String,
}

/// The glyph a listing entry gets: the drive's kind first (a folder
/// named `backup.zip` is still a folder), then — for plain files — the
/// archive suffixes a text reader must not mistake for documents.
pub fn icon_for_item(item: &Item) -> FlatIconKind {
    icon_for_entry(item.kind, &item.name)
}

/// The same mapping for a bare `(kind, name)` pair (search hits carry
/// their path, not an `Item`).
pub fn icon_for_entry(kind: ItemKind, name: &str) -> FlatIconKind {
    match kind {
        ItemKind::Folder => FlatIconKind::Folder,
        ItemKind::Image => FlatIconKind::Image,
        ItemKind::Video => FlatIconKind::Video,
        ItemKind::Audio => FlatIconKind::Audio,
        ItemKind::File => {
            let lower = name.to_lowercase();
            if ARCHIVE_EXTENSIONS
                .iter()
                .any(|extension| lower.ends_with(extension))
            {
                FlatIconKind::Archive
            } else {
                FlatIconKind::File
            }
        }
    }
}

/// The flat shapes for one glyph, on the shared 24×24 grid. Two planes
/// at most: a solid silhouette plus one `fill-opacity` step behind it.
fn shapes(kind: FlatIconKind) -> Html {
    match kind {
        FlatIconKind::Folder => html! {
            <>
                <path d="M2 6a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v2H2z" fill-opacity="0.45" />
                <rect x="2" y="10" width="20" height="10" rx="2" />
            </>
        },
        FlatIconKind::Image => html! {
            <>
                <rect x="3" y="4" width="18" height="16" rx="2" fill-opacity="0.18" />
                <circle cx="8.5" cy="9.5" r="2" />
                <path d="M4 20l5-7 4 4 3-3 4 4v2H4z" />
            </>
        },
        FlatIconKind::Video => html! {
            <>
                <rect x="3" y="5" width="18" height="14" rx="2" fill-opacity="0.18" />
                <path d="M10 8.5v7l6-3.5z" />
            </>
        },
        FlatIconKind::Audio => html! {
            <path d="M12 3v10.55c-.59-.34-1.27-.55-2-.55-2.21 0-4 1.79-4 4s1.79 4 4 4 4-1.79 4-4V7h4V3h-6z" />
        },
        FlatIconKind::File => html! {
            <>
                <path d="M6 2h7l5 5v13a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2z" fill-opacity="0.2" />
                <path d="M13 2v5h5z" fill-opacity="0.5" />
                <rect x="7" y="11" width="10" height="1.8" rx="0.9" />
                <rect x="7" y="14.5" width="10" height="1.8" rx="0.9" />
                <rect x="7" y="18" width="6" height="1.8" rx="0.9" />
            </>
        },
        FlatIconKind::Archive => html! {
            <>
                <rect x="3" y="4" width="18" height="4" rx="1" />
                <path d="M5 8h14v11a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2z" fill-opacity="0.55" />
                <rect x="10" y="11" width="4" height="2.4" rx="1.2" style="fill:var(--bg)" />
            </>
        },
        FlatIconKind::Search => html! {
            <>
                <circle cx="10.5" cy="10.5" r="6.5" fill="none" stroke="currentColor" stroke-width="2.6" />
                <path d="M15.3 15.3 21 21" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" />
            </>
        },
        FlatIconKind::Copy => html! {
            <>
                <rect x="8" y="8" width="12" height="12" rx="2.5" fill-opacity="0.35" />
                <rect x="4" y="4" width="12" height="12" rx="2.5" />
                <rect x="7" y="7" width="6" height="6" rx="1.2" style="fill:var(--bg)" />
            </>
        },
        FlatIconKind::Check => html! {
            <path d="M9 16.17 4.83 12l-1.42 1.41L9 19 21 7l-1.41-1.41z" />
        },
    }
}

#[function_component(FlatIcon)]
pub fn flat_icon(props: &FlatIconProps) -> Html {
    let class_attr = if props.class.is_empty() {
        None
    } else {
        Some(props.class.clone())
    };
    html! {
        <svg
            viewBox="0 0 24 24"
            width="1em" height="1em"
            fill="currentColor"
            aria-hidden="true" focusable="false"
            class={class_attr}
        >
            { shapes(props.kind) }
        </svg>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, kind: ItemKind) -> Item {
        Item {
            id: name.to_string(),
            name: name.to_string(),
            kind,
            size: Some(1),
            modified: None,
            progress: None,
        }
    }

    #[test]
    fn kind_decides_first_archive_only_for_plain_files() {
        assert_eq!(
            icon_for_item(&item("backup.zip", ItemKind::Folder)),
            FlatIconKind::Folder
        );
        assert_eq!(
            icon_for_item(&item("photo.jpg", ItemKind::Image)),
            FlatIconKind::Image
        );
        assert_eq!(
            icon_for_item(&item("clip.mp4", ItemKind::Video)),
            FlatIconKind::Video
        );
        assert_eq!(
            icon_for_item(&item("song.mp3", ItemKind::Audio)),
            FlatIconKind::Audio
        );
        // Kind first even when the name wears a media suffix.
        assert_eq!(
            icon_for_item(&item("movie.mp4", ItemKind::File)),
            FlatIconKind::File
        );
        assert_eq!(
            icon_for_item(&item("backup.zip", ItemKind::File)),
            FlatIconKind::Archive
        );
        assert_eq!(
            icon_for_item(&item("src.TAR.GZ", ItemKind::File)),
            FlatIconKind::Archive
        );
        assert_eq!(
            icon_for_item(&item("notes.txt", ItemKind::File)),
            FlatIconKind::File
        );
    }
}
