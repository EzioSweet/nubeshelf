/**
 * The state of a lazily imported chunk, as a decision that can be tested without a browser.
 *
 * `ViewerOverlay` defers xgplayer — the largest thing this app ships — until a video is actually
 * opened. A dynamic `import()` is a promise, and a promise has three outcomes that matter to the UI:
 * still on its way, arrived, **failed**. The third is the one that is easy to drop: a rejected import
 * (a stale deployment whose hashed filenames 404 after a redeploy, a flaky connection, a blocked CDN)
 * leaves the spinner spinning forever and an unhandled rejection in the console.
 *
 * So the outcome is modelled as a sum type with a name for each case, and the promise is funnelled
 * through `loadChunk`, which cannot reject. The component's job shrinks to "render which of the three
 * this is", and the interesting part — a rejection becomes `failed`, never `loading` — is a pure
 * function with a unit test.
 */

/** The three things a deferred import can be while the visitor waits, or after it stops waiting. */
export type Chunk<T> =
  | { status: "loading" }
  | { status: "ready"; value: T }
  | { status: "failed" };

/** The state before the import settles. One shared value: it carries nothing, so it can be frozen. */
export const LOADING: Chunk<never> = Object.freeze({ status: "loading" });

/** The state after a rejection. Same reason as `LOADING`. */
export const FAILED: Chunk<never> = Object.freeze({ status: "failed" });

/**
 * Run a chunk import and report its outcome as a `Chunk` instead of a rejection.
 *
 * `load` is injected rather than written here — the bundler has to see the literal `import("./…")`
 * at the call site to split a chunk — so this function stays free of both the module graph and the DOM,
 * which is what makes it testable: pass a promise that resolves, and one that rejects.
 *
 * The rejection is swallowed on purpose, and the reason is the whole point of the helper: nothing
 * upstream can attach a `.catch` reliably (a `void import(…)` discards the promise), so a failure that
 * escaped here would escape to the window's error handler while the stage sat on 播放器加载中…. Here it
 * becomes a state the UI can say out loud.
 */
export async function loadChunk<T>(load: () => Promise<T>): Promise<Chunk<T>> {
  try {
    return { status: "ready", value: await load() };
  } catch {
    return FAILED;
  }
}

/** Whether the visitor is still owed a spinner. */
export function isLoading<T>(chunk: Chunk<T>): boolean {
  return chunk.status === "loading";
}

/** Whether the chunk is gone and the stage must say so. */
export function isFailed<T>(chunk: Chunk<T>): boolean {
  return chunk.status === "failed";
}

/** The imported module, or `null` while it is loading or never arrived. */
export function readyValue<T>(chunk: Chunk<T>): T | null {
  return chunk.status === "ready" ? chunk.value : null;
}
