/**
 * The browser store: what directory is on screen, and how it got there.
 *
 * The state is a Solid store, but every decision that fills it is a plain function below —
 * `listState`, `failureState`, `describeFailure` — so the interesting parts (what a locked response
 * means, which failure deserves which Chinese copy) are testable without a DOM or a router.
 *
 * One invariant worth stating because three components depend on it: `path` is always the directory
 * the visitor asked for, even when the answer was "locked" or an error. The breadcrumb, the modal's
 * title and the retry button all read it, and none of them has to know which of the three happened.
 */

import { createStore } from "solid-js/store";

import { listPath, postUnlock } from "../api/browser";
import { ApiError } from "../api/client";
import { sortItems, type SortBy, type SortDir } from "../lib/sort";
import { normalizeDrivePath, spellLike } from "../lib/path";
import type { Item, ListResponse } from "../types";

/** The whole state the browser view renders. */
export interface BrowserState {
  /** The directory on screen — the one that was asked for, whatever the answer was. */
  path: string;
  /** The listing, already sorted. Empty while locked, loading, or failed. */
  items: Item[];
  /** The server hit its 2000-item cap, so the listing is a prefix of the directory. */
  truncated: boolean;
  /** A listing request is in flight. */
  loading: boolean;
  /** Why the last load failed, in Chinese; `""` when it did not. */
  error: string;
  /**
   * Which kind of failure `error` describes, so the view can offer the right way out.
   * `null` when there is no failure.
   */
  failure: FailureKind | null;
  /** The ancestor directory that wants a password, or `null` when nothing is waiting to be unlocked. */
  lockedAt: string | null;
}

/** How a load failed, in the four ways the UI can do anything about. */
export type FailureKind = "login" | "reauthorize" | "unconfigured" | "generic";

/** The initial state: nothing loaded, nothing asked for yet. */
export function initialBrowserState(): BrowserState {
  return {
    path: "/",
    items: [],
    truncated: false,
    loading: false,
    error: "",
    failure: null,
    lockedAt: null,
  };
}

/**
 * The store shape after a successful listing.
 *
 * `locked` is the branch that matters: the backend answers **200** with `locked: true`, an empty
 * `items` and a `lockedAt` naming the ancestor that carries the `.password` — so the lock flow reads
 * it from the body, never from an error. Setting `lockedAt` is what opens the modal; a normal listing
 * clears it, which is also what closes it after a successful unlock.
 *
 * The path shown is the one the visitor navigated, **not** the one the server echoes: `normalize_path`
 * lowercases and NFC-normalises, so `/相册/Photos` comes back as `/相册/photos` and the breadcrumb would
 * contradict the card the visitor just clicked. The requested path is what a folder click built out of
 * the listing's own `name`, so it is the only spelling here that carries the real case.
 */
export function listState(
  response: ListResponse,
  requested: string,
  by: SortBy = "name",
  dir: SortDir = "asc",
): BrowserState {
  return {
    ...initialBrowserState(),
    path: normalizeDrivePath(requested),
    items: sortItems(response.items, by, dir),
    truncated: response.truncated,
    // CROSS-LAYER: this is the *display* spelling (`/MyPhotos` for a server echo of `/myphotos`), and
    // it is what the view posts back to `/api/unlock`. Safe only because the backend re-normalises —
    // `normalize_path` in `src/web/api.rs` lowercases + NFC-folds it back to the path it came from.
    // Anywhere else a display path is sent, check that endpoint normalises too (restated in api/browser).
    lockedAt: response.locked && response.lockedAt !== null ? spellLike(requested, response.lockedAt) : null,
  };
}

/**
 * Why a load failed, and what to say about it.
 *
 * Branching is on `ApiError.code`, never on the message: the codes are the backend's contract, and
 * its messages are already Chinese prose that may be reworded. The four cases the UI can act on:
 *
 * - `unauthorized` (401): the site session is gone — the visitor must log in again.
 * - `reauthorize` (500): the OneDrive refresh token died. This is *not* a server bug and not a login
 *   problem; only the visitor can renew it, so the copy says so and the view links to the sign-in.
 * - `unconfigured` (503): no OneDrive authorization has been stored yet (`graph_error`'s
 *   `NotConfigured` arm in api.rs). Only the admin can fix it — no visitor gesture grants an OAuth
 *   token — so this is its own kind rather than "retry".
 * - anything else: a network failure, a 502 from Graph, a 404 for a deleted folder — say what happened
 *   and offer a retry, and never pretend the directory is empty.
 *
 * The `unconfigured` branch keys on the backend's own code, never on a status: `upstream` is the code
 * for *every* 5xx — `graph_error`'s `Upstream(detail)` covers Graph throttling and Graph 5xx, and
 * `CODE_BY_STATUS` derives it for a proxy's non-JSON 502/503 — and `send` in `api/client.ts` raises it
 * with status 0 for a request that never reached the server. All three are worth a retry, so reading a
 * non-zero status as "no drive connected" told a visitor with a throttled drive that nobody had
 * connected OneDrive, and offered only `/admin` for a failure a second attempt would have fixed.
 */
export function describeFailure(reason: unknown): { kind: FailureKind; message: string } {
  if (reason instanceof ApiError) {
    if (reason.code === "unauthorized") {
      return { kind: "login", message: reason.message === "" ? "请先登录" : reason.message };
    }
    if (reason.code === "reauthorize") {
      return {
        kind: "reauthorize",
        message: reason.message === "" ? "OneDrive 授权已失效，请重新授权" : reason.message,
      };
    }
    if (reason.code === "unconfigured") {
      return {
        kind: "unconfigured",
        message: reason.message === "" ? "OneDrive 尚未授权" : reason.message,
      };
    }
    return { kind: "generic", message: reason.message === "" ? "网络请求失败，请稍后重试" : reason.message };
  }
  return { kind: "generic", message: "网络请求失败，请稍后重试" };
}

/** The store shape after a failed listing: the path survives, the listing does not. */
export function failureState(requested: string, failure: { kind: FailureKind; message: string }): BrowserState {
  return {
    ...initialBrowserState(),
    path: normalizeDrivePath(requested),
    error: failure.message,
    failure: failure.kind,
  };
}

/** What a view may do to the store. */
export interface BrowserStore {
  /** Reactive state; read fields, never write them from a component. */
  state: BrowserState;
  /** Lists `path`, replacing the state with whatever the server said. */
  load: (path: string) => Promise<void>;
  /** Re-lists the directory currently on screen. */
  reload: () => Promise<void>;
  /**
   * Submits a password for `lockedAt`.
   *
   * On success the lock is cleared and the *original* path is listed again — the visitor asked for
   * `/a/b`, and `/a` unlocking is only the means. Resolves with the directory the server unlocked.
   */
  unlock: (lockedAt: string, password: string) => Promise<string>;
  /** Changes the sort; re-sorts what is already loaded rather than refetching. */
  setSort: (by: SortBy, dir: SortDir) => void;
}

/**
 * Creates a store bound to one browser view.
 *
 * Requests are numbered so the newest wins: a visitor who clicks three folders in a row must end up
 * looking at the last one, not at whichever reply arrived first.
 */
export function createBrowserStore(): BrowserStore {
  const [state, setState] = createStore<BrowserState>(initialBrowserState());
  let requestSeq = 0;
  // The sort lives here rather than in `state`: it is the view's control, and keeping it out of the
  // listing state means a re-sort cannot be mistaken for new data (and the store shape stays the one
  // the brief names). It is plain closure state because nothing renders it reactively — the dropdown
  // owns its own signal and calls `setSort` with the pair it is showing.
  let sortBy: SortBy = "name";
  let sortDir: SortDir = "asc";

  async function load(path: string): Promise<void> {
    const target = normalizeDrivePath(path);
    const seq = ++requestSeq;
    // `loading` is set on the current state rather than a fresh one: the old listing stays visible
    // while the new one is in flight, which is what makes navigating back to a visited folder feel instant.
    setState({ loading: true });
    try {
      const response = await listPath(target);
      if (seq !== requestSeq) {
        return;
      }
      setState({ ...listState(response, target, sortBy, sortDir), loading: false });
    } catch (reason: unknown) {
      if (seq !== requestSeq) {
        return;
      }
      setState({ ...failureState(target, describeFailure(reason)), loading: false });
    }
  }

  async function unlock(lockedAt: string, password: string): Promise<string> {
    const { path } = await postUnlock(lockedAt, password);
    // The directory the visitor was trying to reach, read before the reload rewrites the state.
    const target = state.path;
    // The lock is gone the moment the server says so, so the prompt closes before the reload — and if
    // the reload then fails for another reason, that failure is what the visitor should see.
    setState({ lockedAt: null });
    await load(target);
    // The server answers with the directory it resolved, normalised; the visitor's own path spells it
    // the way the drive does, which is what a caller would want to show.
    return spellLike(target, path === "" ? lockedAt : path);
  }

  function setSort(by: SortBy, dir: SortDir): void {
    sortBy = by;
    sortDir = dir;
    setState({ items: sortItems(state.items, by, dir) });
  }

  return {
    state,
    load,
    reload: () => load(state.path),
    unlock,
    setSort,
  };
}
