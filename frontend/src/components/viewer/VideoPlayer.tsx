import { createSignal, onCleanup, onMount, Show, type JSX } from "solid-js";

import { streamUrl } from "../../api/preview";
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
 */
export function VideoPlayer(props: VideoPlayerProps): JSX.Element {
  return (
    <Show when={props.path} keyed>
      {(path) => <PlayerInstance path={path} />}
    </Show>
  );
}

/** One xgplayer instance, tied to exactly one file. Unmounting it is what destroys the player. */
function PlayerInstance(props: { path: string }): JSX.Element {
  const [failed, setFailed] = createSignal(false);
  let host: HTMLDivElement | undefined;
  let player: InstanceType<typeof Player> | undefined;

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
        // No autoplay: the visitor clicked a card, not "play next". Task 19 adds resume, which will
        // want `startTime` here — deliberately left out rather than half-wired.
        autoplay: false,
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
    }
  });

  onCleanup(() => {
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
