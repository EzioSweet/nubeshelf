/**
 * 播放进度 (spec §7.3): when to report it, what it means, and where to resume from.
 *
 * The decisions are here rather than in the players because a media element is the worst possible
 * place to test a boundary: `timeupdate` fires several times a second against a real file, and "did
 * that pause save the right position?" is a question about arithmetic, not about playback. So
 * `VideoPlayer` and `AudioBar` read the clock, hand the numbers to these functions, and send whatever
 * comes back.
 *
 * All times are **milliseconds**, because that is the unit the API takes (`positionMs`/`durationMs`)
 * and the unit a browser's `currentTime` has to be multiplied into. A media element reports seconds;
 * the conversion happens once, inside `playerResume`, and the caller is handed both units rather than
 * being asked to divide.
 *
 * ### The one backend rule this file exists to respect
 *
 * `PUT /api/progress` deletes the row only when `durationMs > 0 && positionMs >= durationMs`
 * (`put_progress` in `src/web/api.rs`). A `durationMs: 0` report is read as "no completion signal" —
 * a live stream — and is **stored**, not dropped. So "finished" is never `position >= 0`, and a
 * zero-duration item must not be called finished anywhere in this file: the frontend would promise a
 * deletion the server will not perform.
 */

import { putProgress } from "../api/state";
import { ApiError } from "../api/client";
import type { Progress } from "../types";

/** The interval the spec names for a progress report while playing (spec §7.3). */
export const REPORT_INTERVAL_MS = 10_000;

/**
 * Saves a position, and refuses to make noise when it cannot.
 *
 * The id is the OneDrive item id, not a path (spec §6.8) — a rename keeps the position attached to
 * the file rather than to its name.
 *
 * Failures never reach the player. A progress report is a background write on a media pipeline: a 401
 * (the site session expired mid-film) or a 502 from the store must not pause playback, paint an error
 * over a working video, or reject an unhandled promise. They are *logged*, though, for the same reason
 * `touchRecent` logs: a dead session silences every later report for the rest of the session, and a
 * visitor whose progress has quietly stopped being saved has no way to learn that from the UI. The next
 * report tries again; the worst outcome is that this stretch of watching is not remembered.
 */
export function reportProgress(itemId: string, positionMs: number, durationMs: number): Promise<unknown> {
  if (itemId === "") {
    // The backend answers 400 for an empty id; there is nothing to save, so there is nothing to try.
    return Promise.resolve(null);
  }
  return putProgress(itemId, positionMs, durationMs).catch((reason: unknown) => {
    const message = progressFailureMessage(reason);
    if (message !== null) {
      console.warn("[progress]", message);
    }
    return null;
  });
}

/**
 * What a failed progress write means, or `null` for "say nothing".
 *
 * Same shape as `recentFailureMessage`: branch on `ApiError.code`, and surface only the failure the
 * visitor can act on. A 502 from the store is not worth a line on every ten-second tick, and a 404 for
 * a file deleted mid-play is a fact about the file, not a problem with the session.
 */
export function progressFailureMessage(reason: unknown): string | null {
  return reason instanceof ApiError && reason.code === "unauthorized"
    ? "登录已过期，播放进度未保存。"
    : null;
}

/**
 * Whether this position deserves a report, given the last one that was sent.
 *
 * This is `reportGate` without the pause/close flag — the "every ten seconds while playing" half of
 * spec §7.3 on its own. A player that also wants the flush-on-pause rule should call `reportGate`.
 *
 * The previous position is `null` only for the first report of a session. A `0` is a real position (the
 * very start of a file), not "nothing yet", so it is compared like any other number: that is what stops
 * a player sitting at 0:00 from reporting on every `timeupdate`.
 *
 * A position that went *backwards* counts as a change: seeking to the start must overwrite the saved
 * position, or someone who restarts a film is told next time they are still 40 minutes into it.
 */
export function shouldReport(previousMs: number | null, positionMs: number): boolean {
  return reportGate(previousMs, positionMs, false);
}

/**
 * `shouldReport` plus the two rules a player actually needs: a pause or close always reports, and a
 * position of 0 is only worth sending when it replaces a non-zero one.
 *
 * `force` is the flag the player sets on `pause`, on `ended`, on a seek, and while tearing itself down.
 * Neither rule is absolute, and both are here rather than in the players so they are stated once:
 *
 * - a pause at the position already saved is a no-op, so it does not force anything (the server would
 *   store the same row again);
 * - a first report of 0 is skipped. A file opened and closed without being watched has nothing to
 *   remember, and storing 0 would put a `已看 0%` bar on every card someone double-clicked by mistake. A
 *   *later* 0 is different: that is a rewind to the start, and the non-zero row it replaces should go.
 */
export function reportGate(previousMs: number | null, positionMs: number, force: boolean): boolean {
  if (!Number.isFinite(positionMs)) {
    return false;
  }
  if (previousMs === null) {
    return positionMs > 0;
  }
  if (positionMs === previousMs) {
    return false;
  }
  return force || Math.abs(positionMs - previousMs) >= REPORT_INTERVAL_MS;
}

/**
 * The share of the file watched, 0–100, clamped.
 *
 * Clamped in both directions because a media element overshoots: `currentTime` can sit a fraction
 * past `duration` on the last tick of a file, and a negative value arrives from a seek in progress.
 * A bar that reads 103% or −2% is a bug the visitor sees, not a rounding detail.
 *
 * An unknown duration (0, NaN, Infinity — a live stream, or metadata that has not arrived) is 0: the
 * only number a bar can draw without lying. `progressLabel` is the function to reach for when the
 * question is "should this bar exist at all".
 */
export function progressPercent(progress: Progress | null): number {
  if (progress === null) {
    return 0;
  }
  const { positionMs, durationMs } = progress;
  if (!Number.isFinite(positionMs) || !Number.isFinite(durationMs) || durationMs <= 0) {
    return 0;
  }
  return Math.min(100, Math.max(0, Math.round((positionMs / durationMs) * 100)));
}

/**
 * Whether the file was watched to the end.
 *
 * `position >= duration`, with the equality point included on purpose: that is the exact pair the
 * players report when a file finishes, and it is the pair the backend deletes the row for.
 *
 * A zero duration is **not** finished — see the backend rule at the top of this file. `0 >= 0` is
 * true, which is the trap: treating it as finished would show 已看完 for a live stream and expect a
 * deletion that never happens.
 */
export function isFinished(progress: Progress | null): boolean {
  if (progress === null) {
    return false;
  }
  const { positionMs, durationMs } = progress;
  if (!Number.isFinite(positionMs) || !Number.isFinite(durationMs) || durationMs <= 0) {
    return false;
  }
  return positionMs >= durationMs;
}

/**
 * The report that says "finished", or `null` when there is no completion to report.
 *
 * The server drops the row only for a non-zero duration with the position at or past it, so the only
 * way to clear a position is to send the duration as the position. An unknown duration returns `null`
 * rather than `{positionMs, durationMs: 0}`: that would be *stored*, leaving a half-watched live
 * stream marked as watched forever.
 */
export function finishedReport(durationMs: number): { positionMs: number; durationMs: number } | null {
  if (!Number.isFinite(durationMs) || durationMs <= 0) {
    return null;
  }
  return { positionMs: durationMs, durationMs };
}

/**
 * Where to start playing, in milliseconds, or 0 for the beginning.
 *
 * Clamped to the duration: a row saved against a longer version of the same file (a re-upload, a
 * variable-length live recording) must not seek past the end of this one, which is how a player ends
 * up showing a black frame and a 0:00 clock.
 */
export function resumePosition(progress: Progress | null): number {
  if (progress === null) {
    return 0;
  }
  const { positionMs, durationMs } = progress;
  if (!Number.isFinite(positionMs) || positionMs <= 0) {
    return 0;
  }
  if (Number.isFinite(durationMs) && durationMs > 0 && positionMs >= durationMs) {
    return durationMs;
  }
  return positionMs;
}

/**
 * The position to seek a media element to, in seconds, once it has reported a real length.
 *
 * `resumePosition` clamps against the duration **saved in the row**, which is all it has to go on. A plain
 * media element — the audio bar — needs the second half of that clamp too, against the length the element
 * actually reported: a row left by a longer version of the same file must not seek past the end, which is
 * how a media element ends up showing 0:00 and never firing `ended`. xgplayer does this clamp itself
 * (`_seekToStartTime`), which is one reason the video player hands it `startTime` rather than seeking by
 * hand.
 *
 * An unknown length (0, NaN, Infinity — a stream) leaves the target alone: there is nothing to clamp
 * against, and refusing the seek would drop the listener at the start of the track they came to continue.
 */
export function resumeSeekTargetSeconds(startMs: number, durationSeconds: number): number {
  const seconds = startMs / 1000;
  if (!Number.isFinite(durationSeconds) || durationSeconds <= 0) {
    return seconds;
  }
  return Math.min(seconds, durationSeconds);
}

/**
 * The tolerance for "has the resume seek landed?", in milliseconds.
 *
 * A media element lands a seek on a frame boundary and a proxied stream reports a position a few
 * milliseconds short of what it was asked for, so an exact comparison would hold the flag forever — and
 * a flag held forever suppresses every report this session makes.
 */
export const RESUME_LANDING_TOLERANCE_MS = 50;

/**
 * Whether the player has reached the position it was told to start from.
 *
 * The reason a player holds a flag at all is a data-loss window: xgplayer seeks to `startTime` only once
 * the duration is known, and a plain media element refuses a `currentTime` write before its metadata
 * arrives. For a moment after construction the position is therefore 0 while the saved row says 30
 * minutes, and the first `timeupdate` — or a visitor who closes the overlay immediately — would write 0
 * over the row they came to continue.
 *
 * The clamping mirrors what the players do with the seek target: the library clamps the resume to the
 * real duration, so the target is the shorter of the two, and with no duration yet there is nothing to
 * compare against and holding on is the safe answer.
 *
 * ### Why a player should prefer `resumeReleased`
 *
 * This is a *position* comparison, so it can only say yes once the clock has actually moved. If a resume
 * seek never lands — a stream whose bytes stop arriving, an engine that drops the seek — the position
 * stays below the target and every report for the session is suppressed. `resumeReleased` is the
 * event-shaped half of the same decision, and the video player uses both.
 */
export function resumeLanded(startMs: number, positionMs: number | null, durationMs: number): boolean {
  if (startMs <= 0) {
    // Nothing was asked for, so there is nothing to wait for.
    return true;
  }
  if (positionMs === null || !Number.isFinite(positionMs)) {
    return false;
  }
  const target = Number.isFinite(durationMs) && durationMs > 0 ? Math.min(startMs, durationMs) : startMs;
  return positionMs + RESUME_LANDING_TOLERANCE_MS >= target;
}

/**
 * Whether the resume guard may come off, whichever way the evidence arrives.
 *
 * Two kinds of evidence end the wait, and a player passes them in as it sees them:
 *
 * - the position reached the target (`resumeLanded`, the fallback for a seek that landed silently);
 * - the element or library reported a `seeked` for the opening seek — the library's own resume seek
 *   fires it, so this is the reliable answer where a position comparison is a guess. A caller should only
 *   count a `seeked` that actually moved the clock: a seek that left the position at 0 when 30:00 was
 *   asked for is a seek that failed, and releasing there is exactly the write this guard exists to stop.
 *
 * A deliberate seek by the visitor is neither: it is not a resume, so the caller clears its flag outright.
 *
 * The `seeked` arm matters because of what the alternative costs: if a resume seek never lands, a guard
 * held on position alone silently suppresses **every** progress report for that session, and the
 * visitor loses the whole stretch they came to continue watching.
 */
export function resumeReleased(
  startMs: number,
  positionMs: number | null,
  durationMs: number,
  seeked: boolean = false,
): boolean {
  return seeked || resumeLanded(startMs, positionMs, durationMs);
}

/**
 * Everything one player needs to know about resuming, before any media element exists.
 *
 * One object is derived per file and then *shared* by everything that reads the saved row: the video
 * player hands it to `videoPlayerOptions` (which is what xgplayer is configured from), and both players
 * keep their report guard from it. Deriving the numbers separately at each of those call sites is how a
 * player ends up guarding a different position from the one it sought to, which is a silent data-loss bug
 * rather than a visible one.
 *
 * - `startMs` / `startSeconds`: where the file opens — `startMs` for the report guard and the audio
 *   element, `startSeconds` for xgplayer's `startTime`, which is in seconds;
 * - `lastReportedMs`: the position to treat as already saved, so reopening a file at 12:34 does not
 *   immediately write 12:34 back over itself — the first *new* stretch of watching is what earns a
 *   request. `null` means nothing has been reported, which is not the same as 0;
 * - `awaitingResume`: whether a report must wait for the opening seek to land at all.
 */
export interface PlayerResume {
  startMs: number;
  startSeconds: number;
  lastReportedMs: number | null;
  awaitingResume: boolean;
}

/** The resume state for a freshly opened file. See {@link PlayerResume}. */
export function playerResume(progress: Progress | null): PlayerResume {
  const startMs = resumePosition(progress);
  return {
    startMs,
    startSeconds: startMs / 1000,
    lastReportedMs: progress === null ? null : startMs,
    awaitingResume: startMs > 0,
  };
}

/**
 * The short label for a card's progress bar: `已看 42%`, or `""` for nothing to show.
 *
 * Empty rather than `已看 0%` for a file with no saved row, and for one whose duration the drive does
 * not know — a 0% bar next to a live stream would claim "not started", which is not something the
 * data supports. The caller skips the whole bar on `""`.
 */
export function progressLabel(progress: Progress | null): string {
  if (progress === null || !Number.isFinite(progress.durationMs) || progress.durationMs <= 0) {
    return "";
  }
  return `已看 ${progressPercent(progress)}%`;
}

/**
 * The label for the overlay's caption: `已观看 42%`, or `""` when nothing is saved.
 *
 * The longer form because it stands alone in a header rather than sitting under a file name, where
 * 已看 would be ambiguous next to a size and a date.
 */
export function watchedLabel(progress: Progress | null): string {
  if (progress === null || !Number.isFinite(progress.durationMs) || progress.durationMs <= 0) {
    return "";
  }
  return `已观看 ${progressPercent(progress)}%`;
}
