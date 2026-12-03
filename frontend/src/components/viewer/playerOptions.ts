/**
 * The xgplayer options, built by a function rather than inline in the component.
 *
 * The resume wiring of spec §7.3 is one number — `startTime` — and the whole feature would pass its
 * tests if that number were dropped, mistyped, or taken from the wrong field: xgplayer accepts an
 * absent `startTime` by simply starting at 0, and no unit test looks at a player. So the options object
 * is built here, where a test can read it, and `VideoPlayer` hands the result straight to the library.
 * This is the same move the rest of this codebase makes — extract the decision, test the decision — and
 * it is the only part of the player wiring that a test can reach without a DOM.
 *
 * The library's own type is deliberately not imported here. `IPlayerOptions` comes from a deep module
 * of a package whose default export is a preset class, and pinning a shape this file does not assert on
 * would only mean that an xgplayer upgrade can break a test that checks our arithmetic.
 */

import { streamUrl } from "../../api/preview";
import type { PlayerResume } from "../../stores/progress";

/** The subset of the xgplayer config this app sets; the library accepts exactly these keys. */
export interface VideoPlayerOptions {
  el: HTMLElement;
  url: string;
  width: string;
  height: string;
  autoplay: boolean;
  /** Seconds. This is the resume: xgplayer seeks here once the duration is known. */
  startTime: number;
  commonStyle: {
    progressColor: string;
    playedColor: string;
    cachedColor: string;
    volumeColor: string;
  };
  download: boolean;
  screenShot: boolean;
  pip: boolean;
  keyShortcut: boolean;
  lang: string;
}

/**
 * The options for one file: the stream URL, the skin overrides, and the resume point.
 *
 * It takes the already-derived {@link PlayerResume} rather than the saved row, for two reasons. The first
 * is arithmetic: `startTime` is `resume.startSeconds` — the saved position clamped to the saved duration,
 * so a row left by a longer version of the same file cannot seek past the end of this one. The library
 * then clamps again against the *real* duration, which is the half of the job it does better than a
 * hand-rolled `loadedmetadata` handler would. The second is that the same object also sets the player's
 * report guard, so the position the player waits for and the position it seeks to cannot drift apart.
 */
export function videoPlayerOptions(el: HTMLElement, path: string, resume: PlayerResume): VideoPlayerOptions {
  return {
    el,
    url: streamUrl(path),
    // Fills the overlay's stage; the stage owns the max size, so the video never pushes the page.
    width: "100%",
    height: "100%",
    // No autoplay: the visitor clicked a card, not "play next". Resume still applies — xgplayer seeks
    // to `startTime` as soon as the duration is known, whether or not playback ever starts.
    autoplay: false,
    // 续播 (spec §7.3).
    startTime: resume.startSeconds,
    // The stock skin's red progress bar and control colours are replaced by the design tokens;
    // `commonStyle` is the JS-side half of that override, since xgplayer writes those colours **inline**
    // on the progress elements and CSS cannot beat an inline style. (A CSS custom property is legal
    // here: the inline value is resolved by the browser.)
    commonStyle: {
      progressColor: "var(--track)",
      playedColor: "var(--accent)",
      cachedColor: "var(--surface-hover)",
      volumeColor: "var(--accent)",
    },
    // The two stock extras this UI must not offer: a save button (the player would save from the CDN's
    // own URL, which loses the file name — 下载 lives in the overlay header instead, pointed at
    // `/api/stream?path=…&download=1`, where the backend sets `Content-Disposition`) and a screenshot of
    // someone's video. Picture-in-picture stays: it is the one control that helps a single-window drive.
    download: false,
    screenShot: false,
    pip: true,
    // The player keeps its own shortcuts (space, ← / to seek, volume) while it has focus. Escape is the
    // exception: the overlay intercepts it in the capture phase before the player sees it, so Esc always
    // closes the preview — including out of fullscreen, where the player would otherwise exit on its own.
    keyShortcut: true,
    lang: "zh-cn",
  };
}
