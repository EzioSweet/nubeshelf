import { createEffect, createMemo, createSignal, onMount, For, Show, type JSX } from "solid-js";
import { A, Navigate, Route, Router, useLocation, useNavigate, type RouteSectionProps } from "@solidjs/router";

import { ApiError, getConfig, getMe } from "./api/client";
import { postLogout } from "./api/setup";
import { landingRedirect, resolveLanding, type Landing } from "./router";
import { AdminView } from "./views/AdminView";
import { AuthorizeView } from "./views/AuthorizeView";
import { BrowserView } from "./views/BrowserView";
import { SetupView } from "./views/SetupView";
import { FavoritesPanel } from "./components/FavoritesPanel";
import { RecentPanel } from "./components/RecentPanel";
import { ThemeToggle } from "./components/ThemeToggle";
import type { StateRow } from "./components/StatePanel";
import { logoImage } from "./lib/format";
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
 * The config is fetched once, not per route: `/api/config` changes only when someone saves settings or
 * binds an authenticator, so a view that saves calls `refreshConfig()` and the guard re-runs on the fresh
 * answer. Routing alone never hits the network.
 *
 * `props` is what Solid's router passes to a `root` component; naming its fields here is what lets the
 * root read the state without the two halves of the file guessing at each other's shape.
 */
interface ShellProps extends RouteSectionProps {
  state: SiteState;
}

interface SiteState {
  /** `null` until the first load settles. */
  config: () => Config | null;
  /**
   * Whether this browser holds a valid admin session (from `/api/me.adminAuthenticated`).
   *
   * There is no site password any more, so this is the only "who is asking" fact the SPA has — and it is
   * the one the guard, the navbar and the panels all branch on.
   */
  adminAuthenticated: () => boolean;
  /** Why the last load failed, in Chinese; `""` when it did not. */
  loadError: () => string;
  /** Re-reads `/api/config` + `/api/me`, then re-applies the landing guard. */
  refreshConfig: () => Promise<void>;
}

/**
 * The router root: holds the site state, applies the landing guard, and renders the matched route.
 *
 * The guard is `resolveLanding` (what screen this instance owes the visitor) plus `landingRedirect`
 * (whether the current URL is already that screen). It re-evaluates on the first load, on every route
 * change, and after every `refreshConfig()` — and because `landingRedirect` never returns the path the
 * visitor is on, none of those can loop.
 *
 * Nothing renders until the guard has run once: the catch-all route is the file browser, and mounting it
 * before the guard has spoken would fire API calls the instance is not ready to answer.
 *
 * ### 收藏 / 最近访问
 *
 * The two list entries and their panels live here rather than in `BrowserView` for one reason: a panel is
 * shell furniture — it hangs off the top bar and outlives the route — while the navigation it triggers
 * belongs to the browser. The split is `PanelStore`'s `pending` handoff: a panel row writes "show this
 * directory, preview this file", and `BrowserView`, the only thing that owns the router and a listing,
 * picks it up.
 *
 * Both are mounted only for the admin, on the browser landing, because that is the only state in which
 * they can work: `GET /api/favorites`, `GET /api/recent` and the progress write all require an admin
 * session (spec §5.4). An entry shown to a public visitor would be a button whose every click is a 401.
 *
 * The settings entry that used to live here is gone: it is a page at `/admin` now (spec §6.2), reachable
 * from the top bar as a link rather than as a panel.
 */
function Shell(props: ShellProps): JSX.Element {
  const navigate = useNavigate();
  const location = useLocation();
  const { state } = props;
  const panels = usePanels();

  /**
   * Where the landing decision wants the visitor sent from the current path, or `null` to stay.
   *
   * A memo, not a signal written by an effect: the router re-renders on a path change before any effect
   * runs, so a route the guard would reject must be hidden by the same render that matches it rather than
   * painted for a frame — the browser would otherwise fire a listing request for a path the instance is
   * not allowed to serve.
   */
  const redirect = createMemo(() => {
    const cfg = state.config();
    // Nothing to decide on until the first load settles; the `Show` below keeps the route hidden for
    // exactly as long as this returns null for that reason.
    if (cfg === null) {
      return null;
    }
    return landingRedirect(resolveLanding(cfg, state.adminAuthenticated()), location.pathname);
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
   * One memo for the whole shell: the guard and the navbar entries ask the same question, and two memos
   * that each re-derived it is how a navbar entry and its route could disagree.
   */
  const landing = createMemo<Landing | null>(() => {
    const cfg = state.config();
    if (cfg === null) {
      return null;
    }
    return resolveLanding(cfg, state.adminAuthenticated());
  });

  /**
   * Whether the file browser is the screen this instance is showing — and so whether the two list entries
   * and their panels exist at all.
   *
   * `redirect() === null` says the current URL is one the guard accepts; `landing() === "browser"` says the
   * instance is configured enough to serve a listing. Both are needed: a gate route is accepted by the
   * guard but is not the browser, and the state endpoints answer 401 there.
   */
  const onBrowser = createMemo(() => redirect() === null && landing() === "browser");

  /** A panel row's click: turn the snapshot into a navigation and hand it to the browser view. */
  function openRow(row: StateRow): void {
    panels.request(panelTarget(row.path, row.kind));
  }

  /**
   * 退出登录 — ends the admin session and returns to the browser's public state.
   *
   * Offered only to the admin, because there is no session to end otherwise. The backend clears the cookie
   * and answers 200 whatever the caller's state, so the navigation is the whole contract; the guard then
   * sends a private instance's ex-admin to `/admin` on the fresh config.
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
          <BrandLogo value={state.config()?.siteLogo ?? ""} />
          <span>{state.config()?.siteTitle || "one-go"}</span>
        </span>
        {/*
         * The two list entries, and only for the admin: their endpoints answer 401 to anyone else, so on a
         * public instance the entries would be buttons that can only fail. The order on screen is the order
         * `PANELS` declares, so a test can pin the two together.
         */}
        <Show when={state.adminAuthenticated() && onBrowser()}>
          <nav class={styles.navGroup} aria-label="站点功能">
            <For each={PANELS}>{(kind) => entry(kind)}</For>
          </nav>
        </Show>
        {/*
         * The admin entry is a link, not a panel toggle: `/admin` is a page (spec §6.2), so it should be
         * middle-clickable, bookmarkable and rendered as an anchor. It is shown on every landing — it is
         * how a stranger becomes the admin on a private instance, and how an owner gets in anywhere else.
         */}
        <A class={styles.nav} href="/admin">
          管理
        </A>
        <Show when={state.adminAuthenticated()}>
          {/* Only an admin has a session worth ending. */}
          <button class={styles.nav} type="button" onClick={() => void logout()} title="退出管理员登录">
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
       * one is ever open — `PanelStore` holds a single slot, so opening 最近访问 while 收藏 is open switches
       * rather than stacks.
       */}
      <Show when={state.adminAuthenticated() && onBrowser()}>
        <FavoritesPanel open={panels.isOpen("favorites")} onClose={() => panels.close()} onOpen={openRow} />
        <RecentPanel open={panels.isOpen("recent")} onClose={() => panels.close()} onOpen={openRow} />
      </Show>
    </div>
  );
}

/**
 * The top bar's logo (spec §2 goal 8: Logo 可配置).
 *
 * The setting is free text — an emoji, a word, or an image address — and the wizard and the README both
 * promise 图片地址, so an address is drawn as an `<img>` and anything else as a text node. A URL that fails
 * to load falls back to the text rather than leaving the browser's broken-image glyph in the bar, which is
 * what makes the promise safe when the owner mistypes it.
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
      fallback={
        <Show when={props.value !== ""}>
          <span class={styles.logo}>{props.value}</span>
        </Show>
      }
    >
      <img class={styles.logoImg} src={src() ?? ""} alt="" onError={() => setBroken(true)} />
    </Show>
  );
}

export function App() {
  const [config, setConfig] = createSignal<Config | null>(null);
  const [adminAuthenticated, setAdminAuthenticated] = createSignal(false);
  const [loadError, setLoadError] = createSignal("");

  const state: SiteState = { config, adminAuthenticated, loadError, refreshConfig };
  // Created here, in the app's own reactive root, so one owner lives as long as the session: the navbar,
  // both panels and the preview's heart all read the same favourites list.
  const favorites = createFavoritesStore();
  const panels = createPanelStore();

  /**
   * The loaded config, unwrapped.
   *
   * Safe because `Shell` renders its children only once the first load has settled, so a view that is on
   * screen always has one — which is what lets the routes below pass `config` as a plain required prop
   * instead of each re-guarding the same fact.
   */
  const loaded = createMemo(() => config() as Config);

  async function refreshConfig(): Promise<void> {
    try {
      // One round trip for both: `/api/config` says what the instance is, `/api/me` says whether this
      // browser is the admin. Together they are the guard's whole input.
      const [cfg, me] = await Promise.all([getConfig(), getMe()]);
      setConfig(cfg);
      setAdminAuthenticated(me.adminAuthenticated);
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
          {/*
           * The two admin pages. Both hand the same view every prop, and `/admin/recover` differs only in
           * `recover`: it opens on the token form, because it is the address the local CLI's output points
           * at and a person following it has a token in hand. The guard never bounces either (see
           * `landingRedirect`) — they decide from their own state.
           */}
          <Route
            path="/admin"
            component={() => (
              <AdminView
                config={loaded()}
                adminAuthenticated={adminAuthenticated()}
                refreshConfig={refreshConfig}
              />
            )}
          />
          <Route
            path="/admin/recover"
            component={() => (
              <AdminView
                config={loaded()}
                adminAuthenticated={adminAuthenticated()}
                refreshConfig={refreshConfig}
                recover
              />
            )}
          />
          {/*
           * `/login` is not a screen any more. It is kept as a redirect for the bookmarks, the README and
           * the CLI's older output that still say /login, and because a bare 404-on-a-known-address is a
           * worse way to learn the address changed.
           */}
          <Route path="/login" component={() => <Navigate href="/admin" />} />
          <Route
            path="/authorize"
            component={() => (
              <AuthorizeView siteTitle={loaded().siteTitle} adminAuthenticated={adminAuthenticated()} />
            )}
          />
          {/*
           * The catch-all: the file browser, whose URL path *is* the drive path, so it keeps the named
           * splat — `params.path` is the directory to list (empty for the drive root). A named splat also
           * matches the bare `/`, which is why the guard in `Shell` — not the route table — decides who gets
           * the browser; see `landingRedirect` in `router.ts`.
           *
           * The admin flag is handed down because the preview overlay's private writes are admin-only
           * (spec §5.4): the heart, the 最近访问 record and the progress reports. The router's own props
           * still have to be forwarded — they carry the splat.
           */}
          <Route
            path="/*path"
            component={(routerProps: RouteSectionProps) => (
              <BrowserView {...routerProps} adminAuthenticated={adminAuthenticated()} />
            )}
          />
        </Router>
      </FavoritesContext.Provider>
    </PanelContext.Provider>
  );
}
