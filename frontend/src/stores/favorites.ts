/**
 * 收藏 (spec §6.8): the list the heart button and the 收藏 panel share.
 *
 * The state is a Solid store, but every decision that fills it is a plain function below —
 * `isFavorited`, `withFavorite`, `withoutFavorite`, `describeFavoritesFailure` — so the interesting
 * parts (what a toggle does to the order, which failure deserves which Chinese copy) are testable
 * without a DOM, in the same shape as `stores/browser.ts`.
 *
 * ### Why one store rather than a fetch per heart button
 *
 * The heart in the preview overlay and the rows of the 收藏 panel describe the same list, and they must
 * agree: unfavouriting from the panel has to empty the heart, and favouriting from the overlay has to
 * grow the panel. Two components each holding their own copy is how a UI ends up contradicting itself,
 * so the list is created once in `App.tsx` and handed down through `FavoritesContext`.
 *
 * ### The order
 *
 * The server returns newest first and, for an item already favourited, keeps the **original** `addedAt`
 * (idempotent add — `add_favorite` in `src/web/api.rs`). So re-adding cannot reorder the panel, and the
 * optimistic insert below has to respect the same rule: an item already in the list keeps its row and
 * its date rather than jumping to the top.
 */

import { createContext, untrack, useContext } from "solid-js";
import { createStore } from "solid-js/store";

import { addFavorite, listFavorites, removeFavorite } from "../api/state";
import { ApiError } from "../api/client";
import type { ItemSnapshot } from "../types";
import type { Favorite } from "../types";

/** What the panel renders, and what the heart button reads. */
export interface FavoritesState {
  /** Newest first, exactly as the server sent it. */
  items: Favorite[];
  /** A list request is in flight. */
  loading: boolean;
  /** Why the last load failed, in Chinese; `""` when it did not. */
  error: string;
  /** The list has been fetched at least once, so an empty list is a fact rather than a first frame. */
  loaded: boolean;
}

/** The store's whole state, spelled out once. */
export function initialFavoritesState(): FavoritesState {
  return { items: [], loading: false, error: "", loaded: false };
}

/** Whether `itemId` is in the list. Matched on the id, which is the only key the server knows. */
export function isFavorited(items: readonly Favorite[], itemId: string): boolean {
  return itemId !== "" && items.some((each) => each.itemId === itemId);
}

/**
 * What a heart button may claim: `unknown` until the list has been read, then filled or empty.
 *
 * `unknown` is not a courtesy. A fresh page load — a bookmarked `?preview=`, a refresh, a new tab — has an
 * empty list because nothing has fetched it yet, and a heart that renders ♡ there is asserting a negative
 * it does not know: the file may well be favourited, and the first click then re-adds what is already
 * saved. Until the answer arrives the control says 读取中 and refuses the click.
 */
export type HeartState = "unknown" | "saved" | "unsaved";

/** The three states above, from the two facts a button has: is the list known, and is the id in it. */
export function heartState(loaded: boolean, saved: boolean): HeartState {
  if (!loaded) {
    return "unknown";
  }
  return saved ? "saved" : "unsaved";
}

/**
 * The list after adding `snapshot`, newest first.
 *
 * Idempotent in the server's own shape: an item already present keeps its `addedAt` — so a re-add cannot
 * shuffle the panel — while its name and path are refreshed to what the listing says now.
 */
export function withFavorite(items: readonly Favorite[], snapshot: ItemSnapshot, addedAt: number): Favorite[] {
  if (snapshot.itemId === "") {
    // The same rule `isFavorited` applies: an empty id is not a saved row, and adding one would put a
    // blank line at the top of the panel that no click could ever remove.
    return [...items];
  }
  const existing = items.find((each) => each.itemId === snapshot.itemId);
  if (existing === undefined) {
    return [{ ...snapshot, addedAt }, ...items];
  }
  // The server refreshes the snapshot and keeps `addedAt` on a re-add; the optimistic row does the same,
  // so a click and the refetch that follows cannot disagree about what the row says.
  return items.map((each) => (each.itemId === snapshot.itemId ? { ...snapshot, addedAt: each.addedAt } : each));
}

/** The list after removing `itemId`; unchanged when it was not there, or when there was no id to match. */
export function withoutFavorite(items: readonly Favorite[], itemId: string): Favorite[] {
  if (itemId === "") {
    return [...items];
  }
  return items.filter((each) => each.itemId !== itemId);
}

/**
 * Why a favourites call failed, in the visitor's words.
 *
 * Branching is on `ApiError.code`, never on the message: the codes are the backend's contract and its
 * messages are Chinese prose that may be reworded. Two cases the UI can act on:
 *
 * - `unauthorized` (401): the site session is gone, and only a login fixes it.
 * - `not_found` (404): the item is gone from the drive. Spec §6.8 accepts that a snapshot outlives the
 *   file it described, so the copy says the file is missing rather than blaming the network.
 *
 * Anything else keeps the backend's own message when it has one.
 */
export function describeFavoritesFailure(reason: unknown): string {
  if (reason instanceof ApiError) {
    if (reason.code === "unauthorized") {
      return "登录已过期，重新登录后可查看收藏。";
    }
    if (reason.code === "not_found") {
      return "这个文件已经不在网盘里了。";
    }
    return reason.message === "" ? "收藏读取失败，请稍后重试" : reason.message;
  }
  return "收藏读取失败，请稍后重试";
}

/** What a view may do to the store. */
export interface FavoritesStore {
  /** Reactive state; read fields, never write them from a component. */
  state: FavoritesState;
  /** Fetches the list. Called when the panel opens, not on every page load. */
  refresh: () => Promise<void>;
  /**
   * Fetches the list if nothing has fetched it yet, and shares one in-flight request between callers.
   *
   * The heart in a preview needs the list before it can render an answer, and on a fresh page load there
   * is no panel to have fetched it. `refresh` is the panel's "always ask again"; this is the caller's
   * "make sure I am not guessing", and costs nothing once the list is known.
   */
  ensureLoaded: () => Promise<void>;
  /** Whether the heart should be filled for `itemId`. */
  has: (itemId: string) => boolean;
  /**
   * Adds or removes `snapshot`, whichever the list does not already say.
   *
   * Optimistic: the list changes in the same tick as the click, then the write goes out. A failure
   * rolls the row back and leaves the reason in `error` — a heart that silently refused to fill is
   * worse than one that says 登录已过期.
   */
  toggle: (snapshot: ItemSnapshot) => Promise<void>;
}

/**
 * Creates the favourites store. One per app, created in `App.tsx` while a reactive root exists, and
 * shared through `FavoritesContext`.
 *
 * Requests are numbered so the newest wins, for the same reason `createBrowserStore` numbers its own:
 * a visitor who opens and closes the panel twice must end up with the answer to the last request.
 */
export function createFavoritesStore(): FavoritesStore {
  const [state, setState] = createStore<FavoritesState>(initialFavoritesState());
  let requestSeq = 0;
  /** The `ensureLoaded` request in flight, so two hearts mounted in one pass fetch once. */
  let pending: Promise<void> | null = null;

  async function refresh(): Promise<void> {
    const seq = ++requestSeq;
    setState({ loading: true });
    try {
      const items = await listFavorites();
      if (seq !== requestSeq) {
        return;
      }
      setState({ items, loading: false, error: "", loaded: true });
    } catch (reason: unknown) {
      if (seq !== requestSeq) {
        return;
      }
      // `loaded` is deliberately left alone: it means "at least one read succeeded", and a later failure
      // does not take that back — the rows already on screen are still the best answer there is, and a
      // heart that flipped to "unknown" after a request had *finished* would sit disabled forever. A first
      // failure therefore leaves it false, which is the case that matters: the next preview asks again
      // rather than inheriting a permanent silence.
      setState({ loading: false, error: describeFavoritesFailure(reason) });
    }
  }

  function ensureLoaded(): Promise<void> {
    // `untrack` because callers reach this from an effect: subscribing to `loaded` here would re-run the
    // caller the moment the list arrives, for a read that only wants to know whether to ask.
    if (untrack(() => state.loaded)) {
      return Promise.resolve();
    }
    if (pending !== null) {
      return pending;
    }
    // Cleared in `finally`, not in `then`: `refresh` swallows its own failures today, but if it ever
    // rejected, a `.then`-only reset would leave the *rejected* promise cached and handed to every later
    // caller forever — an unhandled rejection and a permanently silent heart. The two functions must not
    // have to know each other's error contract for this to be safe.
    pending = refresh().finally(() => {
      pending = null;
    });
    return pending;
  }

  async function toggle(snapshot: ItemSnapshot): Promise<void> {
    if (snapshot.itemId === "") {
      // Nothing to key a write on; the backend would answer 400 and the visitor would see nothing happen.
      setState({ error: "这个文件还不能收藏。" });
      return;
    }
    const adding = !isFavorited(state.items, snapshot.itemId);
    const before = state.items;
    setState({
      items: adding ? withFavorite(before, snapshot, Date.now()) : withoutFavorite(before, snapshot.itemId),
      error: "",
    });
    try {
      if (adding) {
        await addFavorite(snapshot);
      } else {
        await removeFavorite(snapshot.itemId);
      }
    } catch (reason: unknown) {
      // The rollback covers the *write* only. Once it has landed, the server has the row, and nothing that
      // happens afterwards may put the list back: a refetch that fails would otherwise empty a heart the
      // database says is filled, and the visitor would be one click away from a contradiction.
      setState({ items: before, error: describeFavoritesFailure(reason) });
      return;
    }
    // The server's own order and `addedAt` values win over the optimistic guess. `refresh` swallows its
    // own failures into `error`, so a bad GET here costs a stale panel row, never the click that worked.
    await refresh();
  }

  return {
    state,
    refresh,
    ensureLoaded,
    has: (itemId: string) => isFavorited(state.items, itemId),
    toggle,
  };
}

/**
 * How a component reaches the store.
 *
 * Undefined rather than a default store: a panel rendered outside `App` is a wiring bug, and `useFavorites`
 * says so in one place instead of silently giving every stray component a private, empty list.
 */
export const FavoritesContext = createContext<FavoritesStore>();

/** The store, or a thrown error naming the missing provider. */
export function useFavorites(): FavoritesStore {
  const store = useContext(FavoritesContext);
  if (!store) {
    throw new Error("收藏状态未提供：组件必须渲染在 App 的 FavoritesContext 内。");
  }
  return store;
}
