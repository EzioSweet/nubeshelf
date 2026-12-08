use std::collections::HashSet;
use std::sync::Arc;

use futures_util::StreamExt;
use reqwest::{Client, Response};
use serde::Serialize;
use serde_json::Value;
use url::Url;

use crate::util::graph_escape;

/// The `.password` marker file that locks `dir`, as an unescaped path.
///
/// The root's marker sits *at* the root, so this yields `/.password`, not `//.password`.
fn password_of(dir: &str) -> String {
    format!("{}/.password", dir.trim_end_matches('/'))
}

use super::{GraphError, TokenManager};

pub const GRAPH_BASE: &str = "https://graph.microsoft.com/v1.0";
/// The drive selector Graph requires before any `root:` path expression (see [`Graph::drive_path`]).
const DRIVE: &str = "/me/drive";
pub const DEFAULT_MAX_ITEMS: usize = 2000;
/// Marker carried in `GraphError::Upstream` when a body exceeded the caller's limit; callers map it
/// to 413 rather than to a 502, since the drive did nothing wrong.
pub const TOO_LARGE: &str = "too_large";
/// Longest upstream body kept in an error message, so a large HTML error page never reaches the logs.
const BODY_EXCERPT_CHARS: usize = 200;
const CHILDREN_SELECT: &str = "id,name,size,folder,file,image,video,audio,lastModifiedDateTime";
const DOWNLOAD_SELECT: &str = "@microsoft.graph.downloadUrl,size";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    Folder,
    Image,
    Video,
    Audio,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub kind: ItemKind,
    pub size: Option<u64>,
    pub modified: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListResult {
    pub items: Vec<Item>,
    pub truncated: bool,
}

pub struct Graph {
    http: Client,
    /// Same transport as `http`, but never follows a redirect: `/content`'s 302 `Location` *is* the
    /// answer when a tenant omits `downloadUrl`, and following it would fetch the whole file to discard.
    no_redirect: Client,
    tokens: Arc<TokenManager>,
    base: String,
    base_origin: Option<Url>,
    max_items: usize,
}

impl Graph {
    pub fn new(http: Client, tokens: Arc<TokenManager>, base: String, max_items: usize) -> Self {
        Self {
            // A separate client because redirect policy is per-client, not per-request. `expect` is
            // deliberate: falling back to `http` would keep compiling and keep passing tests while
            // silently following the redirect — downloading the entire file to read a header.
            no_redirect: Client::builder()
                .use_rustls_tls()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("build the no-redirect graph client"),
            http,
            tokens,
            base_origin: Url::parse(&base).ok(),
            base,
            max_items,
        }
    }

    pub async fn list_children(&self, dir: &str) -> Result<ListResult, GraphError> {
        let mut url = format!(
            "{}/children?$select={}",
            self.drive_path(dir),
            CHILDREN_SELECT
        );
        let mut seen = HashSet::new();
        seen.insert(url.clone());
        let mut items = Vec::new();
        let mut truncated = false;

        loop {
            let page = self.get_json(&url).await?;
            let mut collected = 0;
            let mut overflowed = false;
            if let Some(values) = page.get("value").and_then(Value::as_array) {
                for value in values {
                    if items.len() >= self.max_items {
                        overflowed = true;
                        break;
                    }
                    if let Some(item) = parse_item(value) {
                        items.push(item);
                        collected += 1;
                    }
                }
            }
            if overflowed {
                truncated = true;
                break;
            }

            let Some(next) = page
                .get("@odata.nextLink")
                .and_then(Value::as_str)
                .map(str::to_string)
            else {
                break;
            };
            if items.len() >= self.max_items {
                truncated = true;
                break;
            }
            // A page that adds nothing but points somewhere new would page forever; without the
            // item budget to stop it, a chain of distinct nextLinks needs its own guard.
            if collected == 0 {
                truncated = true;
                break;
            }
            if !seen.insert(next.clone()) {
                truncated = true;
                break;
            }
            // The follow-up request carries the bearer token and is built by us, so reqwest's
            // redirect credential stripping never runs on it; an off-origin nextLink is dropped.
            if !self.is_same_origin(&next) {
                truncated = true;
                break;
            }
            url = next;
        }

        sort_items(&mut items);
        Ok(ListResult { items, truncated })
    }

    pub async fn download_url(&self, path: &str) -> Result<String, GraphError> {
        let url = format!("{}?$select={}", self.item_path(path), DOWNLOAD_SELECT);
        let page = self.get_json(&url).await?;
        match page
            .get("@microsoft.graph.downloadUrl")
            .and_then(Value::as_str)
        {
            Some(found) => Ok(found.to_string()),
            // Observed on a real `organizations` (work/school) drive: Graph answers 200 with
            // `["@odata.context","@odata.etag","size"]` and no `downloadUrl` at all — a tenant
            // data-protection policy, not a malformed request. `/content` still works on the same
            // account and 302s to the same preauthenticated CDN URL, so take it from there.
            None => self.content_redirect(path).await,
        }
    }

    /// The preauthenticated CDN URL `/content` redirects to, without downloading the body.
    async fn content_redirect(&self, path: &str) -> Result<String, GraphError> {
        let url = format!("{}/content", self.drive_path(path));
        let token = self.tokens.access_token().await?;
        // The shared client follows redirects to fetch bodies; here the Location header *is* the
        // answer, so following would fetch the file just to throw it away.
        let response = self
            .no_redirect
            .get(&url)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|error| GraphError::Upstream(error.to_string()))?;
        let status = response.status();
        if !(status.is_redirection() || status.is_success()) {
            let body = response.text().await.unwrap_or_default();
            return Err(match status.as_u16() {
                401 => GraphError::Unauthorized,
                404 => GraphError::NotFound,
                _ => GraphError::Upstream(format!("graph returned {status}: {}", excerpt(&body))),
            });
        }
        response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
            .ok_or_else(|| {
                GraphError::Upstream(
                    "drive refused a download link (no downloadUrl and no content redirect)"
                        .to_string(),
                )
            })
    }

    /// Reads the body, refusing anything over `limit` without ever holding it in memory.
    ///
    /// Two checks, because one is not enough: a declared `Content-Length` over the limit is rejected
    /// from the header alone (no body is read at all), and a body of unknown length — chunked, or a
    /// CDN that declines to say — is counted chunk by chunk and abandoned the moment it exceeds the
    /// limit. Buffering first would make a huge "text" file fully resident before the refusal, on a
    /// path an anonymous caller can reach on a passwordless instance.
    pub async fn fetch_content(&self, path: &str, limit: usize) -> Result<Vec<u8>, GraphError> {
        let url = format!("{}/content", self.drive_path(path));
        let response = self.get(&url).await?;
        if response
            .content_length()
            .is_some_and(|length| length > limit as u64)
        {
            return Err(GraphError::Upstream(TOO_LARGE.to_string()));
        }
        let mut stream = response.bytes_stream();
        let mut body: Vec<u8> = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| GraphError::Upstream(error.to_string()))?;
            // Checked before appending, so `body` never grows past `limit`.
            if body.len() + chunk.len() > limit {
                return Err(GraphError::Upstream(TOO_LARGE.to_string()));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }

    pub async fn thumbnail_url(&self, path: &str) -> Result<Option<String>, GraphError> {
        let url = format!("{}/thumbnails", self.drive_path(path));
        let page = match self.get_json(&url).await {
            Ok(page) => page,
            Err(GraphError::NotFound) => return Ok(None),
            Err(error) => return Err(error),
        };
        let Some(thumbnail) = page
            .get("value")
            .and_then(Value::as_array)
            .and_then(|sizes| sizes.first())
        else {
            return Ok(None);
        };
        Ok(["large", "medium", "small"].iter().find_map(|size| {
            thumbnail
                .get(*size)?
                .get("url")?
                .as_str()
                .map(str::to_string)
        }))
    }

    pub async fn has_password_file(&self, dir: &str) -> Result<bool, GraphError> {
        let url = format!("{}?$select=id", self.item_path(&password_of(dir)));
        match self.get(&url).await {
            Ok(_) => Ok(true),
            Err(GraphError::NotFound) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// `{base}/me/drive/root:{escaped}` — a path expression that addresses the item at `path` itself.
    ///
    /// Distinct from [`Graph::drive_path`], whose trailing colon makes the URL address the folder and
    /// then follow a *navigation property* (`children`, `content`, `thumbnails`). A sibling file such as
    /// `.password` is not a navigation property: `root:/a/b:/.password` and `root/.password` are both
    /// rejected by the live service with `invalidRequest`, so anything naming a file must go through here.
    fn item_path(&self, path: &str) -> String {
        let trimmed = path.trim_end_matches('/');
        if trimmed.is_empty() {
            // A bare `root:` with nothing after it is a dangling path expression; the root is addressed
            // plainly.
            return format!("{}{DRIVE}/root", self.base);
        }
        format!("{}{DRIVE}/root:{}", self.base, graph_escape(trimmed))
    }

    /// `{base}/me/drive/root` for the drive root, `{base}/me/drive/root:{escaped}:` below it.
    ///
    /// The `/me/drive` selector is not decoration: Graph resolves `root` only relative to a drive, so
    /// `{base}/root:/x:/children` — which looks like the documented path syntax — fails with
    /// `BadRequest: Resource not found for the segment 'root'`. Spec §6.3 writes the template as
    /// `{drive}/root:/{path}:/…`; `DRIVE` is that `{drive}`.
    ///
    /// `/me/drive` is the signed-in user's own drive for both account kinds (personal OneDrive and
    /// OneDrive for Business under `organizations`), which is exactly the single-account model this app
    /// targets.
    fn drive_path(&self, path: &str) -> String {
        let trimmed = path.trim_end_matches('/');
        if trimmed.is_empty() {
            format!("{}{DRIVE}/root", self.base)
        } else {
            format!("{}{DRIVE}/root:{}:", self.base, graph_escape(trimmed))
        }
    }

    /// Scheme, host and port must all match `base`; credentials only ever go to the configured origin.
    fn is_same_origin(&self, url: &str) -> bool {
        let (Some(base), Ok(candidate)) = (self.base_origin.as_ref(), Url::parse(url)) else {
            return false;
        };
        candidate.scheme() == base.scheme()
            && candidate.host_str() == base.host_str()
            && candidate.port_or_known_default() == base.port_or_known_default()
    }

    async fn get_json(&self, url: &str) -> Result<Value, GraphError> {
        let response = self.get(url).await?;
        response
            .json()
            .await
            .map_err(|error| GraphError::Upstream(format!("invalid graph response: {error}")))
    }

    async fn get(&self, url: &str) -> Result<Response, GraphError> {
        let token = self.tokens.access_token().await?;
        let response = self
            .http
            .get(url)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|error| GraphError::Upstream(error.to_string()))?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let body = response.text().await.unwrap_or_default();
        Err(match status.as_u16() {
            401 => GraphError::Unauthorized,
            404 => GraphError::NotFound,
            _ => GraphError::Upstream(format!("graph returned {status}: {}", excerpt(&body))),
        })
    }
}

fn parse_item(value: &Value) -> Option<Item> {
    Some(Item {
        id: value.get("id")?.as_str()?.to_string(),
        name: value.get("name")?.as_str()?.to_string(),
        kind: item_kind(value),
        size: value.get("size").and_then(Value::as_u64),
        modified: value
            .get("lastModifiedDateTime")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

fn item_kind(value: &Value) -> ItemKind {
    if has_facet(value, "folder") {
        ItemKind::Folder
    } else if has_facet(value, "image") {
        ItemKind::Image
    } else if has_facet(value, "video") {
        ItemKind::Video
    } else if has_facet(value, "audio") {
        ItemKind::Audio
    } else {
        ItemKind::File
    }
}

/// An explicit `null` facet means "not this kind"; Graph omits facets it does not have.
fn has_facet(value: &Value, key: &str) -> bool {
    value.get(key).is_some_and(|facet| !facet.is_null())
}

/// Folders first, then by lowercase name; `sort_by` is stable, so names that only differ in case
/// keep the order Graph returned them in.
fn sort_items(items: &mut [Item]) {
    items.sort_by(|left, right| {
        let left_is_file = left.kind != ItemKind::Folder;
        let right_is_file = right.kind != ItemKind::Folder;
        left_is_file
            .cmp(&right_is_file)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
}

fn excerpt(body: &str) -> String {
    body.chars().take(BODY_EXCERPT_CHARS).collect()
}
