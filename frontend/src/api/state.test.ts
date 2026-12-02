import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { addFavorite, addRecent, getProgress, listFavorites, listRecent, putProgress, removeFavorite } from "./state";

/** Every suite here drives `fetch` through a stub, exactly as `api/browser.test.ts` does. */
function stubFetch() {
  beforeEach(() => {
    vi.stubGlobal("fetch", vi.fn());
  });
  afterEach(() => {
    vi.unstubAllGlobals();
  });
}

/** Queue one canned response on the stubbed `fetch`. */
function respondWith(init: { status: number; body?: string | null }) {
  const { status, body = "" } = init;
  vi.mocked(fetch).mockResolvedValue(
    new Response(status === 204 ? null : body, {
      status,
      headers: { "content-type": "application/json" },
    }),
  );
}

/** The request the stubbed `fetch` was last given. */
function lastRequest(): { url: string; method: string; body: string } {
  const calls = vi.mocked(fetch).mock.calls;
  const [url, init] = calls[calls.length - 1]!;
  const options = (init ?? {}) as RequestInit;
  return {
    url: String(url),
    method: String(options.method ?? "GET"),
    body: String(options.body ?? ""),
  };
}

describe("getProgress", () => {
  stubFetch();

  it("asks for one item by id", () => {
    respondWith({ status: 200, body: JSON.stringify({ positionMs: 1000, durationMs: 5000 }) });
    return expect(getProgress("01ABC")).resolves.toEqual({ positionMs: 1000, durationMs: 5000 });
  });

  it("puts the id in the query, where the backend reads it", () => {
    respondWith({ status: 200, body: "{}" });
    void getProgress("01ABC");
    expect(lastRequest().url).toBe("/api/progress?itemId=01ABC");
    expect(lastRequest().method).toBe("GET");
  });

  it("keeps a missing row as a not_found ApiError, which is the caller's 'start from 0'", () => {
    respondWith({ status: 404, body: JSON.stringify({ error: { code: "not_found", message: "该文件没有播放进度" } }) });
    return expect(getProgress("01ABC")).rejects.toMatchObject({ code: "not_found" });
  });
});

describe("putProgress", () => {
  stubFetch();

  it("sends the three fields the backend decodes", () => {
    respondWith({ status: 200, body: JSON.stringify({ ok: true }) });
    void putProgress("01ABC", 1000, 5000);
    const request = lastRequest();
    expect(request.method).toBe("PUT");
    expect(request.url).toBe("/api/progress");
    expect(JSON.parse(request.body)).toEqual({ itemId: "01ABC", positionMs: 1000, durationMs: 5000 });
  });

  it("sends a zero duration unchanged, because the server reads it as 'no completion signal'", () => {
    // The backend stores rather than deletes for `durationMs: 0` (`put_progress` in src/web/api.rs), so
    // the frontend must not quietly rewrite a 0 into something else on the way out.
    respondWith({ status: 200, body: "{}" });
    void putProgress("01ABC", 1000, 0);
    expect(JSON.parse(lastRequest().body)).toEqual({ itemId: "01ABC", positionMs: 1000, durationMs: 0 });
  });
});

describe("favorites", () => {
  stubFetch();

  it("lists the newest first, exactly as the server ordered them", () => {
    const rows = [
      { itemId: "b", name: "b", path: "/b", kind: "video", addedAt: 2 },
      { itemId: "a", name: "a", path: "/a", kind: "video", addedAt: 1 },
    ];
    respondWith({ status: 200, body: JSON.stringify(rows) });
    return expect(listFavorites()).resolves.toEqual(rows);
  });

  it("posts the snapshot body", () => {
    respondWith({ status: 200, body: JSON.stringify({ ok: true }) });
    void addFavorite({ itemId: "a", name: "a.mp4", path: "/相册/a.mp4", kind: "video" });
    const request = lastRequest();
    expect(request.method).toBe("POST");
    expect(request.url).toBe("/api/favorites");
    expect(JSON.parse(request.body)).toEqual({ itemId: "a", name: "a.mp4", path: "/相册/a.mp4", kind: "video" });
  });

  it("removes by an encoded query id", () => {
    respondWith({ status: 200, body: JSON.stringify({ ok: true }) });
    void removeFavorite("01 中文/#x");
    const request = lastRequest();
    expect(request.method).toBe("DELETE");
    // `URLSearchParams` writes a space as `+`, which is what the backend's query decoder expects.
    expect(new URL(request.url, "http://x").searchParams.get("itemId")).toBe("01 中文/#x");
  });
});

describe("recent", () => {
  stubFetch();

  it("lists what the server trimmed to the newest 200", () => {
    const rows = [{ itemId: "a", name: "a", path: "/a", kind: "file", openedAt: 9 }];
    respondWith({ status: 200, body: JSON.stringify(rows) });
    return expect(listRecent()).resolves.toEqual(rows);
  });

  it("posts the same body shape as a favourite, because the backend shares one", () => {
    respondWith({ status: 200, body: JSON.stringify({ itemId: "a", name: "a", path: "/a", kind: "file", openedAt: 9 }) });
    void addRecent({ itemId: "a", name: "a", path: "/a", kind: "file" });
    const request = lastRequest();
    expect(request.method).toBe("POST");
    expect(request.url).toBe("/api/recent");
    expect(JSON.parse(request.body)).toEqual({ itemId: "a", name: "a", path: "/a", kind: "file" });
  });
});
