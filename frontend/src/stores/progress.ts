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
 * the conversion is `resumeSeconds`'s and the caller's business, never implicit.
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
import type { Progress } from "../types";

/** The interval the spec names for a progress report while playing (spec §7.3). */
export const REPORT_INTERVAL_MS = 10_000;

/**
 * Saves a position, and refuses to make noise when it cannot.
 *
 * The id is the OneDrive item id, not a path (spec §6.8) — a rename keeps the position attached to
 * the file rather than to its name.
 *
 * Failures are deliberately swallowed. A progress report is a background write on a media pipeline:
 * a 401 (the site session expired mid-film) or a 502 from the store must not pause playback, paint an
 * error over a working video, or reject an unhandled promise. The next report tries again, and the
 * worst outcome is that this stretch of watching is not remembered.
 */
export function reportProgress(itemId: string, positionMs: number, durationMs: number): Promise<unknown> {
  if (itemId === "") {
    // The backend answers 400 for an empty id; there is nothing to save, so there is nothing to try.
    return Promise.resolve(null);
  }
  return putProgress(itemId, positionMs, durationMs).catch(() => null);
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

/** `resumePosition` in the seconds a media element or xgplayer wants. */
export function resumeSeconds(progress: Progress | null): number {
  return resumePosition(progress) / 1000;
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
