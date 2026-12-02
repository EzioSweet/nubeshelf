import { createEffect, createMemo, createSignal, onMount, Show } from "solid-js";
import { Route, Router, useLocation, useNavigate, type RouteSectionProps } from "@solidjs/router";

import { ApiError, getConfig, getMe } from "./api/client";
import { landingRedirect, resolveLanding } from "./router";
import { AuthorizeView } from "./views/AuthorizeView";
import { BrowserView } from "./views/BrowserView";
import { LoginView } from "./views/LoginView";
import { SetupView } from "./views/SetupView";
import { ThemeToggle } from "./components/ThemeToggle";
import type { Config } from "./types";
import styles from "./App.module.scss";

/**
 * What the router root hands every route: the site state, and the one way to change it.
 *
 * The config is fetched once, not per route: `/api/config` changes only when someone saves the
 * wizard or the settings panel, so a view that saves calls `refreshConfig()` and the guard re-runs
 * on the fresh answer. Routing alone never hits the network.
 *
 * `props` is what Solid's router passes to a `root` component; naming its fields here is what lets
 * the root read the state without the two halves of the file guessing at each other's shape.
 */
interface ShellProps extends RouteSectionProps {
  state: SiteState;
}

interface SiteState {
  /** `null` until the first load settles. */
  config: () => Config | null;
  /** Whether this browser holds a valid session cookie (from `/api/me`). */
  authenticated: () => boolean;
  /** Why the last load failed, in Chinese, or `""` when it did not. */
  loadError: () => string;
  /** Re-reads `/api/config` + `/api/me`, then re-applies the landing guard. */
  refreshConfig: () => Promise<void>;
}

/**
 * The router root: holds the site state, applies the landing guard, and renders the matched route.
 *
 * The guard is `resolveLanding` (what screen this instance owes the visitor) plus
 * `landingRedirect` (whether the current URL is already that screen). It re-evaluates on the first
 * load, on every route change, and after every `refreshConfig()` — and because `landingRedirect`
 * never returns the path the visitor is on, none of those can loop.
 *
 * Nothing renders until the guard has run once: the catch-all route is the file browser, and
 * mounting it before the guard has spoken would fire API calls the instance is not ready to answer.
 */
function Shell(props: ShellProps) {
  const navigate = useNavigate();
  const location = useLocation();
  const { state } = props;

  /**
   * Where the landing decision wants the visitor sent from the current path, or `null` to stay.
   *
   * A memo, not a signal written by an effect: the router re-renders on a path change before any
   * effect runs, so a route the guard would reject must be hidden by the same render that matches it
   * rather than painted for a frame — Task 17's browser would otherwise fire a listing request for a
   * path the instance is not allowed to serve.
   */
  const redirect = createMemo(() => {
    const cfg = state.config();
    // Nothing to decide on until the first load settles; the `Show` below keeps the route hidden
    // for exactly as long as this returns null for that reason.
    if (cfg === null) {
      return null;
    }
    return landingRedirect(resolveLanding(cfg, state.authenticated()), location.pathname);
  });

  createEffect(() => {
    const target = redirect();
    if (target !== null) {
      navigate(target, { replace: true });
    }
  });

  return (
    <div class={styles.shell}>
      <header class={styles.topbar}>
        <span class={styles.brand}>
          <Show when={state.config()?.siteLogo}>
            {/* A logo is free text: an emoji or a URL, whatever the owner typed in settings. */}
            <span class={styles.logo}>{state.config()?.siteLogo}</span>
          </Show>
          <span>{state.config()?.siteTitle || "one-go"}</span>
        </span>
        <ThemeToggle />
      </header>
      <Show when={state.loadError() === ""} fallback={<p class={styles.notice}>{state.loadError()}</p>}>
        <Show when={state.config() !== null && redirect() === null} fallback={<p class={styles.notice}>加载中…</p>}>
          {props.children}
        </Show>
      </Show>
    </div>
  );
}

export function App() {
  const [config, setConfig] = createSignal<Config | null>(null);
  const [authenticated, setAuthenticated] = createSignal(false);
  const [loadError, setLoadError] = createSignal("");

  const state: SiteState = { config, authenticated, loadError, refreshConfig };

  /**
   * The loaded config, unwrapped.
   *
   * Safe because `Shell` renders its children only once the first load has settled, so a view that
   * is on screen always has one — which is what lets the routes below pass `config` as a plain
   * required prop instead of each re-guarding the same fact.
   */
  const loaded = createMemo(() => config() as Config);

  async function refreshConfig(): Promise<void> {
    try {
      // One round trip for both: `/api/config` says what the instance is, `/api/me` says whether this
      // browser may see it. Together they are the guard's whole input.
      const [cfg, me] = await Promise.all([getConfig(), getMe()]);
      setConfig(cfg);
      setAuthenticated(me.authenticated);
      setLoadError("");
    } catch (reason: unknown) {
      setLoadError(reason instanceof ApiError ? reason.message : "无法读取站点状态");
    }
  }

  onMount(() => {
    void refreshConfig();
  });

  return (
    <Router root={(routerProps) => <Shell state={state} {...routerProps} />}>
      <Route path="/setup" component={() => <SetupView config={loaded()} refreshConfig={refreshConfig} />} />
      <Route path="/login" component={() => <LoginView siteTitle={loaded().siteTitle} refreshConfig={refreshConfig} />} />
      <Route path="/authorize" component={() => <AuthorizeView siteTitle={loaded().siteTitle} />} />
      {/*
       * The catch-all: the file browser, whose URL path *is* the drive path, so it keeps the named
       * splat — `params.path` is the directory to list (empty for the drive root). A named splat also
       * matches the bare `/`, which is why the guard in `Shell` — not the route table — decides who
       * gets the browser; see `landingRedirect` in `router.ts`.
       */}
      <Route path="/*path" component={BrowserView} />
    </Router>
  );
}
