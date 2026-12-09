use std::sync::Arc;

use nubeshelf::cache::Caches;
use nubeshelf::graph::{
    Graph, GraphError, Item, ItemKind, ListResult, OAuthEndpoints, TokenManager,
};
use nubeshelf::store::{Settings, Store};
use nubeshelf::util::graph_escape;
use nubeshelf::web::guard::{filter_hidden, Guard};
use serde_json::json;
use tokio::sync::RwLock;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TENANT: &str = "contoso-tenant";
const TOKEN_PATH: &str = "/contoso-tenant/oauth2/v2.0/token";

struct Fixture {
    server: MockServer,
    guard: Guard,
    _dir: tempfile::TempDir,
}

impl Fixture {
    async fn new() -> Self {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(dir.path()).unwrap());
        store.set_str("meta:refresh_token", "rt1").unwrap();
        let settings = Settings {
            tenant: TENANT.to_string(),
            client_id: "client-id".to_string(),
            client_secret: "client-secret".to_string(),
            ..Settings::default()
        };
        settings.save(&store).unwrap();
        let tokens = Arc::new(TokenManager::new(
            reqwest::Client::new(),
            store,
            Arc::new(RwLock::new(settings)),
            OAuthEndpoints { base: server.uri() },
        ));
        Mock::given(method("POST"))
            .and(path(TOKEN_PATH))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "at",
                "expires_in": 3600,
            })))
            .expect(1)
            .mount(&server)
            .await;

        let base = format!("{}/v1.0", server.uri());
        let graph = Arc::new(Graph::new(
            reqwest::Client::new(),
            tokens,
            base,
            nubeshelf::graph::DEFAULT_MAX_ITEMS,
        ));
        Self {
            server,
            guard: Guard::new(graph),
            _dir: dir,
        }
    }

    async fn mount_locked(&self, dir: &str, times: u64) {
        Mock::given(method("GET"))
            .and(path(probe_path(dir)))
            .and(query_param("$select", "id"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "pwd"})))
            .expect(times)
            .mount(&self.server)
            .await;
    }

    async fn probe_count(&self) -> usize {
        self.server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.method == wiremock::http::Method::GET)
            .count()
    }
}

fn probe_path(dir: &str) -> String {
    if dir == "/" {
        "/v1.0/me/drive/root:/.password".to_string()
    } else {
        format!("/v1.0/me/drive/root:{}/.password", graph_escape(dir))
    }
}

fn unlocked(paths: &[&str]) -> Vec<String> {
    paths.iter().map(|path| path.to_string()).collect()
}

/// Spec case 1: the only lock sits on an ancestor, so every path below it is locked by it.
#[tokio::test]
async fn locked_at_reports_the_locking_ancestor() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/a", 1).await;

    assert_eq!(
        fixture.guard.locked_at("/a/b", &[], "/").await.unwrap(),
        Some("/a".to_string())
    );
    assert_eq!(fixture.probe_count().await, 2);
}

/// Spec §6.5: a `.password` file inside a folder locks that folder itself.
#[tokio::test]
async fn dir_with_its_own_password_is_locked() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/a", 1).await;

    assert_eq!(
        fixture.guard.locked_at("/a", &[], "/").await.unwrap(),
        Some("/a".to_string())
    );
    assert_eq!(fixture.probe_count().await, 1);
}

/// A `.password` at the drive root locks the root listing itself.
#[tokio::test]
async fn root_lock_blocks_the_root_listing() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/", 1).await;

    assert_eq!(
        fixture.guard.locked_at("/", &[], "/").await.unwrap(),
        Some("/".to_string())
    );
    assert_eq!(fixture.probe_count().await, 1);
}

/// Task 10 resolves the target directory from `nearest_lock`, so it must see the target's own
/// `.password` — otherwise the unlock endpoint 404s for the very folder that is locked.
#[tokio::test]
async fn nearest_lock_sees_the_target_itself() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/a", 1).await;

    assert_eq!(
        fixture.guard.nearest_lock("/a", "/").await.unwrap(),
        Some("/a".to_string())
    );
    assert_eq!(fixture.probe_count().await, 1);
}

/// Entering a folder's own password opens it: the walk continues past it to the root.
#[tokio::test]
async fn an_unlocked_dir_whose_own_password_was_entered_is_open() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/a", 1).await;

    assert_eq!(
        fixture
            .guard
            .locked_at("/a", &unlocked(&["/a"]), "/")
            .await
            .unwrap(),
        None
    );
    assert_eq!(fixture.probe_count().await, 2);
}

/// Spec case 2: a parent unlock must not cover a lock on a deeper directory.
#[tokio::test]
async fn a_parent_unlock_does_not_cover_a_nested_lock() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/a/b", 1).await;
    fixture.mount_locked("/a", 0).await;

    assert_eq!(
        fixture
            .guard
            .locked_at("/a/b/x", &unlocked(&["/a"]), "/")
            .await
            .unwrap(),
        Some("/a/b".to_string())
    );
    assert_eq!(fixture.probe_count().await, 2);
}

/// The walk is deepest first, so the nearest lock wins and shallower probes are never issued.
#[tokio::test]
async fn the_deepest_lock_wins() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/a", 1).await;
    fixture.mount_locked("/", 0).await;

    assert_eq!(
        fixture.guard.locked_at("/a/b", &[], "/").await.unwrap(),
        Some("/a".to_string())
    );
    assert_eq!(fixture.probe_count().await, 2);
}

/// An unlock entry equal to the locking directory clears it, and the walk continues past it.
#[tokio::test]
async fn an_exactly_unlocked_directory_is_not_locked() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/a", 1).await;

    assert_eq!(
        fixture
            .guard
            .locked_at("/a/b/x", &unlocked(&["/a"]), "/")
            .await
            .unwrap(),
        None
    );
    assert_eq!(fixture.probe_count().await, 4);
}

/// Spec case 3: repeated lookups are served from the probe cache, so Graph sees one probe only.
#[tokio::test]
async fn repeat_lookups_probe_graph_only_once() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/a", 1).await;

    let first = fixture.guard.locked_at("/a/b", &[], "/").await.unwrap();
    let second = fixture.guard.locked_at("/a/b", &[], "/").await.unwrap();

    assert_eq!(first, Some("/a".to_string()));
    assert_eq!(second, Some("/a".to_string()));
    assert_eq!(fixture.probe_count().await, 2);
}

/// Spec case 4: unlocking a descendant leaves the ancestor lock in force.
#[tokio::test]
async fn a_child_unlock_does_not_unlock_its_parent() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/a", 1).await;

    assert_eq!(
        fixture
            .guard
            .locked_at("/a/b/c", &unlocked(&["/a/b"]), "/")
            .await
            .unwrap(),
        Some("/a".to_string())
    );
}

/// A sibling whose name merely starts with the unlocked path is a different directory.
#[tokio::test]
async fn a_sibling_sharing_a_prefix_is_not_unlocked() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/a/bc", 1).await;

    assert_eq!(
        fixture
            .guard
            .locked_at("/a/bc/x", &unlocked(&["/a/b"]), "/")
            .await
            .unwrap(),
        Some("/a/bc".to_string())
    );
}

#[tokio::test]
async fn a_root_lock_covers_every_path() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/", 1).await;

    assert_eq!(
        fixture.guard.locked_at("/a/b", &[], "/").await.unwrap(),
        Some("/".to_string())
    );
}

#[tokio::test]
async fn nothing_locked_reports_none() {
    let fixture = Fixture::new().await;

    assert_eq!(
        fixture.guard.locked_at("/a/b", &[], "/").await.unwrap(),
        None
    );
    assert_eq!(fixture.guard.locked_at("/", &[], "/").await.unwrap(), None);
}

#[tokio::test]
async fn an_unreachable_probe_surfaces_the_error() {
    let fixture = Fixture::new().await;
    Mock::given(method("GET"))
        .and(path(probe_path("/a")))
        .respond_with(ResponseTemplate::new(503).set_body_string("boom"))
        .expect(1)
        .mount(&fixture.server)
        .await;

    assert!(matches!(
        fixture.guard.locked_at("/a/b", &[], "/").await,
        Err(GraphError::Upstream(_))
    ));
}

/// A transient upstream failure must not be remembered for the whole 5-minute TTL.
#[tokio::test]
async fn a_failed_probe_is_not_cached() {
    let fixture = Fixture::new().await;
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    Mock::given(method("GET"))
        .and(path(probe_path("/a")))
        .respond_with(move |_request: &wiremock::Request| {
            if seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                ResponseTemplate::new(503).set_body_string("boom")
            } else {
                ResponseTemplate::new(200).set_body_json(json!({"id": "pwd"}))
            }
        })
        .mount(&fixture.server)
        .await;

    assert!(fixture.guard.locked_at("/a/b", &[], "/").await.is_err());
    assert_eq!(
        fixture.guard.locked_at("/a/b", &[], "/").await.unwrap(),
        Some("/a".to_string())
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[tokio::test]
async fn nearest_lock_ignores_the_unlocked_list() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/a/b", 1).await;
    fixture.mount_locked("/a", 1).await;

    assert_eq!(
        fixture
            .guard
            .locked_at("/a/b/x", &unlocked(&["/a/b"]), "/")
            .await
            .unwrap(),
        Some("/a".to_string())
    );
    assert_eq!(
        fixture.guard.nearest_lock("/a/b/x", "/").await.unwrap(),
        Some("/a/b".to_string())
    );
    assert_eq!(
        fixture.guard.nearest_lock("/a/x", "/").await.unwrap(),
        Some("/a".to_string())
    );
    assert_eq!(fixture.guard.nearest_lock("/z/x", "/").await.unwrap(), None);
    // Self-inclusive walks: /a/b/x, /a/b, /a for the first call; /a/x; /z/x, /z, / for the last;
    // the repeated lookups for /a/b/x and /a are served from the probe cache.
    assert_eq!(fixture.probe_count().await, 7);
}

#[tokio::test]
async fn case_and_trailing_slash_variants_share_one_probe() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/a", 1).await;

    assert_eq!(
        fixture.guard.locked_at("/A/B", &[], "/").await.unwrap(),
        Some("/a".to_string())
    );
    assert_eq!(
        fixture.guard.locked_at("/a/b/", &[], "/").await.unwrap(),
        Some("/a".to_string())
    );
    // Each lookup probes `/a/b` itself and then `/a`; the case and trailing-slash variants share
    // the `/a/b` cache entry, so the pair costs two probes rather than four.
    assert_eq!(fixture.probe_count().await, 2);
}

#[tokio::test]
async fn unlock_entries_match_after_normalisation() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/a", 1).await;

    assert_eq!(
        fixture
            .guard
            .locked_at("/a/b", &unlocked(&["/A/"]), "/")
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn locks_stop_at_the_root_and_report_virtual_dirs() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/media", 1).await;
    // 虚拟 "/x" 的真实祖先是 /media/x（无锁）与 /media（有锁）：命中根自身，返回虚拟 "/"
    assert_eq!(
        fixture.guard.locked_at("/x", &[], "/media").await.unwrap(),
        Some("/".to_string())
    );
    // 盘根的 .password 从未被探测
    let requests = fixture.server.received_requests().await.unwrap();
    assert!(requests
        .iter()
        .all(|r| r.url.path() != "/v1.0/me/drive/root:/.password"));
}

#[tokio::test]
async fn a_lock_above_the_root_does_not_lock_the_virtual_tree() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/", 0).await; // 盘根有锁，但根之下没有
    assert_eq!(
        fixture.guard.locked_at("/x", &[], "/media").await.unwrap(),
        None
    );
}

#[tokio::test]
async fn nearest_lock_returns_the_virtual_ancestor_under_the_root() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/media/sub", 1).await;
    assert_eq!(
        fixture
            .guard
            .nearest_lock("/sub/deep/file", "/media")
            .await
            .unwrap(),
        Some("/sub".to_string())
    );
}

#[tokio::test]
async fn unlocked_entries_are_real_paths_not_virtual_ones() {
    let fixture = Fixture::new().await;
    fixture.mount_locked("/media/sub", 1).await;
    // 真实路径条目精确命中真实锁定目录
    assert_eq!(
        fixture
            .guard
            .locked_at("/sub/x", &unlocked(&["/media/sub"]), "/media")
            .await
            .unwrap(),
        None
    );
    // 虚拟拼写 "/sub" 不匹配真实目录 /media/sub 本身（探测结果已被缓存，第二次只比对集合）
    assert_eq!(
        fixture
            .guard
            .locked_at("/sub/x", &unlocked(&["/sub"]), "/media")
            .await
            .unwrap(),
        Some("/sub".to_string())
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
