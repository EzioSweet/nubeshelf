//! The whole-drive search index: a background crawl, refreshed every ten
//! minutes, that `/api/search` answers from memory.
//!
//! The index is built once per cycle from the same Graph listings the
//! directory view uses (and the same 60-second list cache), so a search
//! never fans out into per-request Graph walks. Lock filtering is *not*
//! baked into the index: the crawl descends everywhere (it runs as the
//! drive owner), and each query re-checks the visitor's unlock set
//! against the guard — a locked folder's contents stay invisible to
//! everyone who has not unlocked that folder, while an unlocked visitor
//! can still find their own files.

use std::collections::VecDeque;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use tokio::sync::RwLock as AsyncRwLock;

use crate::cache::Caches;
use crate::graph::{Graph, GraphError, ItemKind};
use crate::store::Settings;
use crate::util::{join_root, parent_dirs};
use crate::web::guard::filter_hidden;

/// Hard caps for one crawl: past either, the index is partial
/// (`complete == false`) rather than unbounded work against Graph.
pub const MAX_INDEX_ENTRIES: usize = 100_000;
pub const MAX_INDEX_DIRS: usize = 20_000;
/// How often the background loop re-crawls, per the product decision:
/// every ten minutes, cached in memory between cycles.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(600);

/// One indexed entry: a file or folder anywhere under the configured
/// root, at its virtual (root-relative) path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchEntry {
    pub id: String,
    pub name: String,
    pub kind: ItemKind,
    pub size: Option<u64>,
    pub modified: Option<String>,
    /// Virtual path under the configured root, e.g. `/Photos/cat.jpg`.
    pub path: String,
}

/// Whether `name` matches the already-trimmed, already-lowercased query.
pub fn name_matches(name: &str, query_lower: &str) -> bool {
    name.to_lowercase().contains(query_lower)
}

/// The virtual parent of `path` (`/` for a top-level entry or the root).
pub fn parent_of(path: &str) -> String {
    parent_dirs(path)
        .into_iter()
        .last()
        .unwrap_or_else(|| "/".to_string())
}

/// Whether a *file* entry may be shown when the guard reports its
/// *parent chain* locked for this visitor. Files check the parent, never
/// their own path: protection lives on directories, so a file is hidden
/// exactly when an ancestor directory is protected (and not unlocked).
pub fn lock_allows_file(entry: &SearchEntry, locked_parent: bool) -> bool {
    let _ = entry;
    !locked_parent
}

/// Whether a *folder* entry may be shown when the guard reports its
/// *parent chain* locked for this visitor: a folder's own lock hides its
/// contents, never the folder itself (the parent listing shows its name
/// too), so callers check the parent path, not the folder's own.
pub fn lock_allows_folder(entry: &SearchEntry, locked_parent: bool) -> bool {
    let _ = entry;
    !locked_parent
}

/// A point-in-time view of the index for one query.
#[derive(Debug, Clone)]
pub struct IndexSnapshot {
    pub ready: bool,
    pub building: bool,
    pub failed: Option<String>,
    pub entries: Arc<Vec<SearchEntry>>,
    /// The root the current entries were crawled from (`""` before the
    /// first successful build).
    pub root: String,
    pub complete: bool,
}

#[derive(Debug)]
struct IndexState {
    building: bool,
    ready: bool,
    failed: Option<String>,
    entries: Arc<Vec<SearchEntry>>,
    root: String,
    complete: bool,
}

/// The shared, process-wide search index. One instance lives on
/// `AppState`; a single background loop (plus on-demand kicks from the
/// search endpoints) rebuilds it.
pub struct SearchIndex {
    state: RwLock<IndexState>,
    build_lock: tokio::sync::Mutex<()>,
}

impl Default for SearchIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl SearchIndex {
    pub fn new() -> Self {
        Self {
            state: RwLock::new(IndexState {
                building: false,
                ready: false,
                failed: None,
                entries: Arc::new(Vec::new()),
                root: String::new(),
                complete: false,
            }),
            build_lock: tokio::sync::Mutex::new(()),
        }
    }

    /// Drops the current table without starting a build: used when the
    /// Azure credentials change, so the previous registration's entries
    /// can never be served to the new drive. The caller kicks the next
    /// build (which needs the re-authorization that follows).
    pub fn invalidate(&self) {
        let mut state = self.state.write().expect("index state poisoned");
        state.entries = Arc::new(Vec::new());
        state.ready = false;
        state.root = String::new();
        state.complete = false;
        state.failed = None;
    }

    pub fn snapshot(&self) -> IndexSnapshot {
        let state = self.state.read().expect("index state poisoned");
        IndexSnapshot {
            ready: state.ready,
            building: state.building,
            failed: state.failed.clone(),
            entries: Arc::clone(&state.entries),
            root: state.root.clone(),
            complete: state.complete,
        }
    }

    /// Starts a build in the background unless one is already running.
    /// Callers are request handlers and the refresh loop, i.e. always
    /// inside a runtime; outside one there is nothing to spawn onto and
    /// the kick is dropped (the loop's guard covers that case too).
    pub fn kick(self: &Arc<Self>, graph: Arc<Graph>, caches: Arc<Caches>, root: String) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        // Flag the build synchronously: the spawned task sets it again
        // when it acquires the lock, but a snapshot taken between this
        // kick and the task's first poll must already read as building,
        // not as the previous failure.
        {
            let mut state = self.state.write().expect("index state poisoned");
            state.building = true;
            state.failed = None;
        }
        let index = Arc::clone(self);
        handle.spawn(async move {
            index.build_once(&graph, &caches, &root).await;
        });
    }

    /// The ten-minute background loop: crawl, serve from memory, repeat.
    /// An instance with no client configured has nothing to crawl, so the
    /// cycle is a no-op until credentials exist (the first search kicks
    /// a build explicitly once they do).
    ///
    /// Everything here is a `Weak` on purpose: the loop must never be
    /// what keeps `AppState` (and through it the sled store) alive —
    /// dropping the state is how a test hands the data dir to the
    /// recovery CLI, and a strong loop would hold the lock forever. Each
    /// cycle upgrades; a failed upgrade ends the loop for good.
    pub fn spawn_refresh_loop(
        self: &Arc<Self>,
        graph: std::sync::Weak<Graph>,
        caches: std::sync::Weak<Caches>,
        settings: std::sync::Weak<AsyncRwLock<Settings>>,
    ) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        // An instance that boots already configured builds its first
        // index immediately, then every REFRESH_INTERVAL. One that boots
        // unconfigured (first run, before setup) has nothing to crawl:
        // its loop starts with the sleep, and the first search kicks the
        // build once credentials exist. Checking at spawn time — while
        // settings were just loaded and still unwritten — is what keeps
        // that first cycle from racing a just-seeded configuration.
        let authorized_at_boot = settings
            .upgrade()
            .and_then(|settings| {
                settings
                    .try_read()
                    .ok()
                    .map(|settings| !settings.client_id.is_empty())
            })
            .unwrap_or(false);
        let index = Arc::downgrade(self);
        handle.spawn(async move {
            let mut first = true;
            loop {
                if first && !authorized_at_boot {
                    tokio::time::sleep(REFRESH_INTERVAL).await;
                }
                first = false;
                let (Some(index), Some(graph), Some(caches), Some(settings)) = (
                    index.upgrade(),
                    graph.upgrade(),
                    caches.upgrade(),
                    settings.upgrade(),
                ) else {
                    break;
                };
                let root = {
                    let settings = settings.read().await;
                    if settings.client_id.is_empty() {
                        None
                    } else {
                        Some(settings.root_path.clone())
                    }
                };
                if let Some(root) = root {
                    index.build_once(&graph, &caches, &root).await;
                }
                tokio::time::sleep(REFRESH_INTERVAL).await;
            }
        });
    }

    /// One build attempt. A concurrent attempt merges into the running
    /// one (the `try_lock` loser simply returns). A failed attempt keeps
    /// any previous entries serving and records the failure message in
    /// the same Chinese the API layer maps Graph errors to.
    pub async fn build_once(&self, graph: &Graph, caches: &Caches, root: &str) {
        let Ok(_guard) = self.build_lock.try_lock() else {
            return;
        };
        {
            let mut state = self.state.write().expect("index state poisoned");
            state.building = true;
            state.failed = None;
        }
        let outcome = build_entries(graph, caches, root).await;
        // Publish under the lock, log after it is dropped: the rebuild
        // outcome is the one signal a silent background loop owes the
        // operator (it runs every ten minutes with nobody watching).
        let rebuild = {
            let mut state = self.state.write().expect("index state poisoned");
            state.building = false;
            match outcome {
                Ok((entries, complete)) => {
                    let count = entries.len();
                    state.entries = Arc::new(entries);
                    state.root = root.to_string();
                    state.complete = complete;
                    state.ready = true;
                    state.failed = None;
                    Ok((count, complete))
                }
                Err(error) => {
                    let message = graph_error_message(&error);
                    state.failed = Some(message.clone());
                    Err(message)
                }
            }
        };
        match rebuild {
            Ok((count, complete)) => {
                log::info!("search index rebuilt root={root} entries={count} complete={complete}");
            }
            Err(message) => {
                log::warn!("search index rebuild failed root={root}: {message}");
            }
        }
    }
}

/// The API layer's Chinese for a Graph failure, duplicated here (one
/// place per wording; keep the two in step).
fn graph_error_message(error: &GraphError) -> String {
    match error {
        GraphError::NotFound => "资源不存在".to_string(),
        GraphError::Unauthorized => "OneDrive 授权已失效，请重新授权".to_string(),
        GraphError::NotConfigured => "OneDrive 尚未授权".to_string(),
        GraphError::Upstream(detail) => format!("上游请求失败：{detail}"),
    }
}

/// Crawls the whole drive under `root` breadth-first through the shared
/// list cache. Dot entries never enter the index (and dot folders are
/// never descended into), matching what the directory view shows.
async fn build_entries(
    graph: &Graph,
    caches: &Caches,
    root: &str,
) -> Result<(Vec<SearchEntry>, bool), GraphError> {
    let mut queue: VecDeque<(String, String)> = VecDeque::new();
    queue.push_back((join_root(root, "/"), "/".to_string()));
    let mut entries: Vec<SearchEntry> = Vec::new();
    let mut complete = true;
    let mut dirs = 0usize;

    'walk: while let Some((real_dir, virtual_dir)) = queue.pop_front() {
        dirs += 1;
        if dirs > MAX_INDEX_DIRS {
            complete = false;
            break;
        }
        let result = match caches.lists.get(&real_dir).await {
            Some(cached) => (*cached).clone(),
            None => {
                let fetched = graph.list_children(&real_dir).await?;
                let fetched = Arc::new(fetched);
                let _ = caches
                    .lists
                    .insert(real_dir.clone(), Arc::clone(&fetched))
                    .await;
                (*fetched).clone()
            }
        };
        if result.truncated {
            complete = false;
        }
        for item in filter_hidden(result.items) {
            if entries.len() >= MAX_INDEX_ENTRIES {
                complete = false;
                break 'walk;
            }
            let virtual_path = if virtual_dir == "/" {
                format!("/{}", item.name)
            } else {
                format!("{virtual_dir}/{}", item.name)
            };
            let is_folder = item.kind == ItemKind::Folder;
            let name = item.name.clone();
            entries.push(SearchEntry {
                id: item.id,
                name: name.clone(),
                kind: item.kind,
                size: item.size,
                modified: item.modified,
                path: virtual_path.clone(),
            });
            if is_folder {
                let real_child = if real_dir == "/" {
                    format!("/{name}")
                } else {
                    format!("{real_dir}/{name}")
                };
                queue.push_back((real_child, virtual_path));
            }
        }
    }

    entries.sort_by(|a, b| {
        a.path
            .to_lowercase()
            .cmp(&b.path.to_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok((entries, complete))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, kind: ItemKind, path: &str) -> SearchEntry {
        SearchEntry {
            id: format!("id-{name}"),
            name: name.to_string(),
            kind,
            size: Some(1),
            modified: None,
            path: path.to_string(),
        }
    }

    #[test]
    fn name_match_is_case_insensitive_substring() {
        assert!(name_matches("Ubuntu.ISO", "ubuntu"));
        assert!(name_matches("我的照片.jpg", "照片"));
        assert!(!name_matches("notes.txt", "ubuntu"));
        assert!(!name_matches("a.txt", "xyz"));
    }

    #[test]
    fn parent_of_walks_to_the_root() {
        assert_eq!(parent_of("/a/b/c.txt"), "/a/b");
        assert_eq!(parent_of("/a"), "/");
        assert_eq!(parent_of("/"), "/");
    }

    #[test]
    fn lock_filtering_follows_the_folder_self_exception() {
        // The guard's answer for a path: locked when the path itself or an
        // ancestor is a locked directory the visitor has not unlocked.
        let locked = |p: &str| p == "/locked" || p.starts_with("/locked/");

        // Files: anything under the lock is invisible. The check path is
        // the parent (see `lock_allows_file`), so the test feeds the
        // guard's answer for the parent, as the handler computes it.
        let secret = entry("secret.txt", ItemKind::File, "/locked/secret.txt");
        assert!(!lock_allows_file(&secret, locked(&parent_of(&secret.path))));
        let open = entry("open.txt", ItemKind::File, "/open.txt");
        assert!(lock_allows_file(&open, locked(&parent_of(&open.path))));

        // Folders: the locked folder itself stays visible (its name is in
        // the parent listing), its children do not.
        let itself = entry("locked", ItemKind::Folder, "/locked");
        assert!(lock_allows_folder(
            &itself,
            locked(&parent_of(&itself.path))
        ));
        let sub = entry("sub", ItemKind::Folder, "/locked/sub");
        assert!(!lock_allows_folder(&sub, locked(&parent_of(&sub.path))));
        let docs = entry("docs", ItemKind::Folder, "/open/docs");
        assert!(lock_allows_folder(&docs, locked(&parent_of(&docs.path))));
    }

    #[test]
    fn fresh_index_is_empty_not_ready_and_not_building() {
        let index = SearchIndex::new();
        let snap = index.snapshot();
        assert!(!snap.ready);
        assert!(!snap.building);
        assert!(snap.entries.is_empty());
        assert!(snap.failed.is_none());
    }
}
