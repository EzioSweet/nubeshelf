import { createEffect, createMemo, createSignal, onMount, For, Show, type JSX } from "solid-js";
import { Route, Router, useLocation, useNavigate, type RouteSectionProps } from "@solidjs/router";

import { ApiError, getConfig, getMe } from "./api/client";
import { postLogout } from "./api/setup";
import { landingRedirect, resolveLanding, type Landing } from "./router";
import { AuthorizeView } from "./views/AuthorizeView";
import { BrowserView } from "./views/BrowserView";
import { LoginView } from "./views/LoginView";
import { SetupView } from "./views/SetupView";
import { FavoritesPanel } from "./components/FavoritesPanel";
import { RecentPanel } from "./components/RecentPanel";
import { SettingsPanel } from "./components/SettingsPanel";
import { ThemeToggle } from "./components/ThemeToggle";
import type { StateRow } from "./components/StatePanel";
import { logoImage } from "./lib/format";
import { FavoritesContext, createFavoritesStore } from "./stores/favorites";
import {
  PANELS,
  PANEL_GLYPHS,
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
 * ### 收藏 / 最近访问 / 设置
 *
 * The three navbar entries and their panels live here rather than in `BrowserView` for one reason: a panel
 * is shell furniture — it hangs off the top bar and outlives the route — while the navigation it triggers
 * belongs to the browser. The split is `PanelStore`'s `pending` handoff: a panel row writes "show this
 * directory, preview this file", and `BrowserView`, the only thing that owns the router and a listing,
 * picks it up. 设置 does not use the handoff — it navigates nowhere — but it shares the one open slot, so
 * opening it closes a list rather than stacking over it.
 *
 * All three are mounted only where they can be used. On `/setup` and `/login` the state endpoints answer
 * 401, so an entry there would be a button that can only fail. 设置 is the exception, and the exception is
 * the whole point: a *configured but unauthorised* instance lands on `/authorize`, and that is precisely
 * the state whose Azure credentials may need fixing — `PUT /api/settings` is writable there (an empty site
 * password makes `session_ok` true), so hiding the panel made the one working door unreachable and left
 * deleting the data directory as the only recovery. The ⚙ entry therefore also mounts on the authorize
 * landing. The two list panels stay browser-only: their endpoints answer 401 anywhere else.
 *
 * `resolveLanding` / `landingRedirect` still decide every redirect exactly as Task 16 wrote them, from the
 * same two inputs; nothing about the gate itself changes here.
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
   * The landing this instance is showing, or `null` while the first load has not settled.
   *
   * One memo for the whole shell: the guard, the navbar entries and the panels all ask the same question,
   * and two memos that each re-derived it is how a navbar entry and its panel could disagree.
   */
  const landing = createMemo<Landing | null>(() => {
    const cfg = state.config();
    if (cfg === null) {
      return null;
    }
    return resolveLanding(cfg, state.authenticated());
  });

  /**
   * Whether the file browser is the screen this instance is showing — and so whether the two list
   * entries and their panels exist at all.
   *
   * `redirect() === null` says the current URL is one the guard accepts; `landing() === "browser"` says
   * the instance is configured enough to serve a listing. Both are needed: a gate route is accepted by
   * the guard but is not the browser, and the state endpoints would answer 401 there.
   */
  const onBrowser = createMemo(() => redirect() === null && landing() === "browser");

  /**
   * Whether the ⚙ entry (and its panel) is on offer here.
   *
   * The browser landing, plus the authorize landing: a configured-but-unauthorised instance is exactly
   * the state whose Azure credentials may need fixing, and `PUT /api/settings` is writable there. See
   * the class comment. Not `setup`/`login`: on `/setup` the wizard *is* the settings form, and `/login`
   * is the door to the panel rather than a place beside it.
   */
  const onSettings = createMemo(
    () => redirect() === null && (landing() === "browser" || landing() === "authorize"),
  );

  /**
   * A panel row's click: turn the snapshot into a navigation and hand it to the browser view.
   *
   * The panel closes as part of `request` — a list left open over the file it just opened would cover the
   * thing the click was for.
   */
  function openRow(row: StateRow): void {
    panels.request(panelTarget(row.path, row.kind));
  }

  /**
   * 退出登录 — ends the site session and shows the password screen again.
   *
   * Offered only when the instance actually asks for a password: on a passwordless site there is no
   * session to end and the endpoint's cookie clear would be a no-op the visitor could not interpret.
   * The backend clears the cookie and answers 200 whatever the caller's state, so the navigation is the
   * whole contract; the guard then sends the visitor to `/login` on the fresh config.
   */
  async function logout(): Promise<void> {
    try {
      await postLogout();
    } finally {
      // Even a failed call leaves the browser where the visitor meant to be: the session is theirs to
      // abandon, and a 502 from a proxy must not strand them inside an authenticated shell.
      await state.refreshConfig();
      navigate("/", { replace: true });
    }
  }

  /** One navbar entry. The button is a toggle, and `PanelStore` is what makes that true. */
  function entry(kind: PanelKind): JSX.Element {
    // 设置 shows a gear and keeps its label as the accessible name; the two lists show their words. The
    // glyph lives in `PANEL_GLYPHS` rather than in a branch here so the navbar stays one map over PANELS.
    const glyph = PANEL_GLYPHS[kind];
    return (
      <button
        type="button"
        class={panels.isOpen(kind) ? styles.navActive : styles.nav}
        // `aria-expanded` because the button opens a disclosure rather than a dialog: the list appears
        // under the bar and the page behind stays usable.
        aria-expanded={panels.isOpen(kind)}
        aria-label={glyph === undefined ? undefined : PANEL_LABELS[kind]}
        title={glyph === undefined ? undefined : PANEL_LABELS[kind]}
        onClick={() => panels.toggle(kind)}
      >
        {glyph ?? PANEL_LABELS[kind]}
      </button>
    );
  }

  /**
   * Whether this landing offers the `kind` entry.
   *
   * The two lists need a listing (their endpoints answer 401 anywhere else); 设置 needs only a landing
   * where `PUT /api/settings` can be saved — see `onSettings`.
   */
  function offers(kind: PanelKind): boolean {
    return kind === "settings" ? onSettings() : onBrowser();
  }

  return (
    <div class={styles.shell}>
      <header class={styles.topbar}>
        <span class={styles.brand}>
          <BrandLogo value={state.config()?.siteLogo ?? ""} />
          <span>{state.config()?.siteTitle || "one-go"}</span>
        </span>
        <Show when={onSettings() || onBrowser()}>
          {/*
           * The entries come from `PANELS`, so the order on screen is the order the constant declares and
           * a test can pin the two together. Two hand-written `entry(...)` calls would have left `PANELS`
           * a comment with a test that compared it to itself. `offers` is the per-landing filter: a gate
           * landing keeps only ⚙, because the two lists would answer 401 there.
           */}
          <nav class={styles.navGroup} aria-label="站点功能">
            <For each={PANELS}>{(kind) => (offers(kind) ? entry(kind) : null)}</For>
          </nav>
        </Show>
        <Show when={state.config()?.siteAuthRequired}>
          {/* Only a site that asks for a password has a session worth ending. */}
          <button class={styles.nav} type="button" onClick={() => void logout()} title="清除本站会话">
            退出登录
          </button>
        </Show>
        <ThemeToggle />
      </header>
      <Show when={state.loadError() === ""} fallback={<p class={styles.notice}>{state.loadError()}</p>}>
        <Show when={state.config() !== null && redirect() === null} fallback={<p class={styles.notice}>加载中…</p>}>
          {props.children}
        </Show>
      </Show>

      {/*
       * The two list panels, mounted in the shell so they float over the route rather than inside it. Only
       * one of the three is ever open — `PanelStore` holds a single slot, so opening 最近访问 while 收藏 is
       * open switches rather than stacks.
       */}
      <Show when={onBrowser()}>
        <FavoritesPanel open={panels.isOpen("favorites")} onClose={() => panels.close()} onOpen={openRow} />
        <RecentPanel open={panels.isOpen("recent")} onClose={() => panels.close()} onOpen={openRow} />
      </Show>
      <Show when={onSettings()}>
        {/*
         * The settings panel is a form, not a list, and it is the only one that writes anything back: the
         * top bar's title comes from `/api/config`, so the shell hands it the same `refreshConfig` the
         * wizard and the login page use — otherwise a saved title would appear only after a refresh.
         * `authorized` is the same flag the landing guard reads, so the panel's 已连接 / 未连接 can never
         * disagree with the screen the guard would show.
         */}
        <SettingsPanel
          open={panels.isOpen("settings")}
          onClose={() => panels.close()}
          authorized={state.config()?.authorized ?? false}
          refreshConfig={state.refreshConfig}
        />
      </Show>
    </div>
  );
}

/**
 * The top bar's logo (spec §2 goal 8: Logo 可配置).
 *
 * The setting is free text — an emoji, a word, or an image address — and the wizard, the panel and the
 * README all promise 图片地址, so an address is drawn as an `<img>` and anything else as a text node.
 * A URL that fails to load falls back to the text rather than leaving the browser's broken-image glyph
 * in the bar, which is what makes the promise safe when the owner mistypes it.
 */
function BrandLogo(props: { value: string }): JSX.Element {
  const [broken, setBroken] = createSignal(false);
  const src = createMemo(() => logoImage(props.value));
  // A new address is a new attempt: the old failure must not stick to the value typed after it.
  createEffect(() => {
    src();
    setBroken(false);
  });
  return (
    <Show
      when={src() !== null && !broken()}
      fallback={<Show when={props.value !== ""}><span class={styles.logo}>{props.value}</span></Show>}
    >
        <img
          class={styles.logoImg}
          src={src() ?? ""}
          alt=""
          onError={() => setBroken(true)}
        />
    </Show>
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
