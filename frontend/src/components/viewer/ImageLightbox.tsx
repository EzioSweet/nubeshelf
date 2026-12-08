import { createEffect, createSignal, on, Show, type JSX } from "solid-js";

import { streamUrl } from "../../api/preview";
import styles from "./ImageLightbox.module.scss";

export interface ImageLightboxProps {
  /** The image to show, as a drive path. */
  path: string;
  /** Steps to the previous image in this directory; omitted when there is nowhere to go. */
  onPrev?: () => void;
  /** Steps to the next image in this directory. */
  onNext?: () => void;
}

/**
 * 图片灯箱 — one image, centred, with the arrows that page through the directory.
 *
 * The picture comes from `/api/stream`, the same endpoint playback uses: in the default `redirect`
 * mode the browser fetches it straight from Microsoft's CDN, and in `proxy` mode the server relays the
 * bytes. Either way the URL is built by `apiUrl`, because a drive path carries `#`, `%` and Chinese and
 * an unescaped `#` would truncate it into a fragment.
 *
 * The arrows are the shell's business, not this component's: it is handed `onPrev`/`onNext` and knows
 * nothing about the listing. That keeps the sequence rule (`nextImage`) in one place and lets the same
 * buttons serve the keyboard.
 *
 * A failed load is stated as a fact rather than left as a broken-image icon. An `<img>` cannot read the
 * response body, so the reason — a locked folder, a deleted file, an expired CDN link — is not
 * available here; the copy says what the visitor can act on (关闭重试) instead of inventing a cause.
 */
export function ImageLightbox(props: ImageLightboxProps): JSX.Element {
  const [failed, setFailed] = createSignal(false);

  // A new path is a new attempt: the old failure must not stick to the next image.
  createEffect(
    on(
      () => props.path,
      () => setFailed(false),
    ),
  );

  return (
    <div class={styles.box}>
      <Show when={!failed()} fallback={<p class={styles.error}>图片无法加载，可能是目录已加锁或文件已删除。</p>}>
        <img class={styles.image} src={streamUrl(props.path)} alt={props.path} onError={() => setFailed(true)} />
      </Show>

      <Show when={props.onPrev}>
        <button
          class={`${styles.arrow} ${styles.prev}`}
          type="button"
          onClick={() => props.onPrev?.()}
          title="上一张（←）"
        >
          ‹
        </button>
      </Show>
      <Show when={props.onNext}>
        <button
          class={`${styles.arrow} ${styles.next}`}
          type="button"
          onClick={() => props.onNext?.()}
          title="下一张（→）"
        >
          ›
        </button>
      </Show>
    </div>
  );
}
