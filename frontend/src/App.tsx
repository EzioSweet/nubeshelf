import { Route, Router, type RouteSectionProps } from "@solidjs/router";

import styles from "./App.module.scss";

/**
 * Placeholder screens for the routes later tasks fill in.
 *
 * Each one only names the route it stands for, so a fresh build proves the wiring works without
 * pretending to be a view. Nothing here reads `/api/config`: the landing state machine
 * (`resolveLanding` in `router.ts`) is wired up by Task 16.
 */
function Placeholder(props: { route: string }) {
  return (
    <main class={styles.placeholder}>
      <p class={styles.route}>{props.route}</p>
      <p class={styles.hint}>前端骨架占位页面，由后续任务实现。</p>
    </main>
  );
}

/** The router root: a bare frame that renders the matched route inside it. */
function Shell(props: RouteSectionProps) {
  return (
    <div class={styles.shell}>
      <header class={styles.topbar}>one-go</header>
      {props.children}
    </div>
  );
}

function SetupPlaceholder() {
  return <Placeholder route="/setup" />;
}

function LoginPlaceholder() {
  return <Placeholder route="/login" />;
}

/**
 * The catch-all. Task 17 turns it into the file browser, whose URL path *is* the drive path, so it
 * keeps the named splat: `params.path` is the directory to list (empty for the drive root).
 *
 * A named splat also matches the bare `/`, and the static `/setup` and `/login` routes outscore it.
 * The router hands splat params still percent-encoded, so Task 17 must decode before listing.
 */
function BrowserPlaceholder(props: RouteSectionProps) {
  return <Placeholder route={`/*path → /${props.params.path ?? ""}`} />;
}

export function App() {
  return (
    <Router root={Shell}>
      <Route path="/setup" component={SetupPlaceholder} />
      <Route path="/login" component={LoginPlaceholder} />
      <Route path="/*path" component={BrowserPlaceholder} />
    </Router>
  );
}
