use std::sync::Arc;
use std::time::Duration;

use nubeshelf::graph::{Graph, GraphError, Item, ItemKind, OAuthEndpoints, TokenManager};
use nubeshelf::store::{Settings, Store};
use serde_json::{json, Value};
use tokio::sync::RwLock;
use wiremock::matchers::{bearer_token, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TENANT: &str = "contoso-tenant";
const TOKEN_PATH: &str = "/contoso-tenant/oauth2/v2.0/token";
const LIST_SELECT: &str = "id,name,size,folder,file,image,video,audio,lastModifiedDateTime";

struct Fixture {
    server: MockServer,
    graph: Graph,
    base: String,
    _dir: tempfile::TempDir,
}

impl Fixture {
    async fn new(max_items: usize) -> Self {
        Self::build(max_items, None).await
    }

    /// A fixture whose Graph traffic goes to `base` instead of the mock server, so a hand-written
    /// HTTP response can be shaped in ways wiremock's `Full` bodies cannot express (chunked, no
    /// `Content-Length`, a body that never finishes).
    async fn pointing_at(base: &str) -> Self {
        Self::build(100, Some(base.to_string())).await
    }

    async fn build(max_items: usize, base_override: Option<String>) -> Self {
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

        let base = base_override.unwrap_or_else(|| format!("{}/v1.0", server.uri()));
        let graph = Graph::new(reqwest::Client::new(), tokens, base.clone(), max_items);
        Self {
            server,
            graph,
            base,
            _dir: dir,
        }
    }

    async fn mount_get(&self, request_path: &str, template: ResponseTemplate, times: u64) {
        Mock::given(method("GET"))
            .and(path(request_path))
            .respond_with(template)
            .expect(times)
            .mount(&self.server)
            .await;
    }

    async fn mount_json(&self, request_path: &str, status: u16, body: Value, times: u64) {
        self.mount_get(
            request_path,
            ResponseTemplate::new(status).set_body_json(body),
            times,
        )
        .await;
    }

    async fn get_request_urls(&self) -> Vec<String> {
        self.server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.method == wiremock::http::Method::GET)
            .map(|request| request.url.to_string())
            .collect()
    }
}

fn file(id: &str, name: &str) -> Value {
    json!({"id": id, "name": name, "file": {"mimeType": "text/plain"}, "size": 10})
}

/// Serves one hand-written HTTP response, then closes the connection.
///
/// wiremock can only answer with a `Full` body, which always carries a `Content-Length`; the two
/// shapes that matter here — a chunked body with no declared length, and a body that announces far
/// more than it sends — can only be produced by writing the response by hand. Returns the Graph base
/// URL that points at the responder.
fn spawn_raw_graph(response: Vec<u8>, hold: Duration) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind raw responder");
    let address = listener.local_addr().expect("local addr");
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        // Drain the request head so the client is not still writing while we answer.
        let mut request = Vec::new();
        let mut byte = [0u8; 1];
        while !request.ends_with(b"\r\n\r\n") {
            match std::io::Read::read(&mut stream, &mut byte) {
                Ok(1) => request.push(byte[0]),
                _ => return,
            }
        }
        assert!(
            String::from_utf8_lossy(&request).starts_with("GET "),
            "unexpected request"
        );
        if std::io::Write::write_all(&mut stream, &response).is_err() {
            return;
        }
        // Deliberately leave the exchange open: the body never ends, so a reader that waits for it
        // hangs, and only a reader that stops at its own limit can return.
        std::thread::sleep(hold);
    });
    format!("http://{address}/v1.0")
}

/// A chunked 200 with no `Content-Length` and no terminating chunk, i.e. a body of unknown length
/// that never finishes.
fn unfinished_chunked_response(sent: usize) -> Vec<u8> {
    let mut response = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    let chunk = "x".repeat(1024);
    let mut written = 0;
    while written < sent {
        response.extend_from_slice(format!("{:x}\r\n{chunk}\r\n", chunk.len()).as_bytes());
        written += chunk.len();
    }
    response
}

#[tokio::test]
async fn lists_all_pages_folders_first_then_name_case_insensitively() {
    let fixture = Fixture::new(100).await;
    let next_link = format!("{}/page2", fixture.base);
    Mock::given(method("GET"))
        .and(path("/v1.0/me/drive/root/children"))
        .and(bearer_token("at"))
        .and(query_param("$select", LIST_SELECT))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "value": [
                file("1", "b.TXT"),
                {"id": "2", "name": "Photos", "folder": {"childCount": 1}},
            ],
            "@odata.nextLink": next_link,
        })))
        .expect(1)
        .mount(&fixture.server)
        .await;
    fixture
        .mount_json(
            "/v1.0/page2",
            200,
            json!({
                "value": [
                    {"id": "3", "name": "apple.txt", "file": {}, "size": 1},
                    {"id": "4", "name": "docs", "folder": {"childCount": 0}},
                    {
                        "id": "5",
                        "name": "clip.mp4",
                        "video": {"duration": 1},
                        "size": 5,
                        "lastModifiedDateTime": "2024-05-01T00:00:00Z",
                    },
                    {"id": "6", "name": "song.mp3", "audio": {}},
                    {"id": "7", "name": "pic.jpg", "image": {}},
                ],
            }),
            1,
        )
        .await;

    let result = fixture.graph.list_children("/").await.unwrap();

    assert!(!result.truncated);
    let names: Vec<&str> = result.items.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "docs",
            "Photos",
            "apple.txt",
            "b.TXT",
            "clip.mp4",
            "pic.jpg",
            "song.mp3"
        ]
    );
    let kinds: Vec<ItemKind> = result.items.iter().map(|item| item.kind).collect();
    assert_eq!(
        kinds,
        [
            ItemKind::Folder,
            ItemKind::Folder,
            ItemKind::File,
            ItemKind::File,
            ItemKind::Video,
            ItemKind::Image,
            ItemKind::Audio,
        ]
    );
    let clip = result
        .items
        .iter()
        .find(|item| item.name == "clip.mp4")
        .unwrap();
    assert_eq!(clip.id, "5");
    assert_eq!(clip.size, Some(5));
    assert_eq!(clip.modified.as_deref(), Some("2024-05-01T00:00:00Z"));
}

#[tokio::test]
async fn every_request_carries_the_drive_selector() {
    // Graph resolves `root` only relative to a drive. A URL that reads like the documented path syntax
    // but skips `/me/drive` fails against the real service with
    // `BadRequest: Resource not found for the segment 'root'` — which is invisible to a mock that
    // mirrors the wrong assumption, so the prefix is pinned here for both the root and a nested path.
    let fixture = Fixture::new(100).await;
    for (path, probe) in [
        ("/", "/v1.0/me/drive/root/children"),
        ("/a/b", "/v1.0/me/drive/root:/a/b:/children"),
    ] {
        fixture
            .mount_json(
                probe,
                200,
                json!({"value": [{"id": "1", "name": "x.txt", "size": 1}]}),
                1,
            )
            .await;
        let listed = fixture.graph.list_children(path).await.unwrap();
        assert_eq!(
            listed.items.len(),
            1,
            "listing {path} must reach the drive-scoped URL"
        );
    }
}

#[tokio::test]
async fn non_root_listing_uses_the_escaped_path_form() {
    let fixture = Fixture::new(100).await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me/drive/root:/my%20photos:/children"))
        .and(query_param("$select", LIST_SELECT))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "value": [{"id": "1", "name": "nested", "folder": {"childCount": 0}}],
        })))
        .expect(1)
        .mount(&fixture.server)
        .await;

    let result = fixture.graph.list_children("/my photos/").await.unwrap();

    assert_eq!(result.items.len(), 1);
    assert_eq!(result.items[0].name, "nested");
    assert_eq!(result.items[0].kind, ItemKind::Folder);
}

#[tokio::test]
async fn stops_at_max_items_and_flags_truncated() {
    let fixture = Fixture::new(5).await;
    let next_link = format!("{}/page2", fixture.base);
    fixture
        .mount_json(
            "/v1.0/me/drive/root/children",
            200,
            json!({
                "value": [file("1", "a"), file("2", "b"), file("3", "c")],
                "@odata.nextLink": next_link,
            }),
            1,
        )
        .await;
    fixture
        .mount_json(
            "/v1.0/page2",
            200,
            json!({"value": [file("4", "d"), file("5", "e"), file("6", "f")]}),
            1,
        )
        .await;

    let result = fixture.graph.list_children("/").await.unwrap();

    assert_eq!(result.items.len(), 5);
    let names: Vec<&str> = result.items.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(names, ["a", "b", "c", "d", "e"]);
    assert!(result.truncated);
}

#[tokio::test]
async fn exactly_max_items_without_more_is_not_truncated() {
    let fixture = Fixture::new(3).await;
    fixture
        .mount_json(
            "/v1.0/me/drive/root/children",
            200,
            json!({"value": [file("1", "a"), file("2", "b"), file("3", "c")]}),
            1,
        )
        .await;

    let result = fixture.graph.list_children("/").await.unwrap();

    assert_eq!(result.items.len(), 3);
    assert!(!result.truncated);
}

#[tokio::test]
async fn self_referential_next_link_terminates() {
    let fixture = Fixture::new(100).await;
    let url = format!(
        "{}/me/drive/root:/loop:/children?$select={}",
        fixture.base, LIST_SELECT
    );
    Mock::given(method("GET"))
        .and(path("/v1.0/me/drive/root:/loop:/children"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "value": [file("1", "a")],
            "@odata.nextLink": url,
        })))
        .mount(&fixture.server)
        .await;

    let result = tokio::time::timeout(Duration::from_secs(2), fixture.graph.list_children("/loop"))
        .await
        .expect("list_children did not terminate")
        .unwrap();

    assert_eq!(result.items.len(), 1);
    assert!(result.truncated);
    assert_eq!(fixture.get_request_urls().await.len(), 1);
}

#[tokio::test]
async fn mutually_referencing_next_links_terminate() {
    let fixture = Fixture::new(100).await;
    let first = format!(
        "{}/me/drive/root:/loop:/children?$select={}",
        fixture.base, LIST_SELECT
    );
    let second = format!("{}/loop-again", fixture.base);
    Mock::given(method("GET"))
        .and(path("/v1.0/me/drive/root:/loop:/children"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "value": [file("1", "a")],
            "@odata.nextLink": second,
        })))
        .mount(&fixture.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1.0/loop-again"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "value": [file("2", "b")],
            "@odata.nextLink": first,
        })))
        .mount(&fixture.server)
        .await;

    let result = tokio::time::timeout(Duration::from_secs(2), fixture.graph.list_children("/loop"))
        .await
        .expect("list_children did not terminate")
        .unwrap();

    assert_eq!(result.items.len(), 2);
    assert!(result.truncated);
    assert_eq!(fixture.get_request_urls().await.len(), 2);
}

#[tokio::test]
async fn empty_page_with_a_fresh_next_link_terminates() {
    let fixture = Fixture::new(100).await;
    let second = format!("{}/empty-1", fixture.base);
    let third = format!("{}/empty-2", fixture.base);
    fixture
        .mount_json(
            "/v1.0/me/drive/root/children",
            200,
            json!({"value": [file("1", "a")], "@odata.nextLink": second}),
            1,
        )
        .await;
    fixture
        .mount_json(
            "/v1.0/empty-1",
            200,
            json!({"value": [], "@odata.nextLink": third}),
            1,
        )
        .await;

    let result = tokio::time::timeout(Duration::from_secs(2), fixture.graph.list_children("/"))
        .await
        .expect("list_children did not terminate")
        .unwrap();

    assert_eq!(result.items.len(), 1);
    assert!(result.truncated);
    assert_eq!(fixture.get_request_urls().await.len(), 2);
}

/// A hostile `@odata.nextLink` must never receive the bearer token: the follow-up request is built by
/// the client itself, so reqwest's redirect credential stripping does not apply to it.
#[tokio::test]
async fn foreign_host_next_link_is_not_followed() {
    let fixture = Fixture::new(100).await;
    fixture
        .mount_json(
            "/v1.0/me/drive/root/children",
            200,
            json!({
                "value": [file("1", "a"), file("2", "b")],
                "@odata.nextLink": "https://evil.example.com/v1.0/page2",
            }),
            1,
        )
        .await;

    let result = tokio::time::timeout(Duration::from_secs(2), fixture.graph.list_children("/"))
        .await
        .expect("list_children did not terminate")
        .unwrap();

    let names: Vec<&str> = result.items.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(names, ["a", "b"]);
    assert!(result.truncated);
    assert_eq!(fixture.get_request_urls().await.len(), 1);
}

/// The port is part of the origin, so a nextLink on the right host but a different port is foreign too.
#[tokio::test]
async fn next_link_with_a_foreign_port_is_not_followed() {
    let fixture = Fixture::new(100).await;
    let foreign_port = fixture
        .server
        .address()
        .port()
        .checked_add(1)
        .expect("no port left to point at");
    fixture
        .mount_json(
            "/v1.0/me/drive/root:/dir:/children",
            200,
            json!({
                "value": [file("1", "a")],
                "@odata.nextLink": format!("http://127.0.0.1:{foreign_port}/v1.0/page2"),
            }),
            1,
        )
        .await;

    let result = fixture.graph.list_children("/dir").await.unwrap();

    assert_eq!(result.items.len(), 1);
    assert!(result.truncated);
    assert_eq!(fixture.get_request_urls().await.len(), 1);
}

#[tokio::test]
async fn missing_directory_is_not_found() {
    let fixture = Fixture::new(100).await;
    fixture
        .mount_json(
            "/v1.0/me/drive/root:/gone:/children",
            404,
            json!({"error": {"code": "itemNotFound"}}),
            1,
        )
        .await;

    assert_eq!(
        fixture.graph.list_children("/gone").await,
        Err(GraphError::NotFound)
    );
}

#[tokio::test]
async fn unauthorized_response_is_unauthorized() {
    let fixture = Fixture::new(100).await;
    fixture
        .mount_json(
            "/v1.0/me/drive/root/children",
            401,
            json!({"error": {"code": "InvalidAuthenticationToken"}}),
            1,
        )
        .await;

    assert_eq!(
        fixture.graph.list_children("/").await,
        Err(GraphError::Unauthorized)
    );
}

#[tokio::test]
async fn server_error_is_upstream_with_a_short_body_excerpt() {
    let fixture = Fixture::new(100).await;
    fixture
        .mount_get(
            "/v1.0/me/drive/root/children",
            ResponseTemplate::new(503).set_body_string("x".repeat(1000)),
            1,
        )
        .await;

    let error = fixture.graph.list_children("/").await.unwrap_err();
    let GraphError::Upstream(message) = error else {
        panic!("expected Upstream, got {error:?}");
    };
    assert!(message.contains("503"), "{message}");
    assert!(message.len() < 300, "excerpt was not truncated: {message}");
}

#[tokio::test]
async fn fetch_content_over_limit_is_too_large() {
    let fixture = Fixture::new(100).await;
    fixture
        .mount_get(
            "/v1.0/me/drive/root:/big.bin:/content",
            ResponseTemplate::new(200).set_body_string("0123456789"),
            1,
        )
        .await;

    assert_eq!(
        fixture.graph.fetch_content("/big.bin", 4).await,
        Err(GraphError::Upstream("too_large".to_string()))
    );
}

#[tokio::test]
async fn fetch_content_stops_reading_a_bodiless_length_at_the_limit() {
    // A body of unknown length (chunked, no `Content-Length`) that never ends: only a reader that
    // counts as it reads can stop. Buffering first would hang here until the connection closed.
    let base = spawn_raw_graph(
        unfinished_chunked_response(64 * 1024),
        Duration::from_secs(5),
    );
    let fixture = Fixture::pointing_at(&base).await;

    let result = tokio::time::timeout(
        Duration::from_secs(2),
        fixture.graph.fetch_content("/big.txt", 4096),
    )
    .await
    .expect("fetch_content did not stop at the limit");

    assert_eq!(result, Err(GraphError::Upstream("too_large".to_string())));
}

#[tokio::test]
async fn fetch_content_rejects_an_oversized_content_length_without_reading_the_body() {
    // The header promises a gibibyte; the responder sends a handful of bytes and then stalls. Only a
    // `Content-Length` pre-check can answer without waiting for a body that never arrives.
    let base = spawn_raw_graph(
        b"HTTP/1.1 200 OK\r\nContent-Length: 1073741824\r\n\r\nshort".to_vec(),
        Duration::from_secs(5),
    );
    let fixture = Fixture::pointing_at(&base).await;

    let result = tokio::time::timeout(
        Duration::from_secs(2),
        fixture.graph.fetch_content("/big.txt", 4096),
    )
    .await
    .expect("fetch_content did not reject an oversized Content-Length");

    assert_eq!(result, Err(GraphError::Upstream("too_large".to_string())));
}

#[tokio::test]
async fn fetch_content_follows_the_download_redirect_within_the_limit() {
    let fixture = Fixture::new(100).await;
    let location = format!("{}/download/file", fixture.base);
    fixture
        .mount_get(
            "/v1.0/me/drive/root:/small.bin:/content",
            ResponseTemplate::new(302).insert_header("location", location.as_str()),
            1,
        )
        .await;
    fixture
        .mount_get(
            "/v1.0/download/file",
            ResponseTemplate::new(200).set_body_string("payload"),
            1,
        )
        .await;

    assert_eq!(
        fixture
            .graph
            .fetch_content("/small.bin", 100)
            .await
            .unwrap(),
        b"payload"
    );
}

#[tokio::test]
async fn thumbnails_prefer_large_then_medium_then_small() {
    let fixture = Fixture::new(100).await;
    fixture
        .mount_json(
            "/v1.0/me/drive/root:/large.png:/thumbnails",
            200,
            json!({"value": [{
                "id": "0",
                "large": {"url": "https://cdn/large"},
                "medium": {"url": "https://cdn/medium"},
                "small": {"url": "https://cdn/small"},
            }]}),
            1,
        )
        .await;
    fixture
        .mount_json(
            "/v1.0/me/drive/root:/medium.png:/thumbnails",
            200,
            json!({"value": [{
                "id": "0",
                "medium": {"url": "https://cdn/medium"},
                "small": {"url": "https://cdn/small"},
            }]}),
            1,
        )
        .await;
    fixture
        .mount_json(
            "/v1.0/me/drive/root:/none.png:/thumbnails",
            404,
            json!({"error": {"code": "itemNotFound"}}),
            1,
        )
        .await;

    assert_eq!(
        fixture.graph.thumbnail_url("/large.png").await.unwrap(),
        Some("https://cdn/large".to_string())
    );
    assert_eq!(
        fixture.graph.thumbnail_url("/medium.png").await.unwrap(),
        Some("https://cdn/medium".to_string())
    );
    assert_eq!(
        fixture.graph.thumbnail_url("/none.png").await.unwrap(),
        None
    );
}

#[tokio::test]
async fn download_url_returns_the_presigned_url() {
    let fixture = Fixture::new(100).await;
    Mock::given(method("GET"))
        // No trailing colon: `@microsoft.graph.downloadUrl` is a property of the item, so the URL
        // addresses the item itself. The trailing-colon form answers 200 with the field absent.
        .and(path("/v1.0/me/drive/root:/doc.pdf"))
        .and(query_param("$select", "@microsoft.graph.downloadUrl,size"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "@microsoft.graph.downloadUrl": "https://cdn/doc.pdf?sig=abc",
            "size": 42,
        })))
        .expect(1)
        .mount(&fixture.server)
        .await;

    assert_eq!(
        fixture.graph.download_url("/doc.pdf").await.unwrap(),
        "https://cdn/doc.pdf?sig=abc"
    );
}

#[tokio::test]
async fn a_tenant_that_omits_download_url_falls_back_to_the_content_redirect() {
    // A real `organizations` drive answers the metadata request 200 with
    // ["@odata.context","@odata.etag","size"] and no downloadUrl — a tenant data-protection policy.
    // The presigned link must come from /content's 302 instead.
    let fixture = Fixture::new(100).await;
    let cdn = format!("{}/cdn/elysia.mp3", fixture.server.uri());
    Mock::given(method("GET"))
        .and(path("/v1.0/me/drive/root:/galgame/elysia.mp3"))
        .and(query_param("$select", "@microsoft.graph.downloadUrl,size"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "@odata.context": "https://graph.microsoft.com/v1.0/$metadata#drives/root/item",
            "@odata.etag": "\"{tag},1\"",
            "size": 284160,
        })))
        .expect(1)
        .mount(&fixture.server)
        .await;
    // The redirect must be *read*, not followed: following would fetch the whole file to discard it.
    Mock::given(method("GET"))
        .and(path("/v1.0/me/drive/root:/galgame/elysia.mp3:/content"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", cdn.as_str()))
        .expect(1)
        .mount(&fixture.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/cdn/elysia.mp3"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"never fetched"))
        .expect(0)
        .mount(&fixture.server)
        .await;

    assert_eq!(
        fixture
            .graph
            .download_url("/galgame/elysia.mp3")
            .await
            .unwrap(),
        cdn
    );
}

#[tokio::test]
async fn a_drive_refusing_both_links_says_so() {
    let fixture = Fixture::new(100).await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me/drive/root:/secret.bin"))
        .and(query_param("$select", "@microsoft.graph.downloadUrl,size"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"size": 1})))
        .mount(&fixture.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me/drive/root:/secret.bin:/content"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"inline, no redirect"))
        .mount(&fixture.server)
        .await;

    let error = fixture.graph.download_url("/secret.bin").await.unwrap_err();
    assert!(
        error
            .to_string()
            .contains("no downloadUrl and no content redirect"),
        "unexpected error: {error}"
    );
}

#[tokio::test]
async fn password_file_probe_maps_200_to_true_and_404_to_false() {
    let fixture = Fixture::new(100).await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me/drive/root:/locked/.password"))
        .and(query_param("$select", "id"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "pwd"})))
        .expect(1)
        .mount(&fixture.server)
        .await;
    fixture
        .mount_json(
            "/v1.0/me/drive/root:/open/.password",
            404,
            json!({"error": {"code": "itemNotFound"}}),
            1,
        )
        .await;

    assert!(fixture.graph.has_password_file("/locked").await.unwrap());
    assert!(!fixture.graph.has_password_file("/open").await.unwrap());
}

#[tokio::test]
async fn root_password_probe_uses_the_bare_root_not_a_path_expression() {
    let fixture = Fixture::new(100).await;
    fixture
        .mount_json(
            "/v1.0/me/drive/root:/.password",
            404,
            json!({"error": {"code": "itemNotFound"}}),
            1,
        )
        .await;

    assert!(!fixture.graph.has_password_file("/").await.unwrap());
}

#[tokio::test]
async fn null_facets_are_not_treated_as_the_kind_and_broken_items_are_skipped() {
    let fixture = Fixture::new(100).await;
    fixture
        .mount_json(
            "/v1.0/me/drive/root/children",
            200,
            json!({"value": [
                {"id": "1", "name": "plain", "folder": null, "image": null, "file": {}},
                {"id": "2"},
                {"name": "no-id"},
            ]}),
            1,
        )
        .await;

    let result = fixture.graph.list_children("/").await.unwrap();

    assert_eq!(result.items.len(), 1);
    assert_eq!(result.items[0].kind, ItemKind::File);
}

#[test]
fn item_kinds_serialise_as_lowercase_strings() {
    for (kind, expected) in [
        (ItemKind::Folder, "\"folder\""),
        (ItemKind::Image, "\"image\""),
        (ItemKind::Video, "\"video\""),
        (ItemKind::Audio, "\"audio\""),
        (ItemKind::File, "\"file\""),
    ] {
        assert_eq!(serde_json::to_string(&kind).unwrap(), expected);
    }

    let item = Item {
        id: "1".to_string(),
        name: "a.txt".to_string(),
        kind: ItemKind::File,
        size: None,
        modified: None,
    };
    assert_eq!(
        serde_json::to_value(&item).unwrap(),
        json!({"id": "1", "name": "a.txt", "kind": "file", "size": null, "modified": null})
    );
}
