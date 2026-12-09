use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use moka::future::Cache;

use crate::graph::{Graph, GraphError, Item};
use crate::util::{join_root, normalize_path, parent_dirs, strip_root};

const PROBE_TTL: Duration = Duration::from_secs(5 * 60);

pub struct Guard {
    graph: Arc<Graph>,
    probes: Cache<String, bool>,
}

impl Guard {
    pub fn new(graph: Arc<Graph>) -> Self {
        Self {
            graph,
            probes: Cache::builder().time_to_live(PROBE_TTL).build(),
        }
    }

    /// Deepest-first walk over the real ancestors of virtual `path` under `root`, from `path`
    /// itself up to and including `root`; the first locked directory that is not exactly listed
    /// in `unlocked` wins. `path` and the return value are virtual paths, while `unlocked` holds
    /// real paths (the cookie contents). Unlock membership is never inferred by prefix, so a
    /// parent unlock cannot clear a child's own lock (and vice versa).
    pub async fn locked_at(
        &self,
        path: &str,
        unlocked: &[String],
        root: &str,
    ) -> Result<Option<String>, GraphError> {
        let unlocked: HashSet<String> = unlocked.iter().map(|entry| normalized(entry)).collect();
        self.first_lock(path, root, Some(&unlocked)).await
    }

    /// The deepest locked directory covering virtual `path`, itself included, regardless of
    /// unlocks; `POST /api/unlock` uses it to resolve which directory's `.password` to compare
    /// against, so it must ignore the cookie (the cookie is what the caller is about to extend).
    pub async fn nearest_lock(&self, path: &str, root: &str) -> Result<Option<String>, GraphError> {
        self.first_lock(path, root, None).await
    }

    /// The rule both public walks share: probe a directory, then treat it as open when it is exactly
    /// unlocked. The probe comes first so an unlocked directory is still known to be locked (and its
    /// cache entry warm) for callers that pass no unlock set.
    async fn first_lock(
        &self,
        path: &str,
        root: &str,
        unlocked: Option<&HashSet<String>>,
    ) -> Result<Option<String>, GraphError> {
        let root = normalized(root);
        let virtual_path = normalized(path);
        let real_path = join_root(&root, &virtual_path);
        for dir in self_and_ancestors_under_root(&real_path, &root) {
            if self.locked(&dir).await? && !unlocked.is_some_and(|set| set.contains(&dir)) {
                // dir 构造上必在根下，strip_root 的 None 分支不可达；防御性回到根
                return Ok(Some(
                    strip_root(&root, &dir).unwrap_or_else(|| "/".to_string()),
                ));
            }
        }
        Ok(None)
    }

    async fn locked(&self, dir: &str) -> Result<bool, GraphError> {
        self.probes
            .try_get_with(dir.to_string(), self.graph.has_password_file(dir))
            .await
            .map_err(|error| (*error).clone())
    }
}

/// Every `.`-prefixed entry is internal state (`.password` above all) and never reaches the UI.
pub fn filter_hidden(items: Vec<Item>) -> Vec<Item> {
    items
        .into_iter()
        .filter(|item| !item.name.starts_with('.'))
        .collect()
}

/// Real `path` itself first, then its parents up to and including `root` (never above it), so the
/// nearest lock wins and a directory's own `.password` locks that directory (spec §6.5/#root):
/// real `/media/a/b/x` under root `/media` → `["/media/a/b/x", "/media/a/b", "/media/a", "/media"]`,
/// `/media` itself → `["/media"]`.
fn self_and_ancestors_under_root(real_path: &str, root: &str) -> Vec<String> {
    let mut dirs = vec![real_path.to_string()];
    let mut current = real_path.to_string();
    while current != root {
        let parent = parent_dirs(&current)
            .pop()
            .unwrap_or_else(|| "/".to_string());
        if parent == current {
            break;
        }
        dirs.push(parent.clone());
        current = parent;
    }
    dirs
}

/// Cache keys and unlock entries share the canonical form, so `/A/b/` and `/a/b` hit one probe
/// entry and one unlock entry. Paths the handlers already normalized pass through unchanged; a
/// value that `normalize_path` rejects (only reachable from a corrupted cookie) is trimmed instead.
fn normalized(path: &str) -> String {
    normalize_path(path).unwrap_or_else(|_| {
        let trimmed = path.trim_end_matches('/');
        if trimmed.is_empty() {
            "/".to_string()
        } else {
            trimmed.to_string()
        }
    })
}
