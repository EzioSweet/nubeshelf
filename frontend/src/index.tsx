import { render } from "solid-js/web";

import { App } from "./App";
import { canonicalPathname } from "./lib/path";
import "./styles/theme.scss";

const root = document.getElementById("app");
if (!root) {
  throw new Error("缺少挂载点 #app");
}

/**
 * Rewrite the address bar to a pathname the router can read, before the router ever sees it.
 *
 * `@solidjs/router` 1.0.3 computes every `<A>`'s active state with `decodeURI(location.pathname)`
 * (`normalizeLocationPath` in its `dist/index.js`). A bare `%` — a hand-typed or pasted `/100%` —
 * makes that throw a `URIError` from inside a router-owned memo created during a render pass, which
 * no `ErrorBoundary` a route installs can catch: the app hangs on 加载中… with no way out.
 *
 * The guarantee has to live here, at the boundary, rather than in a route effect. A route-level fix
 * only works by accident of render order — on a fresh load nothing has mounted an `<A>` yet, and on
 * `popstate` it depends on Solid's creation-time queue order — so any component that mounts a link
 * in the same pass as a malformed location (Task 18's preview overlay is the obvious candidate)
 * would silently reintroduce the crash. Here, the pathname is repaired before `render()` runs and
 * before `<Router>` binds its own `popstate` listener (listeners bound earlier run first), so no
 * router code ever observes a pathname it cannot decode.
 *
 * `canonicalPathname` returns `""` when the path is already canonical, which is the normal case: a
 * folder click, a gate route and a well-formed deep link are all left exactly as they are, so this
 * cannot loop and cannot interfere with the landing guard in `App.tsx`.
 */
function canonicalizeLocation(): void {
  // The whole URL minus the origin, not just `location.pathname`: a repair must leave the query and the
  // hash where they were, and `canonicalPathname` is what carries them through.
  const current = location.pathname + location.search + location.hash;
  const canonical = canonicalPathname(current);
  if (canonical !== "" && canonical !== current) {
    // `replaceState`, not `pushState`: this is a spelling fix, not a navigation, so it must not add a
    // history entry. The current state is carried over because the router stamps its depth marker
    // there (`_depth`) to tell back from forward; dropping it would corrupt that bookkeeping.
    history.replaceState(history.state, "", canonical);
  }
}

canonicalizeLocation();
window.addEventListener("popstate", canonicalizeLocation);

render(() => <App />, root);
