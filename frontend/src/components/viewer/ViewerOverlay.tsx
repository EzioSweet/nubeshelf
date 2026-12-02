import { createEffect, createMemo, createSignal, on, onCleanup, onMount, Match, Show, Switch, type JSX } from "solid-js";

import { AudioBar } from "./AudioBar";
import { LOADING, isFailed, isLoading, loadChunk, readyValue, type Chunk } from "./chunk";
import { ImageLightbox } from "./ImageLightbox";
import { PdfPreview } from "./PdfPreview";
import { TextPreview } from "./TextPreview";
import { imageSequence, nextImage } from "./imageNav";
import { findItem, itemPath, VIEWER_LABELS, viewerFor, viewerForPath, type ViewerKind } from "./preview";
import { displayName } from "../../lib/path";
import type { Item } from "../../types";
import type { VideoPlayerProps } from "./VideoPlayer";
import styles from "./ViewerOverlay.module.scss";

/** The component the deferred module exports — the only thing this shell needs from it. */
type VideoPlayerComponent = (props: VideoPlayerProps) => JSX.Element;

/**
 * The video player, fetched only when a video is actually opened.
 *
 * xgplayer is by far the largest thing this app ships — about 300 kB of JS and 37 kB of CSS, several
 * times the rest of the bundle together. Loading it on a visit that shows a folder of PDFs would tax
 * every page for a feature used occasionally, so the import is deferred and the bundler gives it its
 * own chunk (rsbuild splits it automatically once the import is dynamic).
 *
 * Written as a signal plus `onMount` rather than Solid's `lazy`/`Suspense` pair: `lazy` only swaps its
 * component in when the read happens inside a transition, and an overlay opened by a click is not one,
 * so the stock form rendered an empty stage in a real browser. A signal is the same idea with nothing
 * implicit about it — the module arrives, the signal changes, the player mounts.
 *
 * The signal holds a `Chunk`, i.e. all three of an import's outcomes, because *failed* is a state the
 * stage has to be able to show. A dynamic import rejects for ordinary reasons — a redeploy changes the
 * hashed filenames, so a tab opened before it 404s on the chunk it was told to fetch; a connection
 * drops; a CDN is blocked. A `void import(…).then(set)` would swallow that as an unhandled rejection
 * and leave 播放器加载中… on screen with no way out but a reload, which reads as a hung app rather than a
 * missing file. `loadChunk` turns the rejection into `FAILED`, and the copy below says what happened.
 */
function DeferredVideoPlayer(props: VideoPlayerProps): JSX.Element {
  const [chunk, setChunk] = createSignal<Chunk<VideoPlayerComponent>>(LOADING);

  onMount(() => {
    // The literal `import()` stays here — that is what the bundler looks for to split a chunk; the
    // helper only decides what its outcome means. It cannot reject, so nothing needs a `.catch`.
    void loadChunk(async () => (await import("./VideoPlayer")).VideoPlayer).then(setChunk);
  });

  // A `Switch`, because the three states are exclusive: a spinner and a failure notice must never both
  // be on screen, and `FAILED` must not read as "still waiting".
  return (
    <Switch>
      <Match when={readyValue(chunk())} keyed>
        {(Player) => <Player path={props.path} />}
      </Match>
      <Match when={isFailed(chunk())}>
        <p class={styles.error} role="alert">
          视频无法播放。播放器组件加载失败，请刷新页面重试。
        </p>
      </Match>
      <Match when={isLoading(chunk())}>
        <p class={styles.note}>播放器加载中…</p>
      </Match>
    </Switch>
  );
}

export interface ViewerOverlayProps {
  /** The path from `?preview=`; `null` means nothing is open. */
  path: string | null;
  /** The directory on screen, which is the one the image sequence belongs to. */
  dir: string;
  /** The current listing, already sorted — it decides the image sequence and the caption's kind. */
  items: Item[];
  /** Moves the preview to another path; the view writes it back to the query. */
  onNavigate: (path: string) => void;
  /** Closes the overlay; the view removes the query parameter. */
  onClose: () => void;
}

/**
 * How many overlays currently demand a locked page scroll. Module state, because the count has to
 * outlive one component instance for the ordering argument in `useScrollLock` to hold.
 */
let scrollLocks = 0;

/** Locks `document.body`'s scroll while `active` is true, and releases it on cleanup. */
function useScrollLock(active: () => boolean): void {
  createEffect(() => {
    if (!active()) {
      return;
    }
    scrollLocks += 1;
    document.body.style.overflow = "hidden";
    onCleanup(() => {
      scrollLocks = Math.max(0, scrollLocks - 1);
      if (scrollLocks === 0) {
        // Back to the stylesheet's own behaviour; nothing else in the app writes this property.
        document.body.style.overflow = "";
      }
    });
  });
}

/**
 * 预览浮层 (spec §7.2) — the shell that picks a viewer and owns the keys.
 *
 * An overlay, not a page: the listing stays mounted behind it, and the only record that a preview is
 * open is the `?preview=` query the view owns. That is what makes a refresh, a bookmark and a pasted
 * link all reopen the same file, and it is why nothing here touches the URL — the shell reports
 * `onNavigate` / `onClose` and lets the query stay the single source of truth.
 *
 * The shell's whole state is one path. The listing entry behind it is *derived* (`findItem`), so a
 * re-sort, a refresh, or a step to a neighbour cannot leave the caption describing yesterday's file
 * while the stage shows today's. When the path names nothing in this listing — a deep link into a
 * directory whose listing has not arrived, or never will — the viewer falls back to what the file's
 * *suffix* implies (`viewerForPath`), so a bookmarked video still plays instead of showing nothing.
 */
export function ViewerOverlay(props: ViewerOverlayProps): JSX.Element {
  const [path, setPath] = createSignal(props.path ?? "");

  // A new query value wins over whatever was on screen: a folder change, a back/forward step and a
  // click on another card all arrive here as a different path.
  createEffect(
    on(
      () => props.path,
      (next) => {
        if (next !== null) {
          setPath(next);
        }
      },
    ),
  );

  /** The listing entry this path names, if this directory holds one. */
  const item = createMemo(() => findItem(props.items, path()));

  const kind = createMemo<ViewerKind>(() => {
    const entry = item();
    return entry !== null ? (viewerFor(entry) ?? "text") : viewerForPath(path());
  });
  const name = createMemo(() => displayName(path()));

  /**
   * The audio bar is not a centred panel: it is a strip pinned to the bottom of the window, so the
   * visitor keeps browsing while a song plays (spec §7.3). It therefore brings its own title row and
   * close button, and the scrim, header and stage below are simply not rendered for it.
   */
  const isBar = () => kind() === "audio";

  /**
   * One arrow press, in either direction, whether it came from a key or a chevron.
   *
   * The new path is built from `props.dir` — the directory on screen — plus the neighbour's name, not
   * from the current path's own parent. Two reasons: `Item.id` is a Graph identifier and must never be
   * used as a path, and a deep-linked preview can name a *different* directory than the listing, in
   * which case the arrows must still land on files that exist here.
   */
  function step(delta: number): void {
    const next = nextImage(props.items, path(), delta);
    if (next === null) {
      return;
    }
    const nextPath = itemPath(props.dir, next.name);
    setPath(nextPath);
    props.onNavigate(nextPath);
  }

  /**
   * Whether the arrows are worth drawing.
   *
   * With one image (or none) a step lands back where it started, so the buttons would promise a move
   * they cannot make — and a directory of a thousand non-images must not grow a dead chevron.
   */
  const hasNeighbours = createMemo(() => imageSequence(props.items).length > 1);

  /** `3 / 12`, this image's place in the directory's image run; `""` when it is not in it. */
  const position = createMemo(() => {
    const images = imageSequence(props.items);
    if (images.length === 0) {
      return "";
    }
    const wanted = name().normalize("NFC").toLocaleLowerCase();
    const index = images.findIndex((each) => each.name.normalize("NFC").toLocaleLowerCase() === wanted);
    return index === -1 ? "" : `${index + 1} / ${images.length}`;
  });

  /**
   * Escape closes; ← / → page images.
   *
   * Bound on `window` in the **capture** phase, and removed the same way (a listener is keyed by its
   * capture flag). Two reasons, both learned the hard way:
   *
   * - Nothing inside a freshly opened overlay has focus — an `<img>`, a `<video>` and a `<button>` that
   *   was not clicked are all un-focusable — so an element-scoped listener would miss the first keypress
   *   and every one after it until the visitor clicked something.
   * - xgplayer's keyboard plugin binds `keydown` on `document` and calls `stopPropagation()` for every
   *   key it knows (Esc is its exit-fullscreen). A bubble-phase listener on `window` sits *after* that in
   *   the propagation path, so closing a video with Escape silently did nothing. Capture runs us first.
   *
   * The arrows are handled here rather than inside `ImageLightbox` because this is the only place that
   * knows both the listing and how to report a move — and because the same keys must do nothing at all
   * over a video, where ← / are the player's own seek keys and are left to it.
   */
  function onKeyDown(event: KeyboardEvent): void {
    switch (event.key) {
      case "Escape":
        // Stop the player from also acting on it (it would try to leave fullscreen on its way out).
        event.stopPropagation();
        props.onClose();
        break;
      case "ArrowRight":
        if (kind() === "image") {
          event.preventDefault();
          step(1);
        }
        break;
      case "ArrowLeft":
        if (kind() === "image") {
          event.preventDefault();
          step(-1);
        }
        break;
      default:
        break;
    }
  }

  window.addEventListener("keydown", onKeyDown, true);
  onCleanup(() => window.removeEventListener("keydown", onKeyDown, true));

  /**
   * The page behind must not scroll while a modal covers it.
   *
   * A counter rather than "save the old value, restore it on cleanup", because the view re-creates this
   * component whenever the preview path changes (a keyed `Show`): the new instance is created and the old
   * one disposed in the same update, and the order is Solid's business, not something to lean on. With a
   * counter, whoever releases last is the one that unlocks, and an arrow step cannot leave the page
   * scrollable under a full-screen frame — or locked forever after the last one closes.
   *
   * The audio bar is excluded: it leaves the page usable, so locking the scroll would be a bug.
   */
  useScrollLock(() => !isBar());

  return (
    <>
      <Show when={!isBar()}>
        <div class={styles.scrim} onClick={() => props.onClose()} />
        <section class={styles.frame} role="dialog" aria-modal="true" aria-label={name()}>
          <header class={styles.bar}>
            <span class={styles.kind}>{VIEWER_LABELS[kind()]}</span>
            <span class={styles.name} title={path()}>
              {name()}
            </span>
            <Show when={position() !== ""}>
              <span class={styles.position}>{position()}</span>
            </Show>
            <button class={styles.close} type="button" onClick={() => props.onClose()} title="关闭（Esc）">
              关闭
            </button>
          </header>

          <div class={styles.stage}>
            <Show when={kind() === "image"}>
              <ImageLightbox
                path={path()}
                onPrev={hasNeighbours() ? () => step(-1) : undefined}
                onNext={hasNeighbours() ? () => step(1) : undefined}
              />
            </Show>
            <Show when={kind() === "video"}>
              <DeferredVideoPlayer path={path()} />
            </Show>
            <Show when={kind() === "pdf"}>
              <PdfPreview path={path()} />
            </Show>
            <Show when={kind() === "text"}>
              <TextPreview path={path()} />
            </Show>
          </div>
        </section>
      </Show>

      {/*
       * Two `Show`s rather than one `Show` with a `fallback`: `fallback` is a *prop*, and Solid evaluates
       * props eagerly, so an `<AudioBar>` there would construct its `<audio>` — and start fetching its
       * metadata — on every overlay, including the one showing a video.
       */}
      <Show when={isBar()}>
        <AudioBar path={path()} name={name()} onClose={() => props.onClose()} />
      </Show>
    </>
  );
}
