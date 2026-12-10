//! The site state: one `/api/config` + `/api/me` load shared by the whole app.
//!
//! The Yew counterpart of the `SiteState` the old Solid `App.tsx` handed its
//! router root: the config is fetched once, not per route, and a view that
//! saves settings calls [`SiteStore::refresh_config`] so the landing guard
//! re-runs on the fresh answer. Routing alone never hits the network.
//!
//! Two loads can race (the shell's first load and a logout refresh, say), so
//! each load takes a [`RequestSeq`] ticket before asking and only the latest
//! ticket may write: a slow earlier answer cannot resurrect session state a
//! faster later one already replaced.

use futures_util::future::{LocalBoxFuture, join};
use yew::prelude::*;

use crate::api::{get_config, get_me};
use crate::types::Config;

use super::request_seq::RequestSeq;

/// A snapshot of the site state. `config` is `None` until the first load
/// settles; `load_error` is why the last load failed, `""` when it did not.
#[derive(Debug, Clone, PartialEq)]
pub struct SiteState {
    pub config: Option<Config>,
    pub admin_authenticated: bool,
    pub load_error: String,
}

impl Default for SiteState {
    fn default() -> Self {
        Self {
            config: None,
            admin_authenticated: false,
            load_error: String::new(),
        }
    }
}

/// The store handed to every route through Yew context.
///
/// `PartialEq` is snapshot **and** identity: Yew's `ContextProvider` only
/// notifies `use_context` consumers when the new context compares unequal to
/// the old one, so equality must turn false the moment a load settles (the
/// snapshot changes) or the shell would sit on its first render forever —
/// while still keeping a freshly created store, whose empty snapshot equals
/// the old one's, a different context (the shared [`RequestSeq`] cell differs).
#[derive(Clone)]
pub struct SiteStore {
    handle: UseStateHandle<SiteState>,
    seq: RequestSeq,
}

impl PartialEq for SiteStore {
    fn eq(&self, other: &Self) -> bool {
        self.handle == other.handle && self.seq.same(&other.seq)
    }
}

impl SiteStore {
    /// The current snapshot.
    pub fn state(&self) -> SiteState {
        (*self.handle).clone()
    }

    /// Re-reads `/api/config` + `/api/me` concurrently (one round trip for
    /// both, like the old `Promise.all`), then lets the shell's guard re-run
    /// on the fresh answer. On failure the previous config and session fact
    /// stay put and only `load_error` changes — the old Solid signals behaved
    /// exactly so. A superseded load writes nothing at all.
    pub fn refresh_config(&self) -> LocalBoxFuture<'static, ()> {
        let handle = self.handle.clone();
        let seq = self.seq.clone();
        let ticket = seq.next();
        let previous = self.state();
        Box::pin(async move {
            let (config, me) = join(get_config(), get_me()).await;
            if !seq.is_current(ticket) {
                return;
            }
            match (config, me) {
                (Ok(config), Ok(me)) => {
                    handle.set(SiteState {
                        config: Some(config),
                        admin_authenticated: me.admin_authenticated,
                        load_error: String::new(),
                    });
                }
                (Err(error), _) | (_, Err(error)) => {
                    handle.set(SiteState {
                        load_error: error.message,
                        ..previous
                    });
                }
            }
        })
    }
}

/// Creates the one store for this component tree. Call it in the app root;
/// the returned handle is stable across re-renders, so every clone handed to
/// context (and every `refresh_config` future) talks to the same state.
#[hook]
pub fn use_site_store() -> SiteStore {
    let handle = use_state_eq(SiteState::default);
    let seq_handle = use_state(RequestSeq::default);
    let seq = (*seq_handle).clone();
    SiteStore { handle, seq }
}
