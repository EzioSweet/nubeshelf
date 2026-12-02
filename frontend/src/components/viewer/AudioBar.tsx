import { createEffect, createMemo, createSignal, on, onCleanup, Show, type JSX } from "solid-js";

import { streamUrl } from "../../api/preview";
import { formatClock } from "../../lib/format";
import styles from "./AudioBar.module.scss";

export interface AudioBarProps {
  /** The track to play, as a drive path. */
  path: string;
  /** What to call it in the bar. */
  name: string;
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
 * No progress reporting here — that is Task 19's (`positionMs`/`durationMs` plus the resume wiring).
 * This component reads the media element and writes nothing but its own UI state.
 */
export function AudioBar(props: AudioBarProps): JSX.Element {
  const [playing, setPlaying] = createSignal(false);
  const [current, setCurrent] = createSignal(0);
  const [total, setTotal] = createSignal<number | null>(null);
  const [failed, setFailed] = createSignal(false);
  let media: HTMLAudioElement | undefined;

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
      },
    ),
  );

  /**
   * Pause on teardown, explicitly.
   *
   * Removing a playing `<audio>` from the document is *specified* to pause it, but the user agent is
   * allowed to delay that until it is no longer visible — which is exactly the case here, since the bar
   * is removed while the page is on screen. So the bar does not rely on it: closing a preview, or moving
   * to another track, stops the sound in the same tick.
   */
  onCleanup(() => {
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
    media.currentTime = (value / 100) * end;
    setCurrent(media.currentTime);
  }

  return (
    <div class={styles.bar}>
      <audio
        ref={media}
        src={streamUrl(props.path)}
        preload="metadata"
        onPlay={() => setPlaying(true)}
        onPause={() => setPlaying(false)}
        onEnded={() => setPlaying(false)}
        onLoadedMetadata={(event) => setTotal(event.currentTarget.duration)}
        onDurationChange={(event) => setTotal(event.currentTarget.duration)}
        onTimeUpdate={(event) => setCurrent(event.currentTarget.currentTime)}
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

      <button class={styles.close} type="button" onClick={() => props.onClose()} title="关闭（Esc）">
        关闭
      </button>
    </div>
  );
}
