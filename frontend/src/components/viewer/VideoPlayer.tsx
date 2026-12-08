import { createSignal, onCleanup, onMount, Show, type JSX } from "solid-js";

import { videoPlayerOptions } from "./playerOptions";
import {
  finishedReport,
  playerResume,
  reportGate,
  reportProgress,
  resumeReleased,
} from "../../stores/progress";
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
  /**
   * Whether this browser holds an admin session — `PUT /api/progress` requires one (spec §5.4).
   *
   * Every report is skipped without it rather than sent and refused: the write is a background save on a
   * media pipeline, so a 401 costs a console warning every ten seconds of watching and saves nothing, while
   * a public visitor has no position the server would ever have stored for them anyway.
   */
  adminAuthenticated: boolean;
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
      {(path) => (
        <PlayerInstance
          path={path}
          itemId={props.itemId ?? ""}
          progress={props.progress ?? null}
          adminAuthenticated={props.adminAuthenticated}
        />
      )}
    </Show>
  );
}

/** One xgplayer instance, tied to exactly one file. Unmounting it is what destroys the player. */
function PlayerInstance(props: {
  path: string;
  itemId: string;
  progress: Progress | null;
  adminAuthenticated: boolean;
}): JSX.Element {
  const [failed, setFailed] = createSignal(false);
  let host: HTMLDivElement | undefined;
  let player: InstanceType<typeof Player> | undefined;
  /** Where this file starts, how much of it counts as already saved, and whether to wait for the seek. */
  const resume = playerResume(props.progress);
  const { startMs } = resume;
  /**
   * Whether the resume seek has landed yet.
   *
   * The reason this exists is a data-loss window: xgplayer seeks to `startTime` only once the duration is
   * known (on `loadeddata`, or `durationchange` after that), so for a moment after construction the player
   * reports a position of 0 while the saved position is, say, 30 minutes. Without this flag the first
   * `timeupdate` — or a visitor who closes the overlay immediately — would write 0 over the row they came
   * to continue.
   *
   * It is cleared by an event rather than only by a position: the library's own resume seek fires `seeked`
   * (`_seekToStartTime` assigns `currentTime`, the media element then emits `seeked`, and `MediaProxy`
   * forwards every name in `VIDEO_EVENTS`, which includes it). A guard held on the position alone would
   * suppress *every* report for the session if that seek never landed — a stream whose bytes stop
   * arriving, an engine that drops a seek while paused — and the visitor would lose the whole stretch they
   * came to continue watching, silently. `resumeReleased` takes both kinds of evidence.
   */
  let awaitingResume = resume.awaitingResume;
  /**
   * The last position sent, in milliseconds; `null` until the first report goes out.
   *
   * Closure state rather than a signal: nothing renders it, and a reactive read inside a `timeupdate`
   * handler would rebuild the player's listener graph for a number no one displays. It starts at the
   * resume point, which is what stops a reopened file from writing its own saved position back.
   */
  let lastReportedMs = resume.lastReportedMs;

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
   * Whether the resume guard is still up, given what the player reports now.
   *
   * `seeked` says a seek just completed. The library's own resume seek fires `seeked`, so the event is the
   * reliable answer — but only when the element actually moved: a `seeked` that leaves the position at 0
   * when we asked for 30:00 is a seek that did *not* land, and releasing there would write 0 over the very
   * row the guard exists to protect. (A resume target of 0 never needs the guard at all, so this cannot
   * mistake "landed at the start" for "failed".)
   *
   * Both kinds of evidence go through `resumeReleased`, which is tested; a guard held on the position alone
   * would silently suppress **every** report for the session if the seek never landed.
   */
  function resumePending(seeked: boolean): boolean {
    if (!awaitingResume) {
      return false;
    }
    const at = positionMs();
    const landed = resumeReleased(startMs, at, durationMs(), seeked && at !== 0);
    if (landed) {
      awaitingResume = false;
    }
    return !landed;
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
  function report(force: boolean, seeked: boolean = false): void {
    // A public visitor's report would be answered 401 — the write is admin-only (spec §5.4) — and this runs
    // on every `timeupdate`, so sending it would log a warning every ten seconds of watching and save
    // nothing. Skipped before the clocks are read: there is no position to lose.
    if (!props.adminAuthenticated) {
      return;
    }
    const at = positionMs();
    if (props.itemId === "" || at === null) {
      return;
    }
    // Still holding: the opening seek may not have landed, so this position could be the player's zero
    // rather than the visitor's place in the file.
    if (resumePending(seeked)) {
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
    // The completion report is the same admin-only write, and the same 401 for anyone else.
    if (!props.adminAuthenticated) {
      return;
    }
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
      // Built by `playerOptions.ts` rather than written out here, so that the resume number a test can
      // actually read is the same one the library is handed — and it is handed the *same* `PlayerResume`
      // this component guards on, so the seek target and the report guard cannot disagree. See that file
      // for what each option is for.
      player = new Player(videoPlayerOptions(host, props.path, resume));
    } catch {
      // A browser without the media support xgplayer needs must not take the overlay down with it.
      setFailed(true);
      return;
    }

    const events = Player.Events;
    player.on(events.TIME_UPDATE, () => report(false));
    player.on(events.PAUSE, () => report(true));
    // A seek is a position worth saving — and, for the library's own opening seek, the evidence that the
    // resume landed. See `resumePending`.
    player.on(events.SEEKED, () => report(true, true));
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
