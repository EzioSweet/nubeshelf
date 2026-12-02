import { describe, expect, it } from "vitest";

import { FAILED, LOADING, isLoading, isFailed, loadChunk, readyValue, type Chunk } from "./chunk";

/**
 * `loadChunk` stands in for `import("./VideoPlayer")`. The call site must keep the literal `import()`
 * for the bundler to split a chunk, so the helper takes the promise as an argument — which is exactly
 * what lets both outcomes be driven from here.
 */
describe("loadChunk", () => {
  it("reports a resolved import as ready, carrying the module", async () => {
    const module = { VideoPlayer: () => null };
    const chunk = await loadChunk(() => Promise.resolve(module));
    expect(chunk).toEqual({ status: "ready", value: module });
    expect(readyValue(chunk)).toBe(module);
  });

  it("reports a rejected import as failed, not as still loading", async () => {
    // The stale-deployment case: a hashed chunk 404s after a redeploy, the import rejects, and the
    // stage has to be able to say so instead of spinning.
    const chunk = await loadChunk(() => Promise.reject(new Error("Failed to fetch dynamically imported module")));
    expect(chunk.status).toBe("failed");
    expect(isFailed(chunk)).toBe(true);
    expect(isLoading(chunk)).toBe(false);
    expect(readyValue(chunk)).toBeNull();
  });

  it("swallows a rejection that is not an Error", async () => {
    // A bundler can reject with a string or a bare object; nothing may escape `loadChunk` as a
    // rejection, because the call site has no `.catch` of its own.
    await expect(loadChunk(() => Promise.reject("nope"))).resolves.toEqual(FAILED);
  });

  it("never rejects, whatever the loader throws synchronously", async () => {
    // A loader that throws before returning a promise is still a failed chunk, not a crash in the
    // component's `onMount`.
    await expect(loadChunk(() => {
      throw new Error("boom");
    })).resolves.toEqual(FAILED);
  });
});

describe("the chunk states", () => {
  it("starts as loading, and loading is the only spinner state", () => {
    const chunk: Chunk<string> = LOADING;
    expect(isLoading(chunk)).toBe(true);
    expect(isFailed(chunk)).toBe(false);
    expect(readyValue(chunk)).toBeNull();
  });

  it("distinguishes a failure from a wait, which is the bug this type exists to prevent", () => {
    const failed: Chunk<string> = FAILED;
    const ready: Chunk<string> = { status: "ready", value: "x" };
    expect(isLoading(failed)).toBe(false);
    expect(isLoading(ready)).toBe(false);
    expect(isFailed(ready)).toBe(false);
    expect(readyValue(ready)).toBe("x");
  });
});
