import { createSignal, onCleanup, onMount, Show, type JSX } from "solid-js";

import { streamUrl } from "../../api/preview";
import { finishedReport, reportGate, reportProgress, resumeSeconds } from "../../stores/progress";
import type { Progress } from "../../types";
import styles from "./VideoPlayer.module.scss";

// xgplayer's own skin, imported once for the whole app. The module below overrides its colours with
// the design tokens (spec §7.4: 不自起一套视觉), so this stays the library's default sheet rather than
// a hand-picked subset that would drift on the next upgrade.
import "xgplayer/dist/index.min.css";

// The default export is the *preset* player: `Player` from `xgplayer` is the bare engine, while the
// default carries the stock plugin set (play, time, progress, volume, fullscreen, loading, error).
// Importing the preset is what makes a bare `new Player({url, el})` produce a usable control bar.
import Player from "xgplayer";

export interface VideoPlayerProps {
  /** The video to play, as a drive path. */
  path: string;
  /**
   * The OneDrive item id, which is what `PUT /api/progress` is keyed by (spec §6.8).
   *
   * `""` when the overlay has no listing entry to read one from — a deep link into a directory whose
   * listing never arrived. Every report is then skipped rather than sent against a made-up key.
   */
  itemId?: string;
  /** The position saved for this item, from the listing; `null` starts from the beginning. */
  progress?: Progress | null;
}

/**
 * 视频播放 — xgplayer inside the overlay.
 *
 * The URL is `/api/stream`, the endpoint that supports `Range` in proxy mode (seeking) and 302s to the
 * CDN in redirect mode. Nothing is appended by hand: `streamUrl` encodes the path through
 * `URLSearchParams`, which is the only spelling that survives a name containing `#`, `%` or Chinese.
 *
 * ### The lifecycle, which is the whole risk of this component
 *
 * xgplayer owns a `<video>` element, timers, and `document`-level listeners (its keyboard plugin binds
 * on `document`). A player that is not destroyed keeps playing after its overlay is gone — audible,
 * invisible, and unrecoverable short of a reload. So:
 *
 * - the instance is created in `onMount`, against a `ref` div this component owns;
 * - `player.destroy()` runs in `onCleanup`, which Solid calls on unmount;
 * - switching files **re-creates** the component (the keyed `Show` below), so `onCleanup` runs first.
 *   That is deliberate rather than `player.switchUrl`: a fresh instance is the only state in which no
 *   timer, listener, or media element from the previous file can survive. Verified in a browser —
 *   switching from a playing video leaves exactly one `<video>` in the document, and the old one paused.
 *
 * `destroy()` also pauses and mutes the media before dropping it, so a switch cannot leave a second
 * audio track running.
 *
 * A media error (an undecodable file, a refused stream) is not handled here: xgplayer's own error
 * plugin paints it in the player, in Chinese, with a retry. The `failed` branch below covers only the
 * rarer case of the constructor itself throwing — a browser too old for what xgplayer needs.
 *
 * ### 续播与上报 (spec §7.3)
 *
 * Resume uses xgplayer's own `startTime` option (seconds). It is the library's supported path rather
 * than a hand-rolled `loadedmetadata` handler: `player.js` stores it as `__startTime` and seeks once
 * the duration is known — on `loadeddata`, or on `durationchange` if the duration has not arrived yet
 * — which is exactly the timing a `currentTime` assignment would have to reimplement, and gets the
 * clamping to the real duration for free.
 *
 * Reporting reads `player.currentTime`/`player.duration` (both in seconds) and hands the numbers to
 * `stores/progress.ts`, which decides whether they are worth sending: every ten seconds while playing,
 * plus on pause and on teardown. At the end of a file the report is `{positionMs: duration, durationMs:
 * duration}`, the only pair the backend reads as "watched" — a `durationMs: 0` report would be *stored*
 * as a live stream instead of deleting the row.
 *
 * The teardown report is sent **before** `destroy()`, and that ordering is load-bearing: `MediaProxy
 * .destroy()` sets `_currentTime = 0`, so a position read afterwards is always zero, and every close
 * would save 0:00 over the position the visitor actually reached.
 */
export function VideoPlayer(props: VideoPlayerProps): JSX.Element {
  return (
    <Show when={props.path} keyed>
      {(path) => <PlayerInstance path={path} itemId={props.itemId ?? ""} progress={props.progress ?? null} />}
    </Show>
  );
}

/** One xgplayer instance, tied to exactly one file. Unmounting it is what destroys the player. */
function PlayerInstance(props: { path: string; itemId: string; progress: Progress | null }): JSX.Element {
  const [failed, setFailed] = createSignal(false);
  let host: HTMLDivElement | undefined;
  let player: InstanceType<typeof Player> | undefined;
  /**
   * The last position sent, in milliseconds; `null` until the first report goes out.
   *
   * Closure state rather than a signal: nothing renders it, and a reactive read inside a `timeupdate`
   * handler would rebuild the player's listener graph for a number no one displays.
   */
  let lastReportedMs: number | null = null;
  /** Where this file starts, in milliseconds, from the saved row (clamped to the saved duration). */
  const startSeconds = resumeSeconds(props.progress);
  const startMs = Math.round(startSeconds * 1000);
  /**
   * Whether the resume seek has landed yet.
   *
   * The reason this exists is a data-loss window: xgplayer seeks to `startTime` only once the duration
   * is known (on `loadeddata`, or `durationchange` after that), so for a moment after construction the
   * player reports a position of 0 while the saved position is, say, 30 minutes. Without this flag the
   * first `timeupdate` — or a visitor who closes the overlay immediately — would write 0 over the row
   * they came to continue.
   */
  let awaitingResume = startMs > 0;

  /** Whether the player has reached the position it was told to start from. */
  function resumeLanded(): boolean {
    if (!awaitingResume) {
      return true;
    }
    const at = positionMs();
    if (at === null) {
      return false;
    }
    // The library clamps the seek to the real duration, so the target is the shorter of the two; with no
    // duration yet there is nothing to compare against, and holding on is the safe answer.
    const end = durationMs();
    const target = end > 0 ? Math.min(startMs, end) : startMs;
    if (at + 50 >= target) {
      awaitingResume = false;
    }
    return !awaitingResume;
  }

  /** Milliseconds from the player, or `null` when it has nothing to give. */
  function positionMs(): number | null {
    if (!player) {
      return null;
    }
    const at = player.currentTime;
    return Number.isFinite(at) ? Math.round(at * 1000) : null;
  }

  /** The same for the length; 0 or NaN while the metadata has not arrived. */
  function durationMs(): number {
    if (!player) {
      return 0;
    }
    const end = player.duration;
    return Number.isFinite(end) && end > 0 ? Math.round(end * 1000) : 0;
  }

  /**
   * One report, if `reportGate` says it is worth a request.
   *
   * `force` is the pause/close flag: those two moments always flush, however little time has passed,
   * because they are when a position is most likely to be lost. A position identical to the last one
   * sent never flushes — pausing where you already are is not news, and the server would store the
   * same row again.
   *
   * The duration is read at the moment of the report rather than passed in: a live stream's length can
   * arrive after the first tick, and a report built from a stale 0 would be stored as "no completion
   * signal" instead of the position it means to save.
   */
  function report(force: boolean): void {
    const at = positionMs();
    if (props.itemId === "" || at === null || !resumeLanded()) {
      return;
    }
    if (!reportGate(lastReportedMs, at, force)) {
      return;
    }
    lastReportedMs = at;
    void reportProgress(props.itemId, at, durationMs());
  }

  /**
   * The end of the file: report the duration as the position, which is what makes the server drop the
   * row. `finishedReport` returns `null` for an unknown duration — better to leave the row alone than
   * to store a fake completion for a stream whose length we never learned.
   */
  function reportFinished(): void {
    if (props.itemId === "") {
      return;
    }
    const done = finishedReport(durationMs());
    if (done === null) {
      return;
    }
    awaitingResume = false;
    if (lastReportedMs === done.positionMs) {
      // A file that ends in a browser that fires `pause` just before `ended` (the HTML spec lets a UA do
      // exactly that) would otherwise send the same completion twice: the pause flush already reported
      // the duration as the position, and the server's delete is idempotent but not free.
      return;
    }
    lastReportedMs = done.positionMs;
    void reportProgress(props.itemId, done.positionMs, done.durationMs);
  }

  onMount(() => {
    if (!host) {
      return;
    }
    try {
      player = new Player({
        el: host,
        url: streamUrl(props.path),
        // Fills the overlay's stage; the stage owns the max size, so the video never pushes the page.
        width: "100%",
        height: "100%",
        // No autoplay: the visitor clicked a card, not "play next". Resume still applies — xgplayer
        // seeks to `startTime` as soon as the duration is known, whether or not playback ever starts.
        autoplay: false,
        // 续播 (spec §7.3). Seconds, which is what the option takes; `resumeSeconds` clamps the saved
        // position to the saved duration so a stale row cannot seek past the end.
        startTime: startSeconds,
        // The stock skin's red progress bar and control colours are replaced by the tokens in the
        // module stylesheet; `commonStyle` is the JS-side half of the same override, since xgplayer
        // writes those three colours **inline** on the progress elements and CSS cannot beat an inline
        // style. (A CSS custom property is legal here: the inline value is resolved by the browser.)
        commonStyle: {
          progressColor: "var(--track)",
          playedColor: "var(--accent)",
          cachedColor: "var(--surface-hover)",
          volumeColor: "var(--accent)",
        },
        // The two stock extras this UI must not offer: a save button (the drive is read-only by design,
        // and `/api/stream?download=1` is not wired to anything here) and a screenshot of someone's
        // video. Picture-in-picture stays: it is the one control that helps a single-window drive.
        download: false,
        screenShot: false,
        pip: true,
        // The player keeps its own shortcuts (space, ← / to seek, volume) while it has focus. Escape is
        // the exception: the overlay intercepts it in the capture phase before the player sees it, so
        // Esc always closes the preview — including out of fullscreen, where the player would otherwise
        // have tried to exit on its own.
        keyShortcut: true,
        lang: "zh-cn",
      });
    } catch {
      // A browser without the media support xgplayer needs must not take the overlay down with it.
      setFailed(true);
      return;
    }

    // The saved position counts as already reported: reopening a file at 12:34 must not immediately
    // write 12:34 back over itself, and the first *new* stretch of watching is what deserves a request.
    lastReportedMs = props.progress === null ? null : startMs;

    const events = Player.Events;
    player.on(events.TIME_UPDATE, () => report(false));
    player.on(events.PAUSE, () => report(true));
    player.on(events.SEEKED, () => report(true));
    player.on(events.ENDED, () => {
      reportFinished();
    });
    // The position is worth saving even if the tab is thrown away rather than closed politely.
    document.addEventListener("visibilitychange", onHidden);
  });

  /** A hidden tab is a pause the visitor did not ask for; flush the position before it is lost. */
  function onHidden(): void {
    if (document.visibilityState === "hidden") {
      report(true);
    }
  }

  onCleanup(() => {
    document.removeEventListener("visibilitychange", onHidden);
    // The last report of the session, and it has to happen while the player still knows where it was:
    // `destroy()` zeroes its clock. See the lifecycle note above.
    report(true);
    // The one guaranteed teardown. Guarded because a constructor that threw leaves nothing to destroy,
    // and because `destroy()` itself returns early if the instance was already torn down elsewhere.
    try {
      player?.destroy();
    } catch {
      // Nothing a half-destroyed player can do on teardown is worth breaking the unmount path.
    }
    player = undefined;
  });

  return (
    <div class={styles.box}>
      <Show when={!failed()} fallback={<p class={styles.error}>视频无法播放。这个浏览器可能不支持该视频的编码格式。</p>}>
        <div ref={host} class={styles.player} />
      </Show>
    </div>
  );
}
