use std::collections::HashSet;

use crate::graph::Item;
use crate::util::{normalize_path, parent_dirs};

/// The protected directory covering `path`, if the visitor has not unlocked.
///
/// Pure and virtual-path only: `protected` is the admin's folder list in the same normalized
/// virtual view the browser sees, so no root translation and no Graph probe stands between the
/// question and the answer. `unlocked` is the global folder-password verdict for this request
/// (see `folder_unlocked` in api.rs); when it holds, nothing is locked. Callers gate on the lock
/// being active at all (password set and list non-empty) before calling.
pub fn locked_at(path: &str, protected: &[String], unlocked: bool) -> Option<String> {
    if unlocked {
        return None;
    }
    first_protected_ancestor(path, protected)
}

/// The deepest protected directory covering `path`, itself included, regardless of unlock state.
///
/// `POST /api/unlock` uses it to resolve which directory the visitor is asking to open, so it must
/// ignore the cookie (the cookie is what the caller may be about to earn).
pub fn nearest_protected(path: &str, protected: &[String]) -> Option<String> {
    first_protected_ancestor(path, protected)
}

/// Deepest-first walk over `path` itself and its ancestors up to and including `/`; the first one
/// present in `protected` wins, so a directory's own protection shadows an ancestor's. Membership
/// is by exact normalized path, never by string prefix, so `/a/b` does not lock `/a/bc`.
fn first_protected_ancestor(path: &str, protected: &[String]) -> Option<String> {
    if protected.is_empty() {
        return None;
    }
    // Invalid entries are dropped — the same fail direction as the settings load path, which
    // never lets an un-normalizable entry into the list in the first place. An un-normalizable
    // *path* matches nothing (handlers normalize before calling, so this is only the pure
    // function's own contract).
    let protected: HashSet<String> = protected
        .iter()
        .filter_map(|entry| normalized(entry))
        .collect();
    let path = normalized(path)?;
    // `parent_dirs` lists ancestors shallow-first; reversed, the walk is deepest-first with
    // `path` itself (checked first, above) and `/` last.
    let mut candidates = parent_dirs(&path)
        .into_iter()
        .rev()
        .collect::<Vec<String>>();
    candidates.insert(0, path);
    candidates
        .into_iter()
        .find(|candidate| protected.contains(candidate))
}

/// Every `.`-prefixed entry is internal state (`.password` above all) and never reaches the UI.
pub fn filter_hidden(items: Vec<Item>) -> Vec<Item> {
    items
        .into_iter()
        .filter(|item| !item.name.starts_with('.'))
        .collect()
}

/// Candidates and list entries share the canonical form, so `/A/b/` and `/a/b` are the same
/// directory. Handlers pass already-normalized values, which pass through unchanged.
fn normalized(path: &str) -> Option<String> {
    normalize_path(path).ok()
}
