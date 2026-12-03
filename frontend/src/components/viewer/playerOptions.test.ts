import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

import { playerResume } from "../../stores/progress";
import { videoPlayerOptions } from "./playerOptions";
import type { Progress } from "../../types";

/** A host element, as far as the options builder cares. */
const host = {} as HTMLElement;

function at(positionMs: number, durationMs: number): Progress {
  return { positionMs, durationMs };
}

/**
 * The options for a saved row, built the way the component builds them.
 *
 * `videoPlayerOptions` takes the derived {@link PlayerResume} rather than the row, so the test goes
 * through the same function the player does: a `startTime` that disagrees with the position the guard
 * waits for is exactly the drift the shared object exists to prevent.
 */
const optionsFor = (progress: Progress | null) => videoPlayerOptions(host, "/视频/clip.mp4", playerResume(progress));

describe("videoPlayerOptions — the resume wiring xgplayer is handed", () => {
  it("hands the saved position to the library as startTime, in seconds", () => {
    // The whole of 续播 for a video is this one number: xgplayer seeks to `startTime` once it knows the
    // duration. Drop it, mistype the key, or read the wrong field and the library still constructs a
    // perfectly happy player that starts at 0 — and every test in this repo would stay green. This is the
    // test that makes the wiring cost something.
    expect(optionsFor(at(8000, 20000)).startTime).toBe(8);
  });

  it("starts at the beginning when nothing is saved", () => {
    expect(optionsFor(null).startTime).toBe(0);
  });

  it("clamps a stale row to the duration it was saved against", () => {
    // A row left by a longer version of the same file must not seek past the end of this one, which is how
    // a player ends up on a black frame with a 0:00 clock.
    expect(optionsFor(at(9000, 5000)).startTime).toBe(5);
  });

  it("plays the stream endpoint for the path it was given, escaped", () => {
    // `streamUrl` is the only spelling that survives a name carrying `#`, `%` or Chinese.
    expect(videoPlayerOptions(host, "/视频/100% #1.mp4", playerResume(null)).url).toBe(
      "/api/stream?path=%2F%E8%A7%86%E9%A2%91%2F100%25+%231.mp4",
    );
  });

  it("never offers a download or a screenshot, and keeps picture-in-picture", () => {
    // The drive is read-only by design, and a screenshot of someone's video is not a feature here.
    const options = videoPlayerOptions(host, "/a.mp4", playerResume(null));
    expect(options.download).toBe(false);
    expect(options.screenShot).toBe(false);
    expect(options.pip).toBe(true);
    expect(options.autoplay).toBe(false);
  });

  it("paints the skin with theme tokens rather than literal colours", () => {
    // xgplayer writes these three inline on the progress elements, so CSS alone cannot restyle them.
    const { commonStyle } = videoPlayerOptions(host, "/a.mp4", playerResume(null));
    expect(commonStyle).toEqual({
      progressColor: "var(--track)",
      playedColor: "var(--accent)",
      cachedColor: "var(--surface-hover)",
      volumeColor: "var(--accent)",
    });
  });
});

/**
 * The wiring, pinned at the only level a test can reach without a DOM.
 *
 * `videoPlayerOptions` returning the right number is worth nothing if the player is built from something
 * else, and the same goes for the two hand-rolled seeks. So these read the components' own source — the
 * same move `index.test.ts` and `styles/theme.test.ts` make for facts about *wiring* rather than about
 * arithmetic.
 *
 * ### The rule these assertions obey
 *
 * A source-shape pin has to be able to fail. Two ways it cannot: a regex loose enough to be satisfied by
 * a *different* line in the same file, and an ordering check written as `indexOf(a) < indexOf(b)`, which
 * passes when `a` is deleted (`-1` is less than anything). So every pin below names a string that occurs
 * exactly where the wiring is, and every ordering check asserts both indexes exist before comparing them.
 * Where a decision is arithmetic rather than shape — the resume guard, the seek target — it is routed
 * through a pure function in `stores/progress.ts` and tested there instead; what is pinned here is only
 * that the player asks that function and honours the answer.
 */
describe("the players are wired to the resume decision", () => {
  /** Strip comments, so a mention in prose cannot satisfy an assertion about the code. */
  const strip = (text: string): string => text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/^\s*\/\/.*$/gm, "");

  const read = (name: string): string =>
    strip(readFileSync(fileURLToPath(new URL(`./${name}`, import.meta.url)), "utf8"));

  const video = read("VideoPlayer.tsx");
  const audio = read("AudioBar.tsx");

  /**
   * Asserts `first` runs before `second` in `body` — and that both are there at all.
   *
   * The `indexOf` pair this replaces passed when the earlier call was deleted, which is the one mutation
   * an ordering pin most needs to catch.
   */
  function runsBefore(body: string, first: string, second: string): void {
    const at = body.indexOf(first);
    const after = body.indexOf(second);
    expect(at, `${first} must be present`).toBeGreaterThanOrEqual(0);
    expect(after, `${second} must be present`).toBeGreaterThanOrEqual(0);
    expect(at, `${first} must run before ${second}`).toBeLessThan(after);
  }

  /** The body of a component's `onCleanup`, or a failure naming its absence. */
  function cleanupBody(source: string, file: string): string {
    const cleanup = /onCleanup\(\(\)\s*=>\s*\{([\s\S]*?)\n  \}\);/.exec(source);
    expect(cleanup, `${file} must keep its onCleanup`).not.toBeNull();
    return cleanup![1];
  }

  it("hands xgplayer the options this file builds, rather than a literal", () => {
    expect(video).toMatch(/new Player\(videoPlayerOptions\(/);
  });

  it("hands the player the same resume state its report guard is built from", () => {
    // The third argument is the whole point: `startTime` and the position the guard waits for must come
    // from one derived object. Hand the builder the raw row, a fresh `playerResume(...)`, or anything
    // else and the player can seek somewhere its own guard disagrees about.
    expect(video).toMatch(/new Player\(videoPlayerOptions\(host, props\.path, resume\)\)/);
    expect(video).toMatch(/const resume = playerResume\(props\.progress\)/);
  });

  it("clears the resume guard on the library's own seeked event", () => {
    // The reviewer's point: the resume seek fires `seeked`, so the event is more reliable than a position
    // comparison — a guard held on position alone suppresses every report for the session if the seek
    // never lands. The event is handed to the same tested decision, and only for a seek that moved.
    expect(video).toMatch(/events\.SEEKED,\s*\(\)\s*=>\s*report\(true,\s*true\)/);
    // …and the flag is written only when that decision says the position landed. Both halves are named
    // exactly: an earlier version of this test matched the handler and the call but not the write, so
    // deleting `awaitingResume = false` stayed green.
    expect(video).toMatch(/const landed = resumeReleased\(startMs, at, durationMs\(\), seeked && at !== 0\)/);
    expect(video).toMatch(/if \(landed\) \{\s*awaitingResume = false;/);
  });

  it("seeks the audio element to the clamped resume target on loadedmetadata", () => {
    expect(audio).toMatch(/element\.currentTime = resumeSeekTargetSeconds\(\s*startMs,\s*element\.duration\s*\)/);
    // …once, and only once: a later `loadedmetadata` (a reload, a codec fallback, a `src` change) must not
    // drag a listener back to where the track opened.
    expect(audio).toMatch(/if \(!resumeSeekPending\) \{\s*return;/);
  });

  it("asks the tested predicate whether the resume has landed, in both players", () => {
    // The guard is arithmetic, not shape: `resumeReleased` is unit-tested in progress.test.ts, so what is
    // pinned here is only that each player consults it and holds its reports while it says "not yet".
    expect(video).toMatch(/if \(resumePending\(seeked\)\) \{\s*return;/);
    expect(video).toMatch(/const landed = resumeReleased\(startMs, at, durationMs\(\), seeked && at !== 0\)/);
    expect(audio).toMatch(/if \(resumePending\(\)\) \{\s*return;/);
    expect(audio).toMatch(/const landed = resumeReleased\(startMs, positionMs\(\), durationMs\(\)\)/);
    expect(audio).toMatch(/if \(landed\) \{\s*awaitingResume = false;/);
  });

  it("binds every report spec §7.3 names", () => {
    // The four moments a position is worth saving, for a video.
    expect(video).toMatch(/events\.TIME_UPDATE,\s*\(\)\s*=>\s*report\(false\)/);
    expect(video).toMatch(/events\.PAUSE,\s*\(\)\s*=>\s*report\(true\)/);
    expect(video).toMatch(/events\.ENDED,\s*\(\)\s*=>\s*\{\s*reportFinished\(\);/);
    expect(audio).toMatch(/onPause=\{\(\)\s*=>\s*\{[\s\S]*?report\(true\);/);
    expect(audio).toMatch(/onTimeUpdate=\{\(event\)\s*=>\s*\{[\s\S]*?report\(false\);/);
    expect(audio).toMatch(/onEnded=\{\(\)\s*=>\s*\{[\s\S]*?reportFinished\(\);/);
  });

  it("flushes the last position before the video player is destroyed", () => {
    // The ordering Task 18 established: `destroy()` zeroes the player's clock, so a report after it would
    // save 0:00 over the position the visitor actually reached.
    const body = cleanupBody(video, "VideoPlayer");
    runsBefore(body, "report(true)", "player?.destroy()");
  });

  it("flushes the last position before the audio bar stops the sound", () => {
    const body = cleanupBody(audio, "AudioBar");
    runsBefore(body, "report(true)", "media?.pause()");
  });
});
