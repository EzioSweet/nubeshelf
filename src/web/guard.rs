use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use moka::future::Cache;

use crate::graph::{Graph, GraphError, Item};
use crate::util::{normalize_path, parent_dirs};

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

    /// Deepest-first walk over the ancestors of `path`; the first locked directory that is not
    /// exactly listed in `unlocked` wins. Unlock membership is never inferred by prefix, so a
    /// parent unlock cannot clear a child's own lock (and vice versa).
    pub async fn locked_at(
        &self,
        path: &str,
        unlocked: &[String],
    ) -> Result<Option<String>, GraphError> {
        let unlocked: HashSet<String> = unlocked.iter().map(|entry| normalized(entry)).collect();
        for dir in ancestors(path) {
            if self.locked(&dir).await? && !unlocked.contains(&dir) {
                return Ok(Some(dir));
            }
        }
        Ok(None)
    }

    /// The deepest locked ancestor of `path`, regardless of unlocks; the publish endpoints use it
    /// to decide whether the unlock cookie has to be checked at all.
    pub async fn nearest_lock(&self, path: &str) -> Result<Option<String>, GraphError> {
        for dir in ancestors(path) {
            if self.locked(&dir).await? {
                return Ok(Some(dir));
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

/// Ancestors from the deepest parent up to the root, so the nearest lock is found first.
fn ancestors(path: &str) -> Vec<String> {
    let mut dirs = parent_dirs(&normalized(path));
    dirs.reverse();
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
