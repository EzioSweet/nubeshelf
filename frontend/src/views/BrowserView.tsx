import { createEffect, createMemo, createSignal, For, on, Show, type JSX } from "solid-js";
import { A, useNavigate, useSearchParams, type RouteSectionProps } from "@solidjs/router";

import { AUTH_START_PATH } from "../api/setup";
import { Breadcrumb } from "../components/Breadcrumb";
import { FileList } from "../components/FileList";
import { LockModal } from "../components/LockModal";
import { ViewerOverlay } from "../components/viewer/ViewerOverlay";
import { PREVIEW_PARAM, previewPath } from "../components/viewer/preview";
import { createBrowserStore } from "../stores/browser";
import { usePanels } from "../stores/panel";
import { childPath, decodeSplatParam, encodeApiPath, parentPath } from "../lib/path";
import { readViewMode, writeViewMode, type ViewMode } from "../lib/viewMode";
import type { SortBy, SortDir } from "../lib/sort";
import type { Item } from "../types";
import styles from "./BrowserView.module.scss";

/** The sort dropdown. `modified` is labelled 修改时间 because that is what a visitor reads from it. */
const SORT_OPTIONS: Array<{ value: SortBy; label: string }> = [
  { value: "name", label: "名称" },
  { value: "size", label: "大小" },
  { value: "modified", label: "修改时间" },
];

/**
 * The props the shell hands this view: the router's own section props, plus the one fact every private
 * write in the app branches on.
 */
export interface BrowserViewProps extends RouteSectionProps {
  /**
   * Whether this browser holds an admin session (`/api/me.adminAuthenticated`).
   *
   * The listing itself only needs `canRead`, which `publicAccess` already covers — but the preview
   * overlay's heart, 最近访问 write and progress reports are all admin-only (spec §5.4), so the view is
   * where that flag enters the browser half of the app.
   */
  adminAuthenticated: boolean;
}

/**
 * 文件浏览器 — the catch-all `/*path`, where the URL path *is* the drive path.
 *
 * The whole view is driven by one reactive read: the router's splat param. An effect on it calls
 * `store.load`, so a folder click, a browser back, a refresh and a pasted deep link all take the same
 * route into the same store — which is also the only place that decides what a `locked` answer means.
 *
 * The splat arrives percent-encoded, so `decodeSplatParam` runs before anything asks the API; skipping
 * it would request a directory literally named `%E7%9B%B8%E5%86%8C`.
 *
 * The splat can be trusted to be *well-formed* — no bare `%` — because the app entry repairs the
 * address bar before the router is handed the location (`canonicalPathname` in `index.tsx`). That is
 * deliberately not re-checked here: a route effect cannot protect this route anyway, because the
 * router's own `<A>` active-state memo throws in the same render pass that would mount this view, i.e.
 * before any effect of ours could run. Anything that navigates in app must encode with `encodeApiPath`
 * (see `open` below), which is the other half of the same guarantee.
 */
export function BrowserView(props: BrowserViewProps): JSX.Element {
  const navigate = useNavigate();
  const [searchParams, setSearchParams] = useSearchParams();
  const store = createBrowserStore();
  const panels = usePanels();
  const [mode, setMode] = createSignal<ViewMode>(readViewMode(localStorage));
  const [sort, setSort] = createSignal<{ by: SortBy; dir: SortDir }>({ by: "name", dir: "asc" });

  createEffect(
    on(
      () => props.params.path,
      (raw) => {
        void store.load(decodeSplatParam(raw));
      },
    ),
  );

  /**
   * The navigation a navbar panel asked for, applied here because this is the only component that owns
   * the router and a listing (`stores/panel.ts` explains the handoff).
   *
   * Directory and preview are written as **one** navigation rather than a `navigate` followed by a
   * `setSearchParams`: the query setter merges into the location it can see right now, so a second call
   * would put `?preview=` on the directory the visitor was leaving. Building the whole URL means one
   * history entry, which is also what the back button should do — land back on the folder the panel was
   * opened from, not halfway into it.
   *
   * The preview is written into the same URL rather than checked first: `previewToShow` already refuses to
   * paint an overlay while the directory it sits on is locked or gated, so a snapshot that points into a
   * locked subtree lands on the folder, answers the lock there, and the preview comes back on its own once
   * the listing can read it — which is the same behaviour a hand-typed `?preview=` already has.
   *
   * `consume` runs before the navigation, not after: the effect re-runs the moment `pending` changes, and
   * clearing it first is what guarantees one click means one navigation however the router batches.
   */
  createEffect(() => {
    const target = panels.pending();
    if (target === null) {
      return;
    }
    panels.consume();
    const dir = encodeApiPath(target.dir);
    if (target.preview === null) {
      navigate(dir);
      return;
    }
    navigate(`${dir}?${new URLSearchParams({ [PREVIEW_PARAM]: target.preview }).toString()}`);
  });

  function chooseMode(next: ViewMode): void {
    setMode(next);
    writeViewMode(next, localStorage);
  }

  /**
   * One dropdown for two choices, so the direction is never a control the visitor has to find
   * separately: picking a key also applies the direction that key is usually wanted in (A→Z for a
   * name, largest first for a size, newest first for a date). The arrow next to it reverses it.
   */
  function chooseSort(by: SortBy): void {
    const dir: SortDir = by === "name" ? "asc" : "desc";
    setSort({ by, dir });
    store.setSort(by, dir);
  }

  function toggleDir(): void {
    const { by, dir } = sort();
    const next: SortDir = dir === "asc" ? "desc" : "asc";
    setSort({ by, dir: next });
    store.setSort(by, next);
  }

  /**
   * A folder is a URL; a file is a query on the URL that is already there.
   *
   * The folder's name is encoded on the way in, which is what makes the address bar, the breadcrumb
   * and `decodeSplatParam` agree on a name carrying `#`, `?`, `%` or a space.
   *
   * A file writes `?preview=<path>` and stays on the same page (spec §7.2). The router's setter does the
   * encoding — it merges into `location.search` through `URLSearchParams`, the only spelling that
   * survives a name like `相册/100% #1.jpg`; a hand-built `?preview=` string would let the `#` start a
   * fragment and lose half the path. It is a **push**, so the back button closes the preview.
   */
  function open(item: Item): void {
    if (item.kind === "folder") {
      navigate(encodeApiPath(childPath(store.state.path, item.name)));
      return;
    }
    setSearchParams({ [PREVIEW_PARAM]: childPath(store.state.path, item.name) });
  }

  /**
   * The preview the address bar asks for, or `null`.
   *
   * Read through the router's query, so a refresh, a bookmark, a pasted link and a back/forward step all
   * restore the same file with no code of their own: the overlay derives everything else from this string
   * plus the listing. `previewPath` is what turns the router's record (which can hold an array for a
   * repeated key) back into one path.
   */
  const preview = createMemo(() => previewPath(searchParams));

  /**
   * The path to show, or `null` when nothing is on screen.
   *
   * Four listing states guarantee the file cannot be read, and in each the query is left alone so the
   * preview comes back on its own once the state clears:
   *
   * - a locked directory: `/api/stream` refuses it too, and the lock modal is the thing to answer;
   * - a dead site session, a dead drive authorization, or a missing one: every endpoint refuses, and the
   *   body behind the overlay is the only way out (管理员登录 / 重新授权).
   *
   * A *generic* listing failure is not on the list: a folder whose listing timed out can still hold a
   * perfectly readable file, and each viewer reports its own failure honestly.
   */
  const previewToShow = createMemo(() => {
    const path = preview();
    const state = store.state;
    if (path === null || state.lockedAt !== null) {
      return null;
    }
    if (state.failure === "login" || state.failure === "reauthorize" || state.failure === "unconfigured") {
      return null;
    }
    return path;
  });

  /**
   * Closes the preview by removing the parameter.
   *
   * `replace`, not a new history entry: a preview the visitor has closed should not be a stop the back
   * button has to pass through again. An arrow step does the same (see `showPreview`).
   */
  function closePreview(): void {
    setSearchParams({ [PREVIEW_PARAM]: "" }, { replace: true });
  }

  /**
   * Moves the open preview to another file, in place.
   *
   * Replace rather than push, so stepping through forty images does not bury the folder under forty
   * history entries — the visitor backs out of the preview, not out of each arrow press.
   */
  function showPreview(path: string): void {
    setSearchParams({ [PREVIEW_PARAM]: path }, { replace: true });
  }

  /**
   * Leaving a locked subtree: up out of the directory that carries the password.
   *
   * `undefined` when the lock sits on the drive root itself — there is no ancestor to fall back to,
   * so the modal gets no exit button rather than one that goes nowhere.
   *
   * The path is encoded on the way out, like every other `navigate` here: `lockedAt` is a *display*
   * path, and an ancestor really called `50%` would otherwise put a bare `%` in the address bar — the
   * one spelling the router cannot read (see `canonicalPathname` in `index.tsx`).
   */
  function lockEscape(): (() => void) | undefined {
    const lockedAt = store.state.lockedAt;
    if (lockedAt === null) {
      return undefined;
    }
    const up = parentPath(lockedAt);
    return up === lockedAt ? undefined : () => navigate(encodeApiPath(up));
  }

  async function submitUnlock(password: string): Promise<void> {
    const lockedAt = store.state.lockedAt;
    if (lockedAt === null) {
      return;
    }
    // Rejects with the backend's ApiError; LockModal shows its message and stays open.
    // `lockedAt` is the display spelling; the server normalises it (see `postUnlock`).
    await store.unlock(lockedAt, password);
  }

  /**
   * What the main area shows, in priority order.
   *
   * A function rather than nested `Show`s because the five states are mutually exclusive and their
   * order is a decision: a failure outranks a lock (a 401 explains a locked-looking page better than
   * a password box that would also be refused), and a lock outranks the listing (there is none).
   * The stale-listing case is the one exception that is not exclusive — see `stale`.
   */
  function body(): JSX.Element {
    const state = store.state;
    if (state.failure === "login") {
      return (
        <div class={styles.state}>
          <p class={styles.stateTitle}>{state.error || "站点已关闭公开访问"}</p>
          {/*
           * A 401 here is not an expired session any more: it is `publicAccess: false` and no admin
           * session (spec §5.4), which is a normal configuration the owner chose. The only way past it is
           * an admin login, and there is no password to retype — hence /admin rather than /login.
           */}
          <p class={styles.stateBody}>站点已关闭公开访问，请让管理员登录。</p>
          <A class={styles.action} href="/admin">
            管理员登录
          </A>
        </div>
      );
    }
    if (state.failure === "reauthorize") {
      return (
        <div class={styles.state}>
          <p class={styles.stateTitle}>{state.error || "OneDrive 授权已失效"}</p>
          <p class={styles.stateBody}>微软那边的授权不再可用，只有你本人能重新授权；这不是站点故障。</p>
          <button class={styles.action} type="button" onClick={() => (location.href = AUTH_START_PATH)}>
            重新授权
          </button>
        </div>
      );
    }
    if (state.failure === "unconfigured") {
      /*
       * The instance is configured but no OneDrive token exists — `describeFailure`'s `unconfigured` kind,
       * i.e. `graph_error`'s `NotConfigured` arm (503 `unconfigured`). Spec §6.1 rule 4 asks for
       * 只读说明/浏览器空态 for a public visitor here, and the landing matrix sends them to this page rather
       * than to `/authorize` (step 4 only sends an *admin* there), so this arm is the whole of what a
       * stranger sees of an unauthorised instance.
       *
       * No 重试: nothing a visitor can do grants an OAuth token, and a retry button that always fails is
       * worse than naming the one person who can fix it. A Graph failure reaches the *generic* arm instead
       * — it shares no code with this one — which is what keeps a throttle retryable.
       */
      return (
        <div class={styles.state}>
          <p class={styles.stateTitle}>{state.error || "OneDrive 尚未授权"}</p>
          <p class={styles.stateBody}>
            管理员还没有连接 OneDrive，所以暂时没有文件可以浏览。连接需要管理员本人用微软账号授权。
          </p>
          <A class={styles.action} href="/admin">
            管理员登录
          </A>
        </div>
      );
    }
    if (state.failure === "generic") {
      return (
        <div class={styles.state}>
          <p class={styles.stateTitle}>{state.error || "读取失败"}</p>
          <p class={styles.stateBody}>这个目录没有读出来。可以重试，或回到上一层。</p>
          <div class={styles.actions}>
            <button class={styles.action} type="button" onClick={() => void store.reload()}>
              重试
            </button>
            <A class={styles.action} href={encodeApiPath(parentPath(state.path))}>
              上一层
            </A>
          </div>
        </div>
      );
    }
    if (state.lockedAt !== null) {
      // The modal covers this; the line behind it says why the page is otherwise blank.
      return <p class={styles.stateText}>此目录已加锁，请在浮层中输入口令。</p>;
    }
    if (state.loading && state.items.length === 0) {
      return <p class={styles.stateText}>加载中…</p>;
    }
    return <FileList items={state.items} dir={state.path} mode={mode()} onOpen={open} />;
  }

  return (
    <main class={styles.page}>
      <div class={styles.crumbs}>
        <Breadcrumb path={store.state.path} />
      </div>

      <div class={styles.toolbar}>
        <div class={styles.modes}>
          <button
            type="button"
            class={mode() === "grid" ? styles.modeActive : styles.mode}
            aria-pressed={mode() === "grid"}
            onClick={() => chooseMode("grid")}
          >
            网格
          </button>
          <button
            type="button"
            class={mode() === "list" ? styles.modeActive : styles.mode}
            aria-pressed={mode() === "list"}
            onClick={() => chooseMode("list")}
          >
            列表
          </button>
        </div>

        <div class={styles.sort}>
          <label class={styles.sortLabel} for="sortBy">
            排序
          </label>
          <select
            id="sortBy"
            class={styles.sortSelect}
            value={sort().by}
            onChange={(event) => chooseSort(event.currentTarget.value as SortBy)}
          >
            <For each={SORT_OPTIONS}>
              {(option) => <option value={option.value}>{option.label}</option>}
            </For>
          </select>
          <button
            type="button"
            class={styles.dir}
            title={sort().dir === "asc" ? "当前升序，点击改为降序" : "当前降序，点击改为升序"}
            onClick={toggleDir}
          >
            {sort().dir === "asc" ? "↑" : "↓"}
          </button>
        </div>
      </div>

      <Show when={store.state.truncated}>
        <p class={styles.banner} role="status">
          仅显示前 2000 项
        </p>
      </Show>

      {/*
       * The previous listing stays visible while a new one is in flight, dimmed: navigating back to a
       * folder you were just in should not blank the screen for a round trip. The store keeps the old
       * items for exactly this, and `body()` only shows the spinner when there is nothing to keep.
       */}
      <div classList={{ [styles.stale]: store.state.loading && store.state.items.length > 0 }}>
        {body()}
      </div>

      <Show when={store.state.lockedAt} keyed>
        {(lockedAt) => (
          <LockModal
            lockedAt={lockedAt}
            target={store.state.path}
            onUnlock={submitUnlock}
            onClose={lockEscape()}
          />
        )}
      </Show>

      {/*
       * The preview overlay, last so it sits over the listing — and over nothing else, because
       * `previewToShow` refuses to name a file while the lock modal or a gate state owns the page.
       */}
      <Show when={previewToShow()} keyed>
        {(path) => (
          <ViewerOverlay
            path={path}
            dir={store.state.path}
            items={store.state.items}
            adminAuthenticated={props.adminAuthenticated}
            onNavigate={showPreview}
            onClose={closePreview}
          />
        )}
      </Show>
    </main>
  );
}
