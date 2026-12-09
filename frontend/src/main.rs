//! Entry point: repair the address bar, then mount the app into `#app`.
//!
//! Canonicalisation and the `popstate` repair are a port of the old Solid
//! `frontend/src/index.tsx`: `canonicalize_location` rewrites a pathname the
//! router cannot decode (a bare `%` in a hand-typed `/100%`) to its canonical
//! spelling with `replaceState` — carrying the current history state over —
//! and it is registered *before* the renderer mounts, so this listener runs
//! before the router binds its own `popstate` listener and no router code
//! ever observes a pathname it cannot decode. On a well-formed URL
//! `canonical_pathname` answers `""` and nothing is rewritten, so this cannot
//! loop and cannot interfere with the landing guard.
//!
//! Mounting: into the `#app` element `index.html` provides (the old
//! `index.tsx` mounted there too and threw when it was absent), rather than
//! the `Renderer::new()` body default — the unused `<div id="app">` the Task 1
//! review flagged is now the mount point the old shell always intended.

use wasm_bindgen::{closure::Closure, JsCast};

use one_go_frontend::app::App;
use one_go_frontend::lib::path::canonical_pathname;

fn canonicalize_location() {
    let Some(window) = web_sys::window() else {
        return;
    };
    let location = window.location();
    // The whole URL minus the origin, not just `pathname`: a repair must leave
    // the query and the hash where they were.
    let current = format!(
        "{}{}{}",
        location.pathname().unwrap_or_default(),
        location.search().unwrap_or_default(),
        location.hash().unwrap_or_default()
    );
    let canonical = canonical_pathname(&current);
    if canonical.is_empty() || canonical == current {
        return;
    }
    if let Ok(history) = window.history() {
        // `replaceState`, not `pushState`: a spelling fix, not a navigation.
        // The current state is carried over because the router stamps its
        // bookkeeping there; dropping it would corrupt that.
        let state = history.state().unwrap_or_default();
        let _ = history.replace_state_with_url(&state, "", Some(&canonical));
    }
}

fn main() {
    canonicalize_location();
    if let Some(window) = web_sys::window() {
        let repair = Closure::wrap(Box::new(canonicalize_location) as Box<dyn FnMut()>);
        let _ = window.add_event_listener_with_callback(
            "popstate",
            repair.as_ref().unchecked_ref(),
        );
        // This listener must outlive `main` for the page's whole lifetime.
        repair.forget();
    }
    let root = web_sys::window()
        .expect("window")
        .document()
        .expect("document")
        .get_element_by_id("app")
        .expect("缺少挂载点 #app");
    yew::Renderer::<App>::with_root(root.into()).render();
}
