//! `/api/search` over the background index: the crawl builds from the
//! same Graph listings as `/api/list`, and the query re-decides lock
//! visibility per visitor — a locked folder's contents never leak to a
//! visitor who has not unlocked it, while the folder itself stays
//! findable, exactly as in the parent listing.

use actix_web::http::StatusCode;
use actix_web::web::Data;
use actix_web::{test, App};
use nubeshelf::store::{hash_folder_password, Settings};
use nubeshelf::util::graph_escape;
use nubeshelf::{build_app_state_with, AppState};
use serde_json::{json, Value};
use wiremock::matchers::{method, path as request_path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TENANT: &str = "contoso-tenant";
const TOKEN_PATH: &str = "/contoso-tenant/oauth2/v2.0/token";
const LIST_SELECT: &str = "id,name,size,folder,file,image,video,audio,lastModifiedDateTime";

struct Fixture {
    state: Data<AppState>,
    server: MockServer,
    _dir: tempfile::TempDir,
}

impl Fixture {
    async fn new() -> Self {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().expect("temp dir");
        let state = build_app_state_with(
            dir.path(),
            nubeshelf::graph::OAuthEndpoints { base: server.uri() },
            format!("{}/v1.0", server.uri()),
            100,
        )
        .expect("build app state");
        Mock::given(method("POST"))
            .and(request_path(TOKEN_PATH))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "at",
                "expires_in": 3600,
            })))
            .mount(&server)
            .await;
        Self {
            state: Data::new(state),
            server,
            _dir: dir,
        }
    }

    async fn authorized_public_root(&self) {
        let settings = Settings {
            tenant: TENANT.to_string(),
            client_id: "client-id".to_string(),
            client_secret: "client-secret".to_string(),
            public_access: true,
            ..Settings::default()
        };
        self.state
            .store
            .set_str("meta:refresh_token", "rt1")
            .expect("seed refresh token");
        *self.state.settings.write().await = settings.clone();
        self.state.tokens.update_settings(&settings);
    }

    async fn mount_children(&self, dir: &str, body: Value) {
        Mock::given(method("GET"))
            .and(request_path(children_path(dir)))
            .and(query_param("$select", LIST_SELECT))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&self.server)
            .await;
    }

    /// Seeds folder protection in the in-memory settings: `folders` guarded by one password
    /// at version 1 (the version minted cookies below carry).
    async fn protect(&self, folders: &[&str]) {
        let mut settings = self.state.settings.read().await.clone();
        settings.protected_folders =
            folders.iter().map(|folder| folder.to_string()).collect();
        settings.folder_password_hash = hash_folder_password("pw");
        settings.folder_password_version = 1;
        *self.state.settings.write().await = settings.clone();
        self.state.tokens.update_settings(&settings);
    }

    async fn mount_drive(&self) {
        self.mount_children(
            "/",
            json!({"value": [
                folder("d-photos", "Photos"),
                {"id": "f-cat", "name": "cat.jpg", "image": {}, "size": 10},
                folder("d-locked", "locked"),
                {"id": "f-hidden", "name": ".cat-hidden", "file": {}, "size": 1},
            ]}),
        )
        .await;
        self.mount_children(
            "/Photos",
            json!({"value": [
                {"id": "f-catphoto", "name": "cat-photo.png", "image": {}, "size": 20},
            ]}),
        )
        .await;
        self.mount_children(
            "/locked",
            json!({"value": [
                {"id": "f-secret", "name": "cat-secret.txt", "file": {}, "size": 5},
            ]}),
        )
        .await;
        self.protect(&["/locked"]).await;
    }

    async fn get(&self, uri: &str) -> Res {
        send(&self.state, test::TestRequest::get().uri(uri)).await
    }

    async fn get_with_unlock(&self, uri: &str) -> Res {
        let token = nubeshelf::web::cookies::sign_unlock(
            &self.state.secret,
            nubeshelf::web::api::unix_now() + 60,
            1,
        );
        send(
            &self.state,
            test::TestRequest::get()
                .uri(uri)
                .cookie(actix_web::cookie::Cookie::new("unlocked", token)),
        )
        .await
    }

    async fn post(&self, uri: &str) -> Res {
        send(&self.state, test::TestRequest::post().uri(uri)).await
    }

    /// Kicks a build and polls the search endpoint until the index
    /// reports ready (the build runs on spawned tasks against the mock).
    async fn ready_search(&self, q: &str) -> Res {
        let _ = self.post("/api/search/refresh").await;
        for _ in 0..200 {
            let res = self.get(&format!("/api/search?q={q}")).await;
            if res.json()["ready"] == json!(true) {
                return res;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("index never became ready");
    }
}

struct Res {
    status: StatusCode,
    body: Vec<u8>,
}

impl Res {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("json body")
    }

    fn names(&self) -> Vec<String> {
        self.json()["items"]
            .as_array()
            .expect("items array")
            .iter()
            .map(|item| item["name"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    fn paths(&self) -> Vec<String> {
        self.json()["items"]
            .as_array()
            .expect("items array")
            .iter()
            .map(|item| item["path"].as_str().unwrap_or_default().to_string())
            .collect()
    }
}

async fn send(state: &Data<AppState>, req: test::TestRequest) -> Res {
    let state = state.clone();
    let app = test::init_service(
        App::new().configure(move |cfg| nubeshelf::configure_app(cfg, state.clone())),
    )
    .await;
    let resp = test::call_service(&app, req.to_request()).await;
    let status = resp.status();
    let body = test::read_body(resp).await.to_vec();
    Res { status, body }
}

fn children_path(dir: &str) -> String {
    if dir == "/" {
        "/v1.0/me/drive/root/children".to_string()
    } else {
        format!("/v1.0/me/drive/root:{}:/children", graph_escape(dir))
    }
}

fn folder(id: &str, name: &str) -> Value {
    json!({"id": id, "name": name, "folder": {"childCount": 0}})
}

#[actix_web::test]
async fn search_serves_index_and_hides_locked_contents_from_the_public() {
    let f = Fixture::new().await;
    f.authorized_public_root().await;
    f.mount_drive().await;

    let res = f.ready_search("cat").await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["indexComplete"], json!(true));
    assert_eq!(
        res.names(),
        ["cat.jpg".to_string(), "cat-photo.png".to_string()],
        "locked contents and dot entries must not leak: {}",
        res.json()
    );
    assert_eq!(
        res.paths(),
        ["/cat.jpg".to_string(), "/Photos/cat-photo.png".to_string()]
    );

    // The locked folder itself stays findable by name — only its
    // contents are hidden, exactly as in the parent listing.
    let res = f.ready_search("locked").await;
    assert_eq!(res.names(), ["locked".to_string()]);
    assert_eq!(res.paths(), ["/locked".to_string()]);
}

#[actix_web::test]
async fn search_rejects_blank_and_overlong_queries() {
    let f = Fixture::new().await;
    f.authorized_public_root().await;

    let blank = f.get("/api/search?q=%20%20").await;
    assert_eq!(blank.status, StatusCode::BAD_REQUEST);
    assert_eq!(blank.json()["error"]["code"], json!("bad_request"));

    let long = format!("/api/search?q={}", "a".repeat(201));
    let over = f.get(&long).await;
    assert_eq!(over.status, StatusCode::BAD_REQUEST);
}

/// The global unlock cookie opens protected contents to search as well: the same visitor who
/// may list `/locked` may find its files by name.
#[actix_web::test]
async fn search_reveals_locked_contents_to_an_unlocked_visitor() {
    let f = Fixture::new().await;
    f.authorized_public_root().await;
    f.mount_drive().await;

    // Build the index first (the public searches above prove the hiding; here the unlocked
    // visitor must see the secret file once the index is ready).
    let _ = f.ready_search("cat").await;

    let res = f.get_with_unlock("/api/search?q=cat").await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["ready"], json!(true));
    // Entries come back in path order, so the secret file slots between `/cat.jpg` and
    // `/photos/cat-photo.png`.
    assert_eq!(
        res.names(),
        [
            "cat.jpg".to_string(),
            "cat-secret.txt".to_string(),
            "cat-photo.png".to_string(),
        ]
    );
}
