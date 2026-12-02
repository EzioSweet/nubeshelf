/**
 * 最近访问 (spec §6.8): the client-side window that keeps the list honest, and the list itself.
 *
 * The transport is `api/state.ts`; what lives here is the *rule*. The server upserts on the item id and
 * trims to the 200 newest, so a revisit moves one entry rather than growing a list — but it cannot see a
 * session. Someone who opens the same video four times in two minutes has not visited it four times, and
 * four `POST /api/recent` calls for one click would be four round trips saying the same thing. So the
 * dedup lives in a module-level `Map`: module-level because it has to outlive a component — the overlay is
 * destroyed and rebuilt on every preview, and a per-instance map would forget the window the moment the
 * preview closed.
 *
 * The window is five minutes. Long enough that arrow-stepping through a folder of images and coming back
 * does not spam the list; short enough that a genuine second viewing an hour later is a visit.
 */

import { createStore } from "solid-js/store";

import { addRecent, listRecent } from "../api/state";
import { ApiError } from "../api/client";
import type { ItemSnapshot } from "../types";
import type { Recent } from "../types";

/** How long one opening suppresses another for the same item. */
export const RECENT_DEDUP_MS = 5 * 60 * 1000;

/** `itemId` → the last time an opening of it was recorded, in epoch milliseconds. */
const lastTouch = new Map<string, number>();

/**
 * Whether this opening should be recorded, given the last one.
 *
 * Pure, with the clock passed in, because "was that five minutes ago?" is the whole feature and a test
 * that read the real clock could pass on Monday and fail on Tuesday.
 *
 * The comparison is `>=`, so an opening at exactly five minutes counts: the boundary is where the window
 * stops being a re-watch. A timestamp *ahead* of `now` counts too — a clock that jumped backwards (an NTP
 * correction, a laptop resumed from sleep) must not silence the panel forever, and the honest reading of
 * "the future" is "long enough ago".
 */
export function shouldTouchRecent(seen: Record<string, number>, itemId: string, now: number): boolean {
  const previous = seen[itemId];
  if (previous === undefined) {
    return true;
  }
  // `now - previous` is negative for a timestamp ahead of now, which would otherwise sit "inside the
  // window" forever — so the future counts as expired rather than as just happened.
  return now - previous >= RECENT_DEDUP_MS || previous > now;
}

/** The same rule against the module's own map, which is what the callers use. */
function claim(itemId: string, now: number): boolean {
  if (!shouldTouchRecent(Object.fromEntries(lastTouch), itemId, now)) {
    return false;
  }
  lastTouch.set(itemId, now);
  return true;
}

/**
 * `POST /api/recent` — records that this item was opened, unless it was opened just now.
 *
 * `clock` is injectable for the same reason `shouldTouchRecent`'s argument is: the window is a behaviour
 * to test, not a constant to hope about.
 *
 * A failure is not the visitor's problem in this moment. They are watching a file; a 401 or a 502 is worth
 * a line in the console and nothing more, and the next opening tries again. The claim is released on
 * failure, so a write that never landed is not suppressed for five minutes on the strength of having been
 * attempted.
 */
export function touchRecent(snapshot: ItemSnapshot, clock: () => number = Date.now): Promise<void> {
  if (snapshot.itemId === "" || !claim(snapshot.itemId, clock())) {
    return Promise.resolve();
  }
  return addRecent(snapshot)
    .then(() => undefined)
    .catch((reason: unknown) => {
      lastTouch.delete(snapshot.itemId);
      const message = recentFailureMessage(reason);
      if (message !== null) {
        console.warn("[recent]", message);
      }
    });
}

/**
 * What a failed recent *write* means, or `null` for "say nothing".
 *
 * Branching is on `ApiError.code`, never on the message: the codes are the backend's contract and its
 * messages are Chinese prose that may be reworded. Only a dead site session is worth surfacing — a 404 for
 * a file deleted since it was opened is a fact about the file, not a problem with the visit.
 */
export function recentFailureMessage(reason: unknown): string | null {
  return reason instanceof ApiError && reason.code === "unauthorized" ? "登录已过期，最近访问未记录。" : null;
}

/** Clears the dedup window. Exported for tests only — production code never needs to forget. */
export function __resetRecentDedup(): void {
  lastTouch.clear();
}

/** What the 最近访问 panel renders. */
export interface RecentState {
  /** Newest first, as the server sent it (trimmed to the 200 newest). */
  items: Recent[];
  /** A list request is in flight. */
  loading: boolean;
  /** Why the last load failed, in Chinese; `""` when it did not. */
  error: string;
  /** The list has been fetched at least once, so an empty list is a fact rather than a first frame. */
  loaded: boolean;
}

/** The state before anyone asked. */
export function initialRecentState(): RecentState {
  return { items: [], loading: false, error: "", loaded: false };
}

/**
 * Why a recent read failed, in the visitor's words.
 *
 * Same shape as `describeFavoritesFailure`: branch on the code, keep the backend's own message when it has
 * one and it is not one of the two the UI can say better.
 */
export function describeRecentFailure(reason: unknown): string {
  if (reason instanceof ApiError) {
    if (reason.code === "unauthorized") {
      return "登录已过期，重新登录后可查看最近访问。";
    }
    return reason.message === "" ? "最近访问读取失败，请稍后重试" : reason.message;
  }
  return "最近访问读取失败，请稍后重试";
}

/** What a panel may do to the recent list. */
export interface RecentStore {
  /** Reactive state; read fields, never write them from a component. */
  state: RecentState;
  /** Fetches the list. Called every time the panel opens — "what did I just look at" is never cacheable. */
  refresh: () => Promise<void>;
}

/**
 * Creates the recent-visits store.
 *
 * Local to the panel rather than shared through a context, and that is the honest shape: the favourites
 * list is shared because a heart button elsewhere has to agree with the panel, and there is no heart for
 * "recent" — nothing outside this list reads it. Requests are numbered so a fast double-open cannot let an
 * older answer overwrite a newer one.
 */
export function createRecentStore(): RecentStore {
  const [state, setState] = createStore<RecentState>(initialRecentState());
  let requestSeq = 0;

  async function refresh(): Promise<void> {
    const seq = ++requestSeq;
    setState({ loading: true });
    try {
      const items = await listRecent();
      if (seq !== requestSeq) {
        return;
      }
      setState({ items, loading: false, error: "", loaded: true });
    } catch (reason: unknown) {
      if (seq !== requestSeq) {
        return;
      }
      setState({ loading: false, error: describeRecentFailure(reason), loaded: true });
    }
  }

  return { state, refresh };
}
