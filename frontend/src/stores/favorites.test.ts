import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import {
  createFavoritesStore,
  describeFavoritesFailure,
  heartState,
  initialFavoritesState,
  isFavorited,
  withFavorite,
  withoutFavorite,
} from "./favorites";
import { ApiError } from "../api/client";
import type { ItemSnapshot } from "../types";
import type { Favorite } from "../types";

function favorite(itemId: string, addedAt: number, overrides: Partial<Favorite> = {}): Favorite {
  return { itemId, name: `${itemId}.mp4`, path: `/${itemId}.mp4`, kind: "video", addedAt, ...overrides };
}

function snapshot(itemId: string): ItemSnapshot {
  return { itemId, name: `${itemId}.mp4`, path: `/${itemId}.mp4`, kind: "video" };
}

describe("initialFavoritesState", () => {
  it("starts empty, unloaded and not loading", () => {
    expect(initialFavoritesState()).toEqual({ items: [], loading: false, error: "", loaded: false });
  });
});

describe("isFavorited", () => {
  const items = [favorite("a", 1), favorite("b", 2)];

  it("finds an id in the list", () => {
    expect(isFavorited(items, "a")).toBe(true);
    expect(isFavorited(items, "b")).toBe(true);
  });

  it("does not find an id that is not there", () => {
    expect(isFavorited(items, "c")).toBe(false);
    expect(isFavorited([], "a")).toBe(false);
  });

  it("never matches an empty id", () => {
    // The backend answers 400 for an empty itemId, and a `""` in both places would read as "saved".
    expect(isFavorited([favorite("", 1)], "")).toBe(false);
  });

  it("matches on the id rather than the path", () => {
    // Spec §6.8: the id is the key. A renamed file keeps its favourite under the same id.
    expect(isFavorited([favorite("a", 1, { path: "/old.mp4" })], "a")).toBe(true);
  });
});

describe("withFavorite", () => {
  it("puts a new item at the top", () => {
    const items = [favorite("a", 1)];
    const next = withFavorite(items, snapshot("b"), 5);
    expect(next.map((each) => each.itemId)).toEqual(["b", "a"]);
    expect(next[0]!.addedAt).toBe(5);
  });

  it("keeps the original addedAt when the item is already there", () => {
    // The server is idempotent the same way (`add_favorite` keeps `addedAt`), which is what stops the
    // panel reordering itself every time someone re-clicks a heart.
    const items = [favorite("a", 1), favorite("b", 2)];
    const next = withFavorite(items, snapshot("a"), 99);
    expect(next.map((each) => each.addedAt)).toEqual([1, 2]);
  });

  it("refreshes the snapshot of an item already favourited", () => {
    // The name and path are display data; a re-add is the moment the UI last saw the real listing, so
    // the row should say what the listing says now.
    const items = [favorite("a", 1, { name: "old.mp4" })];
    const next = withFavorite(items, { ...snapshot("a"), name: "new.mp4" }, 99);
    expect(next[0]!.name).toBe("new.mp4");
  });

  it("does not mutate the list it was given", () => {
    const items = [favorite("a", 1)];
    withFavorite(items, snapshot("b"), 2);
    expect(items).toHaveLength(1);
  });

  it("refuses an item with no id", () => {
    // `isFavorited` never matches "", so a row with one could never be unticked — the panel would grow
    // a line no click can remove.
    const items = [favorite("a", 1)];
    expect(withFavorite(items, snapshot(""), 9)).toEqual(items);
  });
});

describe("withoutFavorite", () => {
  it("removes the row with that id", () => {
    const items = [favorite("a", 1), favorite("b", 2)];
    expect(withoutFavorite(items, "a").map((each) => each.itemId)).toEqual(["b"]);
  });

  it("leaves the list alone when the id was not there", () => {
    const items = [favorite("a", 1)];
    expect(withoutFavorite(items, "zz")).toEqual(items);
  });

  it("never removes a row for an empty id", () => {
    // An empty id is not a saved row (see `withFavorite`), so it must not match one either.
    const items = [favorite("a", 2)];
    expect(withoutFavorite(items, "")).toEqual(items);
  });
});

/**
 * The store, driven through a stubbed `fetch` exactly as `stores/browser.test.ts` drives its own.
 *
 * The answers are keyed by `method url` rather than by call order, because a toggle is a write followed
 * by a read and a test has to be able to make *one* of those two fail. `route` is reassigned per test,
 * so the stub itself is installed once for the whole suite.
 */
let route: (method: string, url: string) => { status: number; body?: unknown } = () => ({ status: 200, body: [] });

const ok = { status: 200, body: { ok: true } };

beforeEach(() => {
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const method = String(init?.method ?? "GET");
    const answer = route(method, String(input));
    return new Response(answer.body === undefined ? null : JSON.stringify(answer.body), {
      status: answer.status,
      headers: { "content-type": "application/json" },
    });
  }));
});

afterEach(() => {
  vi.unstubAllGlobals();
});

/**
 * The favourites list every route below answers with, unless a test says otherwise.
 */
function favorited(items: Favorite[]): void {
  route = (method, url) => {
    if (method === "GET" && url.startsWith("/api/favorites")) {
      return { status: 200, body: items };
    }
    return ok;
  };
}

describe("createFavoritesStore — ensureLoaded", () => {
  it("fetches once, and never again for a second call", async () => {
    favorited([favorite("a", 1)]);
    const store = createFavoritesStore();
    expect(store.state.loaded).toBe(false);
    expect(store.has("a")).toBe(false);

    await store.ensureLoaded();
    expect(store.state.loaded).toBe(true);
    expect(store.has("a")).toBe(true);

    await store.ensureLoaded();
    // The heart in a preview asks on every file opened; a refetch per preview would be a request per
    // click for a list the panel already keeps current.
    expect(fetch).toHaveBeenCalledTimes(1);
  });

  it("does not start a second request while one is in flight", async () => {
    favorited([favorite("a", 1)]);
    const store = createFavoritesStore();
    await Promise.all([store.ensureLoaded(), store.ensureLoaded()]);
    expect(fetch).toHaveBeenCalledTimes(1);
  });

  it("does not mark a failed load as loaded, so the next preview tries again", async () => {
    favorited([favorite("a", 1)]);
    vi.mocked(fetch).mockResolvedValueOnce(
      new Response(JSON.stringify({ error: { code: "unauthorized", message: "请先登录" } }), {
        status: 401,
        headers: { "content-type": "application/json" },
      }),
    );
    const store = createFavoritesStore();
    await store.ensureLoaded();
    // A heart that cannot know the answer must stay indeterminate rather than claim "not saved".
    expect(store.state.loaded).toBe(false);
    expect(store.state.error).toBe("登录已过期，重新登录后可查看收藏。");
    // The next preview gets a real answer rather than a permanent silence.
    await store.ensureLoaded();
    expect(store.state.loaded).toBe(true);
  });
});

describe("createFavoritesStore — toggle", () => {
  it("keeps the optimistic row when the write landed but the refetch failed", async () => {
    // The rollback must cover the write, not the bookkeeping that follows it: a POST that returned 200
    // has the row on the server, and a failing GET afterwards must not empty a heart the database says
    // is filled.
    route = (method, url) => {
      if (method === "GET" && url.startsWith("/api/favorites")) {
        return { status: 502, body: { error: { code: "upstream", message: "上游请求失败" } } };
      }
      return ok;
    };

    const store = createFavoritesStore();
    await store.toggle(snapshot("a"));

    expect(store.state.items.map((each) => each.itemId)).toEqual(["a"]);
    expect(store.has("a")).toBe(true);
  });

  it("rolls back when the write itself fails", async () => {
    route = (method, url) => {
      if (method === "POST" && url.startsWith("/api/favorites")) {
        return { status: 401, body: { error: { code: "unauthorized", message: "请先登录" } } };
      }
      return ok;
    };

    const store = createFavoritesStore();
    await store.toggle(snapshot("a"));

    expect(store.state.items).toEqual([]);
    expect(store.state.error).toBe("登录已过期，重新登录后可查看收藏。");
  });

  it("refetches after a successful write, so the server's order wins", async () => {
    favorited([favorite("b", 9), favorite("a", 1)]);
    const store = createFavoritesStore();
    await store.toggle(snapshot("a"));
    expect(store.state.items.map((each) => each.itemId)).toEqual(["b", "a"]);
    expect(store.state.loaded).toBe(true);
  });
});

describe("heartState", () => {
  it("refuses to answer before the list has been read", () => {
    // The Critical case: a fresh page load has an empty list because nothing fetched it, and ♡ there is a
    // claim about a file the server may well have saved.
    expect(heartState(false, false)).toBe("unknown");
    expect(heartState(false, true)).toBe("unknown");
  });

  it("answers once the list is known", () => {
    expect(heartState(true, true)).toBe("saved");
    expect(heartState(true, false)).toBe("unsaved");
  });
});

/**
 * The wiring a unit test cannot execute, pinned the way `index.test.ts` pins the splat boundary: by
 * reading the source that has to say it. Each assertion is narrow on purpose — it fails if the line it
 * names disappears, and nothing more.
 */
describe("the heart is fed before it renders", () => {
  /** Read and strip a sibling's source, so a mention in prose cannot satisfy an assertion about code. */
  const read = (url: URL): string =>
    readFileSync(fileURLToPath(url), "utf8")
      .replace(/\/\*[\s\S]*?\*\//g, "")
      // `^\s*//`, matching `copyRules.test.ts`, `index.test.ts` and `playerOptions.test.ts`: the three
      // files read here carry indented `//` lines, and a bare `^//` left them standing as "code" (M9).
      .replace(/^\s*\/\/.*$/gm, "");

  const overlay = read(new URL("../components/viewer/ViewerOverlay.tsx", import.meta.url));
  const button = read(new URL("../components/FavoriteButton.tsx", import.meta.url));
  const favorites = read(new URL("./favorites.ts", import.meta.url));

  it("the overlay asks the store for the list once it can name the file", () => {
    expect(overlay).toMatch(/favorites\.ensureLoaded\(\)/);
    // …and only for a file it can name, since an id-less deep link has nothing to look up.
    expect(overlay).toMatch(/favoriteTarget\(\)\.itemId !== ""/);
  });

  it("the button will not assert a state it does not have", () => {
    // Two of the three places the third state has to reach, each pinned on its own because each is a
    // different lie: the control must refuse the click, and `aria-pressed` must be dropped rather than set
    // false — a `false` there is the same false negative as a ♡. (The glyph and the label are below.)
    // An earlier version of this test asserted only that the string `heart() === "unknown"` appeared
    // somewhere in the file, which deleting any one of these uses left green.
    expect(button).toMatch(/disabled=\{[^}]*heart\(\) === "unknown"\}/);
    expect(button).toMatch(/aria-pressed=\{heart\(\) === "unknown" \? undefined/);
  });

  it("the unknown state reads as 读取中, not as an empty heart", () => {
    // The visible half of the same claim: the copy says the answer is on its way, and the glyph is `…`
    // rather than the ♡ that would repeat the false negative.
    expect(button).toMatch(/if \(state === "unknown"\) \{\s*return "收藏状态读取中";/);
    expect(button).toMatch(/heart\(\) === "unsaved" \? "♡" : "…"/);
  });

  it("a click while the state is unknown writes nothing", () => {
    // The other half of the Critical: even if a click reached the handler, toggling on an unknown state
    // re-adds a row the server may already hold, and the visitor is left unable to unfavourite.
    expect(button).toMatch(/if \(busy\(\) \|\| props\.snapshot\.itemId === "" \|\| heart\(\) === "unknown"\) \{/);
  });

  it("releases the shared load request whatever the outcome", () => {
    // `refresh` swallows its own failures today, so a `.then` would behave identically — which is the
    // whole problem: the safety would live in another function's error contract. If `refresh` ever
    // propagates, a `.then`-only reset caches the rejected promise and hands it to every later caller.
    expect(favorites).toMatch(/pending = refresh\(\)\.finally\(\(\) => \{\s*pending = null;/);
  });
});

describe("describeFavoritesFailure", () => {
  it("says re-login for a dead session, whatever the server's wording", () => {
    // The message is deliberately different from the copy asserted: branching is on the code.
    expect(describeFavoritesFailure(new ApiError("unauthorized", "请先登录", 401))).toBe(
      "登录已过期，重新登录后可查看收藏。",
    );
  });

  it("says the file is gone for a 404, which is a fact about the file", () => {
    expect(describeFavoritesFailure(new ApiError("not_found", "该文件不存在", 404))).toBe(
      "这个文件已经不在网盘里了。",
    );
  });

  it("keeps the backend's own message for anything else that has one", () => {
    expect(describeFavoritesFailure(new ApiError("upstream", "Graph 返回失败", 502))).toBe("Graph 返回失败");
  });

  it("falls back to Chinese copy when there is nothing to keep", () => {
    expect(describeFavoritesFailure(new ApiError("internal", "", 500))).toBe("收藏读取失败，请稍后重试");
    expect(describeFavoritesFailure(new Error("boom"))).toBe("收藏读取失败，请稍后重试");
  });
});
