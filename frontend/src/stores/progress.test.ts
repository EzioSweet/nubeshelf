import { describe, expect, it } from "vitest";

import {
  finishedReport,
  isFinished,
  progressLabel,
  progressPercent,
  reportGate,
  resumePosition,
  resumeSeconds,
  shouldReport,
  watchedLabel,
} from "./progress";
import type { Progress } from "../types";

/** A saved position, spelled out once so each case changes only what it asserts on. */
function at(positionMs: number, durationMs: number): Progress {
  return { positionMs, durationMs };
}

describe("shouldReport", () => {
  it("lets a first non-zero position through whatever the interval", () => {
    // Nothing was reported yet, so there is no interval to compare against; a player that opens at
    // 0:01 and pauses immediately must still save 0:01.
    expect(shouldReport(null, 1000)).toBe(true);
  });

  it("does not report a first position of zero", () => {
    // A file opened and never watched has nothing to remember, and storing 0 would hang a `已看 0%` bar
    // on every card someone clicked by mistake. A *later* 0 is a rewind, and is a different case below.
    expect(shouldReport(null, 0)).toBe(false);
  });

  it("reports again at exactly the ten-second interval", () => {
    // The boundary is inclusive: 10s is the interval the spec names (spec §7.3).
    expect(shouldReport(10_000, 20_000)).toBe(true);
  });

  it("waits when the next position is a hair under the interval", () => {
    // 9.999s is not 10s. A `timeupdate` fires several times a second, so this is the case that runs
    // most often — and the one that would hammer the API if the comparison were off by a rounding step.
    expect(shouldReport(10_000, 19_999)).toBe(false);
  });

  it("reports past the interval", () => {
    expect(shouldReport(10_000, 45_000)).toBe(true);
  });

  it("reports when the position went backwards, because a rewind is a position worth saving", () => {
    // Seeking back to the start must overwrite the saved position, or a viewer who restarts a video
    // is told next time that they are still 40 minutes in.
    expect(shouldReport(40_000, 5_000)).toBe(true);
    expect(shouldReport(40_000, 0)).toBe(true);
  });

  it("stays quiet when nothing moved", () => {
    // A paused player still emits timeupdate in some browsers; a report that changes nothing is
    // traffic for no reason.
    expect(shouldReport(20_000, 20_000)).toBe(false);
  });

  it("treats a zero previous position as a real one, not as 'nothing reported'", () => {
    // 0ms is a legitimate position (the very start), and the gate is about the *interval*, so a
    // player that has been sitting at 0 for 3 seconds must not report yet.
    expect(shouldReport(0, 3_000)).toBe(false);
    expect(shouldReport(0, 10_000)).toBe(true);
  });

  it("refuses a position that is not a number", () => {
    // A media element mid-load reports NaN; sending it would store a row the UI cannot read back.
    expect(shouldReport(10_000, Number.NaN)).toBe(false);
    expect(shouldReport(null, Number.NaN)).toBe(false);
  });
});

describe("reportGate", () => {
  it("reports on a pause or a close regardless of the interval", () => {
    // The two moments a viewer's position is most at risk of being lost.
    expect(reportGate(10_000, 12_000, true)).toBe(true);
    expect(reportGate(10_000, 10_500, true)).toBe(true);
  });

  it("falls back to the interval when the player is still playing", () => {
    expect(reportGate(10_000, 12_000, false)).toBe(false);
    expect(reportGate(10_000, 20_000, false)).toBe(true);
  });

  it("does not report a pause that changed nothing", () => {
    // Pausing at the position already saved is a no-op; the server would store the same row again.
    expect(reportGate(20_000, 20_000, true)).toBe(false);
  });

  it("does not flush a close that never left the start", () => {
    // The combination the players hit most often: nothing watched, so nothing to save, `force` and all.
    expect(reportGate(null, 0, true)).toBe(false);
  });

  it("lets a first non-zero position through even mid-interval", () => {
    expect(reportGate(null, 500, false)).toBe(true);
  });

  it("agrees with shouldReport when nothing is forced", () => {
    const cases: Array<[number | null, number]> = [
      [null, 0],
      [null, 5000],
      [10_000, 19_999],
      [10_000, 20_000],
      [40_000, 0],
      [20_000, 20_000],
    ];
    for (const [previous, next] of cases) {
      expect(reportGate(previous, next, false)).toBe(shouldReport(previous, next));
    }
  });
});

describe("progressPercent", () => {
  it("is the share of the duration watched, rounded to whole percent", () => {
    expect(progressPercent(at(50_000, 100_000))).toBe(50);
    expect(progressPercent(at(1, 3))).toBe(33);
    expect(progressPercent(at(2, 3))).toBe(67);
    expect(progressPercent(at(99_999, 100_000))).toBe(100);
  });

  it("clamps below zero", () => {
    expect(progressPercent(at(-1000, 10_000))).toBe(0);
  });

  it("clamps above a hundred", () => {
    // A media element can report a position a hair past its own duration at the end of a file.
    expect(progressPercent(at(15_000, 10_000))).toBe(100);
  });

  it("is zero when there is no duration to divide by", () => {
    // A live stream, a duration the browser has not read yet, or a NaN from a media element mid-load.
    // None of them is "0% watched", but 0 is the only honest thing a bar can draw.
    expect(progressPercent(at(5_000, 0))).toBe(0);
    expect(progressPercent(at(5_000, Number.NaN))).toBe(0);
    expect(progressPercent(at(5_000, Number.POSITIVE_INFINITY))).toBe(0);
    expect(progressPercent(null)).toBe(0);
  });
});

describe("isFinished", () => {
  it("is true at the equality point", () => {
    // The spec's rule is "position ≥ duration" (spec §7.3), and this is the exact value the player
    // reports when a file plays to its end — so getting `>` wrong here would leave a watched film at 99%.
    expect(isFinished(at(60_000, 60_000))).toBe(true);
  });

  it("is true past the end", () => {
    expect(isFinished(at(61_000, 60_000))).toBe(true);
  });

  it("is false one millisecond short", () => {
    expect(isFinished(at(59_999, 60_000))).toBe(false);
  });

  it("is false for a zero duration, which is no completion signal at all", () => {
    // CROSS-LAYER: the backend deletes a progress row only when `durationMs > 0 && positionMs >=
    // durationMs` (`put_progress` in src/web/api.rs). A 0-duration report is stored as a live stream,
    // so treating one as "finished" here would promise a deletion the server will not make.
    expect(isFinished(at(0, 0))).toBe(false);
    expect(isFinished(at(5_000, 0))).toBe(false);
  });

  it("is false when nothing was saved", () => {
    expect(isFinished(null)).toBe(false);
  });

  it("is false for numbers that are not numbers", () => {
    expect(isFinished(at(Number.NaN, 1000))).toBe(false);
    expect(isFinished(at(1000, Number.NaN))).toBe(false);
  });
});

describe("finishedReport", () => {
  it("reports the position as the duration, which is what makes the server drop the row", () => {
    expect(finishedReport(60_000)).toEqual({ positionMs: 60_000, durationMs: 60_000 });
  });

  it("reports nothing when the duration is unknown", () => {
    // `durationMs: 0` would be *stored* rather than deleted (see the ruling above), so an unknown
    // length means there is no completion to report — better to leave the row where it is.
    expect(finishedReport(0)).toBeNull();
    expect(finishedReport(Number.NaN)).toBeNull();
  });
});

describe("resumePosition", () => {
  it("is the saved position", () => {
    expect(resumePosition(at(30_000, 60_000))).toBe(30_000);
  });

  it("is zero when nothing was saved", () => {
    expect(resumePosition(null)).toBe(0);
  });

  it("is never past the end", () => {
    // A row saved against a longer version of the same file must not seek off the end of this one.
    expect(resumePosition(at(90_000, 60_000))).toBe(60_000);
  });

  it("is zero for a nonsense value", () => {
    expect(resumePosition(at(-5, 60_000))).toBe(0);
    expect(resumePosition(at(Number.NaN, 60_000))).toBe(0);
  });
});

describe("resumeSeconds", () => {
  it("converts to the seconds a media element wants", () => {
    expect(resumeSeconds(at(30_000, 60_000))).toBe(30);
    expect(resumeSeconds(null)).toBe(0);
  });
});

describe("progressLabel", () => {
  it("says 已看 with the percent", () => {
    expect(progressLabel(at(50_000, 100_000))).toBe("已看 50%");
  });

  it("is empty when there is nothing to show", () => {
    // The caller skips the element on "", so a folder or an unwatched file grows no dead bar.
    expect(progressLabel(null)).toBe("");
  });

  it("is empty for a duration the drive does not know", () => {
    // A 0% bar next to a live stream would read as "not started", which is a claim we cannot make.
    expect(progressLabel(at(5_000, 0))).toBe("");
  });
});

describe("watchedLabel", () => {
  it("names what is left to watch", () => {
    expect(watchedLabel(at(30_000, 60_000))).toBe("已观看 50%");
  });

  it("is empty when there is nothing saved", () => {
    expect(watchedLabel(null)).toBe("");
  });

  it("is empty for an unknown duration", () => {
    expect(watchedLabel(at(30_000, 0))).toBe("");
  });
});
