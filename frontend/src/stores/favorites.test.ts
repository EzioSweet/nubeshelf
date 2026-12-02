import { describe, expect, it } from "vitest";

import {
  describeFavoritesFailure,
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
