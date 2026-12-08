import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ApiError } from "./client";
import { previewUrl, rawText, streamUrl } from "./preview";

/** Every suite in this file drives `fetch` through a stub, like `client.test.ts` does. */
function stubFetch() {
  beforeEach(() => {
    vi.stubGlobal("fetch", vi.fn());
  });
  afterEach(() => {
    vi.unstubAllGlobals();
  });
}

function respondWith(init: { status: number; body?: string; contentType?: string }) {
  const { status, body = "", contentType = "text/plain; charset=utf-8" } = init;
  vi.mocked(fetch).mockResolvedValue(
    new Response(body, { status, headers: { "content-type": contentType } }),
  );
}

describe("the preview URLs", () => {
  // The path carries `#`, `%`, `+` and Chinese, so every one of these must go through the query
  // encoder. String concatenation would let a `#` start a fragment and lose half the path.
  const nasty = "/相册/100% #1.mp4";
  const encoded = "path=%2F%E7%9B%B8%E5%86%8C%2F100%25+%231.mp4";

  it("points playback and images at /api/stream", () => {
    expect(streamUrl(nasty)).toBe(`/api/stream?${encoded}`);
  });

  it("points a PDF at /api/preview, the always-proxied inline endpoint", () => {
    expect(previewUrl(nasty)).toBe(`/api/preview?${encoded}`);
  });
});

describe("rawText", () => {
  stubFetch();

  it("returns the body of GET /api/raw as text, not parsed JSON", async () => {
    respondWith({ status: 200, body: "第一行\n第二行" });
    await expect(rawText("/相册/notes.txt")).resolves.toBe("第一行\n第二行");
    expect(fetch).toHaveBeenCalledWith(
      "/api/raw?path=%2F%E7%9B%B8%E5%86%8C%2Fnotes.txt",
      expect.objectContaining({ credentials: "same-origin" }),
    );
  });

  it("keeps a 413 as an ApiError whose code is too_large", async () => {
    respondWith({
      status: 413,
      body: JSON.stringify({ error: { code: "too_large", message: "文件超过 1 MiB，无法在线预览" } }),
      contentType: "application/json",
    });
    const error = (await rawText("/big.txt").catch((reason: unknown) => reason)) as ApiError;
    expect(error).toBeInstanceOf(ApiError);
    expect(error.code).toBe("too_large");
    expect(error.status).toBe(413);
  });

  it("keeps a locked path as an ApiError whose code is locked", async () => {
    respondWith({
      status: 403,
      body: JSON.stringify({ error: { code: "locked", message: "该目录已加锁，请先解锁", lockedAt: "/相册" } }),
      contentType: "application/json",
    });
    const error = (await rawText("/相册/a.txt").catch((reason: unknown) => reason)) as ApiError;
    expect(error.code).toBe("locked");
  });

  it("reports a network failure as an ApiError", async () => {
    vi.mocked(fetch).mockRejectedValue(new TypeError("Failed to fetch"));
    const error = (await rawText("/a.txt").catch((reason: unknown) => reason)) as ApiError;
    expect(error).toBeInstanceOf(ApiError);
    expect(error.code).toBe("upstream");
  });
});
