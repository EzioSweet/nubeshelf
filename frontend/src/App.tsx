import { createEffect, createMemo, createSignal, onMount, For, Show, type JSX } from "solid-js";
import { Route, Router, useLocation, useNavigate, type RouteSectionProps } from "@solidjs/router";

import { ApiError, getConfig, getMe } from "./api/client";
import { landingRedirect, resolveLanding } from "./router";
import { AuthorizeView } from "./views/AuthorizeView";
import { BrowserView } from "./views/BrowserView";
import { LoginView } from "./views/LoginView";
import { SetupView } from "./views/SetupView";
import { FavoritesPanel } from "./components/FavoritesPanel";
import { RecentPanel } from "./components/RecentPanel";
import { ThemeToggle } from "./components/ThemeToggle";
import type { StateRow } from "./components/StatePanel";
import { FavoritesContext, createFavoritesStore } from "./stores/favorites";
import {
  PANELS,
  PANEL_LABELS,
  PanelContext,
  createPanelStore,
  panelTarget,
  usePanels,
  type PanelKind,
} from "./stores/panel";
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
  /** Why the last load failed, in Chinese; `""` when it did not. */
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
 *
 * ### 收藏 / 最近访问
 *
 * The two navbar entries and their panels live here rather than in `BrowserView` for one reason: a panel
 * is shell furniture — it hangs off the top bar and outlives the route — while the navigation it triggers
 * belongs to the browser. The split is `PanelStore`'s `pending` handoff: a panel row writes "show this
 * directory, preview this file", and `BrowserView`, the only thing that owns the router and a listing,
 * picks it up.
 *
 * Both panels are mounted only on the browser landing. On a gate route (setup / login / authorize) the
 * state endpoints answer 401, so an entry there would be a button that can only fail — and the guard is
 * otherwise untouched: `resolveLanding` / `landingRedirect` still decide every redirect exactly as Task 16
 * wrote them, from the same two inputs.
 */
function Shell(props: ShellProps) {
  const navigate = useNavigate();
  const location = useLocation();
  const { state } = props;
  const panels = usePanels();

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

  /**
   * Whether the file browser is the screen this instance is showing — and so whether the two state
   * entries and their panels exist at all.
   *
   * `redirect() === null` says the current URL is one the guard accepts; `resolveLanding(...) === "browser"`
   * says the instance is configured enough to serve a listing. Both are needed: a gate route is accepted
   * by the guard but is not the browser, and the state endpoints would answer 401 there.
   */
  const onBrowser = createMemo(() => {
    const cfg = state.config();
    if (cfg === null || redirect() !== null) {
      return false;
    }
    return resolveLanding(cfg, state.authenticated()) === "browser";
  });

  /**
   * A panel row's click: turn the snapshot into a navigation and hand it to the browser view.
   *
   * The panel closes as part of `request` — a list left open over the file it just opened would cover the
   * thing the click was for.
   */
  function openRow(row: StateRow): void {
    panels.request(panelTarget(row.path, row.kind));
  }

  /** One navbar entry. The button is a toggle, and `PanelStore` is what makes that true. */
  function entry(kind: PanelKind): JSX.Element {
    return (
      <button
        type="button"
        class={panels.isOpen(kind) ? styles.navActive : styles.nav}
        // `aria-expanded` because the button opens a disclosure rather than a dialog: the list appears
        // under the bar and the page behind stays usable.
        aria-expanded={panels.isOpen(kind)}
        onClick={() => panels.toggle(kind)}
      >
        {PANEL_LABELS[kind]}
      </button>
    );
  }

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
        <Show when={onBrowser()}>
          {/*
           * The entries come from `PANELS`, so the order on screen is the order the constant declares and
           * a test can pin the two together. Two hand-written `entry(...)` calls would have left `PANELS`
           * a comment with a test that compared it to itself.
           */}
          <nav class={styles.navGroup} aria-label="站点功能">
            <For each={PANELS}>{(kind) => entry(kind)}</For>
          </nav>
        </Show>
        <ThemeToggle />
      </header>
      <Show when={state.loadError() === ""} fallback={<p class={styles.notice}>{state.loadError()}</p>}>
        <Show when={state.config() !== null && redirect() === null} fallback={<p class={styles.notice}>加载中…</p>}>
          {props.children}
        </Show>
      </Show>

      {/*
       * The two panels, mounted in the shell so they float over the route rather than inside it. Only one
       * is ever open — `PanelStore` holds a single slot, so opening 最近访问 while 收藏 is open switches
       * rather than stacks.
       */}
      <Show when={onBrowser()}>
        <FavoritesPanel open={panels.isOpen("favorites")} onClose={() => panels.close()} onOpen={openRow} />
        <RecentPanel open={panels.isOpen("recent")} onClose={() => panels.close()} onOpen={openRow} />
      </Show>
    </div>
  );
}

export function App() {
  const [config, setConfig] = createSignal<Config | null>(null);
  const [authenticated, setAuthenticated] = createSignal(false);
  const [loadError, setLoadError] = createSignal("");

  const state: SiteState = { config, authenticated, loadError, refreshConfig };
  // Created here, in the app's own reactive root, so one owner lives as long as the session: the navbar,
  // both panels and the preview's heart all read the same favourites list.
  const favorites = createFavoritesStore();
  const panels = createPanelStore();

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
    <PanelContext.Provider value={panels}>
      <FavoritesContext.Provider value={favorites}>
        <Router root={(routerProps) => <Shell state={state} {...routerProps} />}>
          <Route path="/setup" component={() => <SetupView config={loaded()} refreshConfig={refreshConfig} />} />
          <Route
            path="/login"
            component={() => <LoginView siteTitle={loaded().siteTitle} refreshConfig={refreshConfig} />}
          />
          <Route path="/authorize" component={() => <AuthorizeView siteTitle={loaded().siteTitle} />} />
          {/*
           * The catch-all: the file browser, whose URL path *is* the drive path, so it keeps the named
           * splat — `params.path` is the directory to list (empty for the drive root). A named splat also
           * matches the bare `/`, which is why the guard in `Shell` — not the route table — decides who
           * gets the browser; see `landingRedirect` in `router.ts`.
           */}
          <Route path="/*path" component={BrowserView} />
        </Router>
      </FavoritesContext.Provider>
    </PanelContext.Provider>
  );
}
