import { describe, expect, it, vi } from "vitest";

import {
  finishedReport,
  progressFailureMessage,
  reportProgress,
  isFinished,
  playerResume,
  progressLabel,
  progressPercent,
  reportGate,
  resumeLanded,
  resumeSeekTargetSeconds,
  resumePosition,
  resumeReleased,
  shouldReport,
  watchedLabel,
} from "./progress";
import { ApiError } from "../api/client";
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

describe("resumeLanded", () => {
  it("is already landed when there was no resume to wait for", () => {
    // A file with no saved row must not hold the guard: nothing was asked of the player.
    expect(resumeLanded(0, null, 0)).toBe(true);
    expect(resumeLanded(0, 0, 20_000)).toBe(true);
  });

  it("holds while the player still reports 0 at the saved position", () => {
    // The data-loss window: xgplayer seeks to `startTime` only once the duration is known, so a
    // `timeupdate` at 0:00 arrives first and would write 0 over the row the visitor came to continue.
    expect(resumeLanded(30_000, 0, 60_000)).toBe(false);
    expect(resumeLanded(30_000, null, 60_000)).toBe(false);
  });

  it("releases once the position reaches the target, within one frame of slack", () => {
    expect(resumeLanded(30_000, 30_000, 60_000)).toBe(true);
    expect(resumeLanded(30_000, 29_960, 60_000)).toBe(true);
    expect(resumeLanded(30_000, 29_900, 60_000)).toBe(false);
  });

  it("compares against the real duration when it is shorter than the saved row", () => {
    // The library clamps the seek to the duration, so a row from a longer version of the file must not
    // hold the guard at a position the player can never reach.
    expect(resumeLanded(90_000, 20_000, 20_000)).toBe(true);
    expect(resumeLanded(90_000, 5_000, 20_000)).toBe(false);
  });

  it("holds when the duration has not arrived yet", () => {
    // Nothing to compare against, and the safe answer is to wait rather than to write over the row.
    expect(resumeLanded(30_000, 0, 0)).toBe(false);
  });
});

describe("resumeReleased", () => {
  it("releases on the library's own seeked event, wherever the position is", () => {
    // xgplayer's resume seek fires `seeked`, so the event is the reliable answer. A guard held on
    // position alone silently suppresses EVERY report for the session if that seek never lands.
    expect(resumeReleased(30_000, 0, 60_000, true)).toBe(true);
    expect(resumeReleased(30_000, 0, 60_000, false)).toBe(false);
  });

  it("still releases on the position when no event ever arrives", () => {
    expect(resumeReleased(30_000, 30_000, 60_000, false)).toBe(true);
  });

  it("is released from the start when nothing was asked for", () => {
    expect(resumeReleased(0, null, 0)).toBe(true);
  });
});

describe("resumeSeekTargetSeconds", () => {
  it("converts the saved position for a media element that has read its metadata", () => {
    expect(resumeSeekTargetSeconds(20_000, 45)).toBe(20);
  });

  it("clamps to the real length when the row came from a longer version of the file", () => {
    // Seeking past the end is how a media element ends up showing 0:00 and never firing `ended`, so the
    // element is told the shorter of the saved position and the duration it actually reported.
    expect(resumeSeekTargetSeconds(90_000, 20)).toBe(20);
  });

  it("leaves the target alone while the length is unknown", () => {
    // A stream whose duration has not arrived (or never will: Infinity, NaN) has nothing to clamp against,
    // and refusing the seek would drop the visitor at the start of a file they came to continue.
    expect(resumeSeekTargetSeconds(30_000, Number.NaN)).toBe(30);
    expect(resumeSeekTargetSeconds(30_000, Number.POSITIVE_INFINITY)).toBe(30);
    expect(resumeSeekTargetSeconds(30_000, 0)).toBe(30);
  });

  it("is 0 when there was nothing to resume", () => {
    expect(resumeSeekTargetSeconds(0, 45)).toBe(0);
  });
});

describe("playerResume", () => {
  it("treats the saved position as already reported, and waits for the seek", () => {
    // Reopening a file at 12:34 must not immediately write 12:34 back over itself, and nothing may be
    // reported until the opening seek lands. Both are decisions the players act on, so they are derived
    // here rather than restated at each call site.
    const resume = playerResume(at(754_000, 1_800_000));
    expect(resume.startMs).toBe(754_000);
    expect(resume.startSeconds).toBe(754);
    expect(resume.lastReportedMs).toBe(754_000);
    expect(resume.awaitingResume).toBe(true);
  });

  it("has nothing reported and nothing to wait for when no row was saved", () => {
    // `null` is what lets a player's first real position through the gate; 0 would not, because 0 is a
    // position rather than an absence.
    const resume = playerResume(null);
    expect(resume.startMs).toBe(0);
    expect(resume.lastReportedMs).toBeNull();
    expect(resume.awaitingResume).toBe(false);
  });

  it("waits for a resume seek only when there is one to wait for", () => {
    // A row saved at 0 is a real position (the very start), not a resume target — holding the guard there
    // would suppress every report for a file someone rewound to the beginning.
    expect(playerResume(at(0, 20_000)).awaitingResume).toBe(false);
  });

  it("clamps a stale row to the duration it was saved against", () => {
    expect(playerResume(at(90_000, 50_000)).startSeconds).toBe(50);
  });
});

describe("progressFailureMessage", () => {
  it("says something only for the code the visitor can act on", () => {
    // A dead site session silences every later report for the rest of the session, which is invisible
    // in the UI unless it is said. A 404 for a file deleted mid-play is a fact about the file, and a
    // 502 from the store would put a line in the log on every ten-second tick.
    expect(progressFailureMessage(new ApiError("unauthorized", "请先登录", 401))).toBe(
      "登录已过期，播放进度未保存。",
    );
    expect(progressFailureMessage(new ApiError("not_found", "该文件不存在", 404))).toBeNull();
    expect(progressFailureMessage(new ApiError("internal", "", 500))).toBeNull();
    expect(progressFailureMessage(new Error("boom"))).toBeNull();
  });
});

describe("reportProgress", () => {
  it("sends nothing for an item with no id", async () => {
    const fetches: string[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      fetches.push(String(url));
      return new Response("{}", { status: 200 });
    }));
    await reportProgress("", 1000, 5000);
    expect(fetches).toEqual([]);
    vi.unstubAllGlobals();
  });

  it("writes the position the player read", async () => {
    const bodies: string[] = [];
    vi.stubGlobal("fetch", vi.fn(async (_url: string, init?: RequestInit) => {
      bodies.push(String(init?.body));
      return new Response("{}", { status: 200 });
    }));
    await reportProgress("v1", 1000, 5000);
    expect(JSON.parse(bodies[0]!)).toEqual({ itemId: "v1", positionMs: 1000, durationMs: 5000 });
    vi.unstubAllGlobals();
  });

  it("warns about a dead session instead of swallowing it, and still resolves", async () => {
    // The whole point of the warning: a 401 mid-film kills every later report, and a silent catch makes
    // that undiagnosable. The promise must still resolve — a rejected report would surface as an
    // unhandled rejection inside a media pipeline.
    vi.stubGlobal("fetch", vi.fn(async () => {
      return new Response(JSON.stringify({ error: { code: "unauthorized", message: "请先登录" } }), {
        status: 401,
        headers: { "content-type": "application/json" },
      });
    }));
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);

    await expect(reportProgress("v1", 1000, 5000)).resolves.toBeNull();
    expect(warn).toHaveBeenCalledWith("[progress]", "登录已过期，播放进度未保存。");

    warn.mockRestore();
    vi.unstubAllGlobals();
  });

  it("stays quiet about a failure the visitor cannot act on", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => {
      return new Response(JSON.stringify({ error: { code: "internal", message: "炸了" } }), {
        status: 500,
        headers: { "content-type": "application/json" },
      });
    }));
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);

    await expect(reportProgress("v1", 1000, 5000)).resolves.toBeNull();
    expect(warn).not.toHaveBeenCalled();

    warn.mockRestore();
    vi.unstubAllGlobals();
  });
});
