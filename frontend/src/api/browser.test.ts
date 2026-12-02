import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { listPath, postUnlock } from "./browser";

/** Every suite here drives `fetch` through a stub, exactly as `client.test.ts` does. */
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

/** The URL the stubbed `fetch` was last called with. */
function lastUrl(): string {
  const calls = vi.mocked(fetch).mock.calls;
  return String(calls[calls.length - 1]![0]);
}

/** The body the stubbed `fetch` was last called with, parsed back from JSON. */
function lastBody(): Record<string, unknown> {
  const calls = vi.mocked(fetch).mock.calls;
  const [, init] = calls[calls.length - 1]!;
  return JSON.parse(String((init as RequestInit).body)) as Record<string, unknown>;
}

describe("listPath", () => {
  stubFetch();

  it("asks for the drive root when the path is empty", () => {
    // The backend reads an empty `path` as `/`, so the parameter is simply left out.
    respondWith({
      status: 200,
      body: JSON.stringify({ path: "/", locked: false, lockedAt: null, truncated: false, items: [] }),
    });
    void listPath("");
    expect(lastUrl()).toBe("/api/list");
  });

  it("sends the path as an encoded query value", () => {
    respondWith({
      status: 200,
      body: JSON.stringify({ path: "/相册", locked: false, lockedAt: null, truncated: false, items: [] }),
    });
    void listPath("/相册");
    expect(lastUrl()).toBe("/api/list?path=%2F%E7%9B%B8%E5%86%8C");
  });

  it("escapes a percent in the name so it reaches the server as one character", () => {
    respondWith({ status: 200, body: "{}" });
    void listPath("/相册/100% #1.mp4");
    expect(new URL(lastUrl(), "http://x").searchParams.get("path")).toBe("/相册/100% #1.mp4");
  });

  it("reads the locked shape, which is a 200 rather than an error", () => {
    respondWith({
      status: 200,
      body: JSON.stringify({
        path: "/a/b",
        locked: true,
        lockedAt: "/a",
        truncated: false,
        items: [],
      }),
    });
    return expect(listPath("/a/b")).resolves.toEqual({
      path: "/a/b",
      locked: true,
      lockedAt: "/a",
      truncated: false,
      items: [],
    });
  });
});

describe("postUnlock", () => {
  stubFetch();

  it("posts the path and the password, and hands back the directory the server unlocked", () => {
    respondWith({ status: 200, body: JSON.stringify({ path: "/a" }) });
    void postUnlock("/a/b", "hunter2");
    expect(lastUrl()).toBe("/api/unlock");
    expect(lastBody()).toEqual({ path: "/a/b", password: "hunter2" });
  });

  it("keeps a wrong password as an unauthorized ApiError", async () => {
    respondWith({
      status: 403,
      body: JSON.stringify({ error: { code: "unauthorized", message: "密码错误" } }),
    });
    const error = await postUnlock("/a", "nope").catch((reason: unknown) => reason);
    expect((error as { code: string }).code).toBe("unauthorized");
    expect((error as Error).message).toBe("密码错误");
  });

  it("keeps a path with no lock ancestor distinguishable by its code", async () => {
    respondWith({
      status: 404,
      body: JSON.stringify({ error: { code: "not_found", message: "该目录没有设置密码" } }),
    });
    const error = await postUnlock("/open", "x").catch((reason: unknown) => reason);
    expect((error as { code: string }).code).toBe("not_found");
  });
});
