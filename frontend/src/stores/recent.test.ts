import { describe, expect, it, vi } from "vitest";

import { RECENT_DEDUP_MS, shouldTouchRecent } from "./recent";
import { ApiError } from "../api/client";

describe("shouldTouchRecent", () => {
  /** A fixed clock: the boundary is five minutes, and a test that read the real one could drift. */
  const now = 1_700_000_000_000;

  it("records the first opening of an item", () => {
    expect(shouldTouchRecent({}, "a", now)).toBe(true);
  });

  it("skips the same item opened again inside the window", () => {
    // 4:59 — one second short of the window, so the click is a re-watch, not a new visit.
    expect(shouldTouchRecent({ a: now - 299_000 }, "a", now)).toBe(false);
  });

  it("records the same item again at exactly five minutes", () => {
    // The boundary is inclusive: `now - last >= window` means a visit five minutes later counts, which
    // is what keeps a long viewing session moving the entry to the top of 最近访问.
    expect(shouldTouchRecent({ a: now - RECENT_DEDUP_MS }, "a", now)).toBe(true);
  });

  it("records the same item again past five minutes", () => {
    // 5:01
    expect(shouldTouchRecent({ a: now - 301_000 }, "a", now)).toBe(true);
  });

  it("tracks items separately", () => {
    // Two files opened a second apart are two visits; only the *same* item is deduplicated.
    expect(shouldTouchRecent({ a: now - 1_000 }, "b", now)).toBe(true);
  });

  it("ignores a timestamp in the future", () => {
    // A clock that jumps backwards (an NTP correction, a laptop waking) must not silence the panel
    // forever, so a saved time ahead of now is treated as expired rather than as "just opened".
    expect(shouldTouchRecent({ a: now + 60_000 }, "a", now)).toBe(true);
  });

  it("is a five-minute window", () => {
    expect(RECENT_DEDUP_MS).toBe(300_000);
  });
});

describe("recentFailureMessage", () => {
  it("says something only for the code the visitor can act on", async () => {
    const { recentFailureMessage } = await import("./recent");
    // A dead site session is worth saying; a 404 for a deleted file is a fact about the file, not a
    // problem with the visit, so it stays silent. Branching is on the code, not the message.
    expect(recentFailureMessage(new ApiError("unauthorized", "请先登录", 401))).toBe("登录已过期，最近访问未记录。");
    expect(recentFailureMessage(new ApiError("not_found", "该文件不存在", 404))).toBeNull();
    expect(recentFailureMessage(new ApiError("internal", "", 500))).toBeNull();
    expect(recentFailureMessage(new Error("boom"))).toBeNull();
  });
});

describe("touchRecent", () => {
  it("posts the snapshot and deduplicates the same item within the window", async () => {
    const { __resetRecentDedup, touchRecent } = await import("./recent");
    const fetches: string[] = [];
    const bodies: string[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      fetches.push(String(url));
      bodies.push(String(init?.body));
      return new Response("{}", { status: 200 });
    }));

    const clock = vi.fn(() => 1_700_000_000_000);
    __resetRecentDedup();
    const first = { itemId: "a", name: "a.mp4", path: "/a.mp4", kind: "video" };

    await touchRecent(first, clock);
    await touchRecent(first, clock);
    await touchRecent({ itemId: "a", name: "a.mp4", path: "/a.mp4", kind: "video" }, clock);
    expect(fetches).toEqual(["/api/recent"]);

    // The same item again after the window: one more request.
    clock.mockReturnValue(1_700_000_301_000);
    await touchRecent(first, clock);
    expect(fetches).toHaveLength(2);

    // A different item is never deduplicated against it.
    await touchRecent({ itemId: "b", name: "b.mp4", path: "/b.mp4", kind: "video" }, clock);
    expect(fetches).toHaveLength(3);
    expect(fetches[0]).toBe("/api/recent");
    expect(JSON.parse(bodies[0]!)).toEqual({ itemId: "a", name: "a.mp4", path: "/a.mp4", kind: "video" });

    vi.unstubAllGlobals();
    __resetRecentDedup();
  });

  it("gives the window back when the write fails, so the next opening can try again", async () => {
    const { __resetRecentDedup, touchRecent } = await import("./recent");
    const fetches: string[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      fetches.push(String(url));
      return new Response(JSON.stringify({ error: { code: "internal", message: "炸了" } }), {
        status: 500,
        headers: { "content-type": "application/json" },
      });
    }));

    const clock = vi.fn(() => 1_700_000_000_000);
    __resetRecentDedup();
    const snapshot = { itemId: "c", name: "c.mp4", path: "/c.mp4", kind: "video" };
    await touchRecent(snapshot, clock);
    await touchRecent(snapshot, clock);
    // Two attempts, not one: a write that never landed must not be suppressed for five minutes.
    expect(fetches).toHaveLength(2);

    vi.unstubAllGlobals();
    __resetRecentDedup();
  });

  it("sends nothing for an item with no id", async () => {
    const { __resetRecentDedup, touchRecent } = await import("./recent");
    const fetches: string[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      fetches.push(String(url));
      return new Response("{}", { status: 200 });
    }));
    __resetRecentDedup();
    await touchRecent({ itemId: "", name: "x", path: "/x", kind: "file" });
    expect(fetches).toEqual([]);
    vi.unstubAllGlobals();
  });
});
