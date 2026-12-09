use std::sync::Arc;
use std::time::Duration;

use moka::future::Cache;

use crate::graph::ListResult;

const LIST_TTL: Duration = Duration::from_secs(60);
const URL_TTL: Duration = Duration::from_secs(45 * 60);
const THUMB_TTL: Duration = Duration::from_secs(30 * 60);

/// In-process caches keyed by real, root-joined path. Nothing here survives a restart.
pub struct Caches {
    pub lists: Cache<String, Arc<ListResult>>,
    pub urls: Cache<String, String>,
    pub thumbs: Cache<String, Option<String>>,
}

impl Caches {
    pub fn new() -> Self {
        Self {
            lists: Cache::builder().time_to_live(LIST_TTL).build(),
            urls: Cache::builder().time_to_live(URL_TTL).build(),
            thumbs: Cache::builder().time_to_live(THUMB_TTL).build(),
        }
    }
}

impl Default for Caches {
    fn default() -> Self {
        Self::new()
    }
}
