import { createEffect, createMemo, createSignal, on, onCleanup, Show, type JSX } from "solid-js";

import { downloadUrl, streamUrl } from "../../api/preview";
import { FavoriteButton } from "../FavoriteButton";
import { formatClock } from "../../lib/format";
import {
  finishedReport,
  playerResume,
  reportGate,
  reportProgress,
  resumeReleased,
  resumeSeekTargetSeconds,
} from "../../stores/progress";

import type { ItemSnapshot, Progress } from "../../types";
import styles from "./AudioBar.module.scss";

export interface AudioBarProps {
  /** The track to play, as a drive path. */
  path: string;
  /** What to call it in the bar. */
  name: string;
  /**
   * The OneDrive item id, which is what `PUT /api/progress` is keyed by (spec §6.8).
   * `""` when the overlay has no listing entry to read one from; every report is then skipped.
   */
  itemId?: string;
  /** The position saved for this track, from the listing; `null` starts from the beginning. */
  progress?: Progress | null;
  /**
   * Whether this browser holds an admin session — `PUT /api/progress` requires one (spec §5.4).
   *
   * Every report is skipped without it rather than sent and refused, for the same reason the video player
   * skips them: a 401 per ten seconds of listening is a console warning and nothing else.
   */
  adminAuthenticated: boolean;
  /** The snapshot the heart writes, so the bar can offer 收藏 like every other preview can. */
  snapshot?: ItemSnapshot | null;
  /** Closes the preview — the view removes the query parameter. */
  onClose: () => void;
}

/**
 * 音频播放条 (spec §7.3) — a strip pinned to the bottom of the window.
 *
 * Deliberately not xgplayer: an audio file needs nothing the library is for, and a bar that has to sit
 * beside a live file listing should be as small as it can be. So this is a plain `<audio>` with the
 * four controls a listener actually reaches for — play/pause, a seek bar, the time, and close.
 *
 * The bar is the *only* thing the overlay draws for an audio file: the page behind stays usable, which
 * is the point of a bar rather than a modal.
 *
 * ### 续播与上报 (spec §7.3)
 *
 * The same rules the video player follows, against a media element rather than a library: start from
 * the saved position, report every ten seconds while playing plus on pause and on close, and report
 * `{positionMs: duration}` at the end so the server drops the row.
 *
 * Resume is a `currentTime` assignment on `loadedmetadata`, because a media element that has not read
 * its metadata refuses a `currentTime` write (it is clamped to 0, or throws in some engines). Two flags
 * come out of that, and they answer different questions:
 *
 * - `resumeSeekPending`: has the opening seek been issued at all? It is what stops a second
 *   `loadedmetadata` — a reload, a codec fallback, a `src` change — from yanking a listener back to the
 *   start mid-track;
 * - `awaitingResume`: may a position be reported yet? Every report goes through `resumeReleased`, the
 *   same tested predicate the video player uses, so the answer is arithmetic (has the clock reached the
 *   seek target?) rather than a flag that trusts the write to have taken. A media element that silently
 *   ignored the seek would otherwise report its own 0:00 over the position the listener came to continue.
 *
 * Teardown reports before pausing, and pausing before the element goes away: a media element removed
 * from the document keeps its `currentTime`, but the bar does not rely on the order — it flushes first
 * and stops the sound second.
 */
export function AudioBar(props: AudioBarProps): JSX.Element {
  const [playing, setPlaying] = createSignal(false);
  const [current, setCurrent] = createSignal(0);
  const [total, setTotal] = createSignal<number | null>(null);
  const [failed, setFailed] = createSignal(false);
  let media: HTMLAudioElement | undefined;
  /** The last position sent, in milliseconds; `null` until the first report goes out. */
  let lastReportedMs: number | null = null;
  /** Where this track starts, in milliseconds, from the saved row. */
  let startMs = 0;
  /** Whether the opening seek still has to be issued. See `onLoadedMetadata`. */
  let resumeSeekPending = false;
  /** Whether a report must still wait for that seek to land. See `resumePending`. */
  let awaitingResume = false;

  /**
   * Puts the reporting state back to "a fresh track".
   *
   * The saved position counts as already reported, so reopening a track at 3:21 does not immediately write
   * 3:21 back over itself; the first *new* stretch of listening is what deserves a request. And nothing may
   * be reported until the opening seek has landed, or the element's first `timeupdate` at 0:00 would
   * overwrite the position the listener came to continue. All three come from `playerResume`, which is
   * what the video player is built from too, so the two players cannot disagree about the rule.
   */
  function resetForTrack(): void {
    const resume = playerResume(props.progress ?? null);
    startMs = resume.startMs;
    resumeSeekPending = resume.awaitingResume;
    awaitingResume = resume.awaitingResume;
    lastReportedMs = resume.lastReportedMs;
  }

  resetForTrack();

  // A new path is a new attempt: the old failure must not stick to the next track. The view re-creates
  // this component whenever the preview moves (a keyed `Show`), so this is belt-and-braces for any caller
  // that reuses the bar in place — the `<audio src>` itself updates reactively either way.
  createEffect(
    on(
      () => props.path,
      () => {
        setFailed(false);
        setCurrent(0);
        setTotal(null);
        setPlaying(false);
        resetForTrack();
      },
    ),
  );

  /** Milliseconds from the element, or `null` while it has nothing to give. */
  function positionMs(): number | null {
    if (!media) {
      return null;
    }
    return Number.isFinite(media.currentTime) ? Math.round(media.currentTime * 1000) : null;
  }

  /** The same for the length; 0 for a stream whose duration never arrives (Infinity). */
  function durationMs(): number {
    const end = media?.duration;
    return end !== undefined && Number.isFinite(end) && end > 0 ? Math.round(end * 1000) : 0;
  }

  /**
   * Whether the resume guard is still up, given where the element's clock is now.
   *
   * The same decision the video player makes, through the same tested predicate: the guard comes off when
   * the position has reached the seek target (clamped to the length the element reported). What that buys
   * over a flag cleared when the seek was *issued* is the failure case — a media element that ignored or
   * clamped the write away from the target keeps every report held rather than saving its own 0:00 over
   * the row the listener came to continue.
   *
   * No `seeked` evidence here: the bar seeks the element itself, so the position is the whole answer, and
   * `resumeReleased`'s position arm is what runs.
   */
  function resumePending(): boolean {
    if (!awaitingResume) {
      return false;
    }
    const landed = resumeReleased(startMs, positionMs(), durationMs());
    if (landed) {
      awaitingResume = false;
    }
    return !landed;
  }

  /** One report, if the resume has landed and `reportGate` says the position is worth a request. */
  function report(force: boolean): void {
    // A public visitor's report would be answered 401 — the write is admin-only (spec §5.4) — and this runs
    // on every `timeupdate`, so sending it would log a warning every ten seconds of listening and save
    // nothing.
    if (!props.adminAuthenticated) {
      return;
    }
    const at = positionMs();
    if ((props.itemId ?? "") === "" || at === null) {
      return;
    }
    // Still holding: the opening seek may not have landed, so this position could be the element's zero
    // rather than the listener's place in the file.
    if (resumePending()) {
      return;
    }
    if (!reportGate(lastReportedMs, at, force)) {
      return;
    }
    lastReportedMs = at;
    void reportProgress(props.itemId ?? "", at, durationMs());
  }

  /** The end of the track: the duration as the position, which is the pair the server deletes on. */
  function reportFinished(): void {
    // The completion report is the same admin-only write, and the same 401 for anyone else.
    if (!props.adminAuthenticated) {
      return;
    }
    const done = finishedReport(durationMs());
    const itemId = props.itemId ?? "";
    if (itemId === "" || done === null) {
      return;
    }
    resumeSeekPending = false;
    awaitingResume = false;
    if (lastReportedMs === done.positionMs) {
      // A user agent allowed to fire `pause` on the way into the ended state would otherwise send the same
      // completion twice. The server's delete is idempotent, but a request is not free.
      return;
    }
    lastReportedMs = done.positionMs;
    void reportProgress(itemId, done.positionMs, done.durationMs);
  }

  /**
   * Pause on teardown, explicitly — and after the last report.
   *
   * Removing a playing `<audio>` from the document is *specified* to pause it, but the user agent is
   * allowed to delay that until it is no longer visible — which is exactly the case here, since the bar
   * is removed while the page is on screen. So the bar does not rely on it: closing a preview, or moving
   * to another track, stops the sound in the same tick.
   */
  onCleanup(() => {
    report(true);
    media?.pause();
  });

  const elapsed = createMemo(() => formatClock(current()));
  const length = createMemo(() => formatClock(total()));
  /** 0–100 for the range input; an unknown duration leaves the bar empty rather than lying. */
  const percent = createMemo(() => {
    const end = total();
    if (end === null || end === 0 || !Number.isFinite(end)) {
      return 0;
    }
    return Math.min(100, Math.max(0, (current() / end) * 100));
  });

  /**
   * The filled/unfilled split, painted as an inline gradient.
   *
   * A native range input has no pseudo-element for "how far along" — only WebKit's `::-webkit-slider-*`
   * set, and no standard one at all — so the two colours have to come from the value. Both are tokens,
   * so this is still the theme's palette, and it is the same pairing the video skin is overridden to.
   */
  const fill = createMemo(() => {
    const at = percent();
    return { background: `linear-gradient(to right, var(--accent) ${at}%, var(--track) ${at}%)` };
  });

  function toggle(): void {
    if (!media) {
      return;
    }
    if (media.paused) {
      // A rejected play() is a browser policy (autoplay without a gesture) or a dead source; either
      // way the bar should say so rather than show a play icon on silent speakers.
      void media.play().catch(() => setFailed(true));
    } else {
      media.pause();
    }
  }

  function seek(event: Event): void {
    const value = Number((event.currentTarget as HTMLInputElement).value);
    const end = total();
    if (!media || end === null || end === 0 || !Number.isFinite(value)) {
      return;
    }
    // A deliberate seek is no longer a resume, whatever the element does next.
    resumeSeekPending = false;
    awaitingResume = false;
    media.currentTime = (value / 100) * end;
    setCurrent(media.currentTime);
  }

  /**
   * 续播: the first metadata read is the first moment a `currentTime` write is honoured.
   *
   * Guarded by `resumeSeekPending` so a later `loadedmetadata` — a reload, a codec fallback, a `src`
   * change — cannot drag a listener back to where the track opened. The target is clamped to the length the
   * element just reported, not only to the length the saved row claims (`resumeSeekTargetSeconds`).
   *
   * It does *not* clear the report guard: `awaitingResume` comes down only when the clock says the seek
   * landed, which is `resumePending`'s job.
   */
  function onLoadedMetadata(event: Event): void {
    const element = event.currentTarget as HTMLAudioElement;
    setTotal(element.duration);
    if (!resumeSeekPending) {
      return;
    }
    resumeSeekPending = false;
    element.currentTime = resumeSeekTargetSeconds(startMs, element.duration);
    setCurrent(element.currentTime);
    // The opening position is already what the server has, so it counts as reported without a request.
    lastReportedMs = Math.round(element.currentTime * 1000);
  }

  return (
    <div class={styles.bar}>
      <audio
        ref={media}
        src={streamUrl(props.path)}
        preload="metadata"
        onPlay={() => setPlaying(true)}
        onPause={() => {
          setPlaying(false);
          // 暂停时上报 (spec §7.3). The element has already stopped, so its clock is the position.
          report(true);
        }}
        onEnded={() => {
          setPlaying(false);
          reportFinished();
        }}
        onLoadedMetadata={onLoadedMetadata}
        onDurationChange={(event) => setTotal(event.currentTarget.duration)}
        onTimeUpdate={(event) => {
          setCurrent(event.currentTarget.currentTime);
          // 每 10 秒 (spec §7.3). The gate is what makes a 4 Hz event into one request per ten seconds.
          report(false);
        }}
        onError={() => setFailed(true)}
      />

      <span class={styles.name} title={props.path}>
        {props.name}
      </span>

      <button class={styles.play} type="button" onClick={toggle} title={playing() ? "暂停" : "播放"}>
        {playing() ? "⏸" : "▶"}
      </button>

      <span class={styles.time}>{elapsed() || "0:00"}</span>
      <input
        class={styles.seek}
        type="range"
        min={0}
        max={100}
        step={0.1}
        value={percent()}
        style={fill()}
        onInput={seek}
        aria-label="播放进度"
        disabled={total() === null}
      />
      <span class={styles.time}>{length() || "--:--"}</span>

      <Show when={failed()}>
        <span class={styles.error} role="status">
          无法播放
        </span>
      </Show>

      {/* The same heart the framed overlay offers — for audio, this bar *is* the preview. */}
      <Show when={props.snapshot} keyed>
        {(snapshot) => <FavoriteButton snapshot={snapshot} />}
      </Show>
      {/* The same 下载 the framed overlay offers, for the same reason: this bar is the only preview an
          audio file gets, so without it a track would be unplayable-but-undownloadable. */}
      <a
        class={styles.download}
        href={downloadUrl(props.path)}
        download=""
        title="下载（保留原始文件名）"
        aria-label={`下载 ${props.name}`}
      >
        下载
      </a>
      <button class={styles.close} type="button" onClick={() => props.onClose()} title="关闭（Esc）">
        关闭
      </button>
    </div>
  );
}
