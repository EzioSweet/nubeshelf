import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

import { videoPlayerOptions } from "./playerOptions";
import type { Progress } from "../../types";

/** A host element, as far as the options builder cares. */
const host = {} as HTMLElement;

function at(positionMs: number, durationMs: number): Progress {
  return { positionMs, durationMs };
}

describe("videoPlayerOptions — the resume wiring xgplayer is handed", () => {
  it("hands the saved position to the library as startTime, in seconds", () => {
    // The whole of 续播 for a video is this one number: xgplayer seeks to `startTime` once it knows the
    // duration. Drop it, mistype the key, or read the wrong field and the library still constructs a
    // perfectly happy player that starts at 0 — and every test in this repo would stay green. This is the
    // test that makes the wiring cost something.
    expect(videoPlayerOptions(host, "/视频/clip.mp4", at(8000, 20000)).startTime).toBe(8);
  });

  it("starts at the beginning when nothing is saved", () => {
    expect(videoPlayerOptions(host, "/视频/clip.mp4", null).startTime).toBe(0);
  });

  it("clamps a stale row to the duration it was saved against", () => {
    // A row left by a longer version of the same file must not seek past the end of this one, which is how
    // a player ends up on a black frame with a 0:00 clock.
    expect(videoPlayerOptions(host, "/视频/clip.mp4", at(9000, 5000)).startTime).toBe(5);
  });

  it("plays the stream endpoint for the path it was given, escaped", () => {
    // `streamUrl` is the only spelling that survives a name carrying `#`, `%` or Chinese.
    expect(videoPlayerOptions(host, "/视频/100% #1.mp4", null).url).toBe(
      "/api/stream?path=%2F%E8%A7%86%E9%A2%91%2F100%25+%231.mp4",
    );
  });

  it("never offers a download or a screenshot, and keeps picture-in-picture", () => {
    // The drive is read-only by design, and a screenshot of someone's video is not a feature here.
    const options = videoPlayerOptions(host, "/a.mp4", null);
    expect(options.download).toBe(false);
    expect(options.screenShot).toBe(false);
    expect(options.pip).toBe(true);
    expect(options.autoplay).toBe(false);
  });

  it("paints the skin with theme tokens rather than literal colours", () => {
    // xgplayer writes these three inline on the progress elements, so CSS alone cannot restyle them.
    const { commonStyle } = videoPlayerOptions(host, "/a.mp4", null);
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
 * arithmetic. They are deliberately narrow: each one fails if the line it names disappears.
 */
describe("the players are wired to the resume decision", () => {
  /** Strip comments, so a mention in prose cannot satisfy an assertion about the code. */
  const strip = (text: string): string => text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/^\s*\/\/.*$/gm, "");

  const video = strip(readFileSync(fileURLToPath(new URL("./VideoPlayer.tsx", import.meta.url)), "utf8"));
  const audio = strip(readFileSync(fileURLToPath(new URL("./AudioBar.tsx", import.meta.url)), "utf8"));

  it("hands xgplayer the options this file builds, rather than a literal", () => {
    expect(video).toMatch(/new Player\(videoPlayerOptions\(/);
  });

  it("clears the resume guard on the library's own seeked event", () => {
    // The reviewer's point: the resume seek fires `seeked`, so the event is more reliable than a position
    // comparison — a guard held on position alone suppresses every report for the session if the seek
    // never lands. The event is handed to the same tested decision, and only for a seek that moved.
    const handler = /events\.SEEKED,\s*\(\)\s*=>\s*report\(true,\s*true\)/.exec(video);
    expect(handler, "VideoPlayer must report on SEEKED and pass the seeked flag").not.toBeNull();
    expect(video).toMatch(/resumeReleased\(startMs, at, durationMs\(\), seeked && at !== 0\)/);
  });

  it("seeks the audio element to the clamped resume target on loadedmetadata", () => {
    expect(audio).toMatch(/element\.currentTime = resumeSeekTargetSeconds\(\s*startMs,\s*element\.duration\s*\)/);
  });

  it("holds every report while the resume guard is up, in both players", () => {
    // The guard is not decorative in either: each one returns before the gate, so a position read too early
    // cannot reach the server.
    expect(video).toMatch(/if \(resumePending\(seeked\)\)\s*\{\s*return;/);
    expect(audio).toMatch(/awaitingResume\)\s*\{\s*return;/);
  });

  it("binds every report spec §7.3 names, and flushes before the player is destroyed", () => {
    // The other half of "would deleting this keep the tests green": the four moments a position is worth
    // saving, plus the ordering Task 18 established — `destroy()` zeroes the player's clock, so a report
    // after it would save 0:00 over the position the visitor actually reached.
    expect(video).toMatch(/events\.TIME_UPDATE,\s*\(\)\s*=>\s*report\(false\)/);
    expect(video).toMatch(/events\.PAUSE,\s*\(\)\s*=>\s*report\(true\)/);
    expect(video).toMatch(/events\.ENDED,\s*\(\)\s*=>\s*\{\s*reportFinished\(\);/);
    const cleanup = /onCleanup\(\(\)\s*=>\s*\{([\s\S]*?)\n  \}\);/.exec(video);
    expect(cleanup, "VideoPlayer must keep its onCleanup").not.toBeNull();
    const body = cleanup![1];
    expect(body).toContain("report(true)");
    expect(
      body.indexOf("report(true)") < body.indexOf("player?.destroy()"),
      "the last report must run before destroy(), which zeroes the clock",
    ).toBe(true);
  });

  it("reports from the audio bar on pause, on the interval, and on teardown before pausing", () => {
    expect(audio).toMatch(/onPause=\{\(\)\s*=>\s*\{[\s\S]*?report\(true\);/);
    expect(audio).toMatch(/onTimeUpdate=\{\(event\)\s*=>\s*\{[\s\S]*?report\(false\);/);
    expect(audio).toMatch(/onEnded=\{\(\)\s*=>\s*\{[\s\S]*?reportFinished\(\);/);
    const cleanup = /onCleanup\(\(\)\s*=>\s*\{([\s\S]*?)\n  \}\);/.exec(audio);
    expect(cleanup, "AudioBar must keep its onCleanup").not.toBeNull();
    const body = cleanup![1];
    expect(
      body.indexOf("report(true)") < body.indexOf("media?.pause()"),
      "the bar reports, then stops the sound",
    ).toBe(true);
  });
});
