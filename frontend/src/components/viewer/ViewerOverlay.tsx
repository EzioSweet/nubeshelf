import { createEffect, createMemo, createSignal, on, onCleanup, onMount, useContext, Match, Show, Switch, type JSX } from "solid-js";

import { AudioBar } from "./AudioBar";
import { LOADING, isFailed, isLoading, loadChunk, readyValue, type Chunk } from "./chunk";
import { FavoriteButton } from "../FavoriteButton";
import { ImageLightbox } from "./ImageLightbox";
import { PdfPreview } from "./PdfPreview";
import { TextPreview } from "./TextPreview";
import { imageSequence, nextImage } from "./imageNav";
import { findItem, VIEWER_LABELS, viewerFor, viewerForPath, type ViewerKind } from "./preview";
import { downloadUrl } from "../../api/preview";
import { childPath, displayName, joinPath, sameName } from "../../lib/path";
import { FavoritesContext } from "../../stores/favorites";
import { PanelContext } from "../../stores/panel";
import { touchRecent } from "../../stores/recent";
import { watchedLabel } from "../../stores/progress";
import { itemSnapshot } from "../../stores/snapshot";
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
        {(Player) => (
          <Player
            path={props.path}
            itemId={props.itemId}
            progress={props.progress}
            adminAuthenticated={props.adminAuthenticated}
          />
        )}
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
  /**
   * Whether this browser holds an admin session — `/api/me.adminAuthenticated`, from the shell.
   *
   * Every private write a preview makes hangs off this flag, because all three of them are admin-only
   * (spec §5.4): `GET /api/favorites` behind the heart, `POST /api/recent` on open, `PUT /api/progress`
   * on every tick. A public instance is browsable by anyone, so without the flag a stranger would get a
   * heart that can never leave 收藏状态读取中 (`ensureLoaded` answers 401 forever, so `loaded` stays
   * false), one 401 per preview, and one every ten seconds of playback — each with a `console.warn`.
   */
  adminAuthenticated: boolean;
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
 *
 * ### 最近访问 (spec §6.8)
 *
 * Opening a preview is what counts as a visit, so `POST /api/recent` is fired here — once per path, from
 * the moment the listing can name the file. Not on close, and not on a timer: "recently opened" is about
 * the opening. The five-minute dedup lives in `stores/recent.ts`, which is what keeps arrow-stepping
 * through a folder of images from writing forty rows.
 *
 * The write waits for the listing rather than firing immediately, because the row needs the item **id**
 * and the drive kind, and a deep link's path carries neither. A preview whose file the listing never
 * resolves records nothing — an id-less row could not be keyed by the server anyway (it answers 400 for
 * an empty `itemId`), and guessing a kind from the suffix would store a claim the drive never made.
 */
export function ViewerOverlay(props: ViewerOverlayProps): JSX.Element {
  const [path, setPath] = createSignal(props.path ?? "");
  /**
   * The navbar panels, if this overlay is rendered inside `App` (it always is).
   *
   * Read through the context directly rather than `usePanels()` because the overlay must not *require* a
   * provider: without one there are no panels, so "is a panel open?" is simply no.
   */
  const panels = useContext(PanelContext);
  const panelOpen = () => (panels ? panels.current() !== null : false);

  /**
   * The shared favourites list, if this overlay is rendered inside `App` (it always is).
   *
   * Read through the context rather than `useFavorites()` for the same reason as `PanelContext`: the
   * overlay must not *require* a provider to render. Its job here is one call — see `favoriteTarget`.
   */
  const favorites = useContext(FavoritesContext);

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
   * The snapshot to record for the file on screen, or `null` while the listing cannot name it.
   *
   * Built from the listing entry rather than from the path: the id is the key the server knows, and the
   * path is composed from the directory on screen so it agrees with the card that was clicked.
   */
  const recentTarget = createMemo(() => {
    const entry = item();
    return entry === null ? null : itemSnapshot(entry, joinPath(props.dir, entry.name));
  });

  // 打开预览即记入最近访问. One effect on the path, so a refresh, an arrow step and a click all take the
  // same route into the same write; the store decides whether this opening is a new visit at all. Only an
  // admin may record one — `POST /api/recent` is admin-only (spec §5.4) — so a public visitor's preview
  // writes nothing rather than a request the server will refuse.
  createEffect(() => {
    if (!props.adminAuthenticated) {
      return;
    }
    const target = recentTarget();
    if (target !== null) {
      void touchRecent(target);
    }
  });

  /**
   * The id the players report progress against, or `""` when the listing cannot name this file.
   *
   * `""` is not a guess at an id — it is the flag both players read to skip reporting entirely, which is
   * the honest answer for a deep link whose directory never listed.
   */
  const playerId = createMemo(() => (item() === null ? "" : item()!.id));

  /** The saved position to resume from, straight off the listing (spec §7.3). */
  const savedProgress = createMemo(() => (item() === null ? null : item()!.progress));

  /** `已观看 42%` for the caption, or `""` when nothing is saved or the length is unknown. */
  const watched = createMemo(() => watchedLabel(savedProgress()));

  /**
   * The snapshot the heart writes.
   *
   * With a listing entry it is the same snapshot 最近访问 records, so a favourite and a recent row for one
   * file say the same four things. Without one — a deep link into a directory that never listed — the
   * heart still renders, disabled, because the file is real but has no id to key a row on.
   *
   * Order matters here and is the reason these memos sit where they do: `createMemo` computes once at
   * creation, so a memo that reads a `const` declared below it would hit a temporal-dead-zone error in
   * the render pass rather than at some later, recoverable moment.
   */
  const favoriteTarget = createMemo(() => {
    const target = recentTarget();
    if (target !== null) {
      return target;
    }
    return itemSnapshot(
      { id: "", name: name(), kind: "file", size: null, modified: null, progress: null },
      path(),
    );
  });

  /**
   * Ask for the favourites list as soon as the overlay has a file to describe.
   *
   * Without this the heart would render on a page that never fetched 收藏 — a bookmarked `?preview=`, a
   * refresh, a new tab — and would claim "not saved" for a file the server has. `ensureLoaded` fetches at
   * most once per session and shares one request between callers, so opening twenty previews in a row
   * costs one `GET`, and a panel that already fetched costs nothing.
   *
   * Admin-only, like the list itself (`GET /api/favorites` answers 401 to a stranger): `loaded` can then
   * never become true, `ensureLoaded` would re-fire on every preview for the rest of the session, and the
   * heart would sit on 收藏状态读取中 forever — a control claiming to load something that can never load.
   */
  createEffect(() => {
    if (!props.adminAuthenticated) {
      return;
    }
    if (favorites !== undefined && favoriteTarget().itemId !== "") {
      void favorites.ensureLoaded();
    }
  });

  /**
   * The saved-to-disk link for the file on screen (spec §2 goal 6: 文件下载（保留原始文件名）).
   *
   * A real `<a href>` with `download`, not a fetch-and-blob: the backend sets
   * `Content-Disposition: attachment` from the file's own name, so the browser keeps the name and
   * streams the bytes without them ever passing through this page's memory — which matters for the
   * multi-gigabyte file this is the only way to get.
   *
   * It lives in the overlay header rather than on the card for the same reason the heart does: the card
   * is a `<button>`, and a nested anchor is invalid HTML and unreachable by keyboard. Here it is a
   * focusable control in its own right, next to 关闭.
   */
  const downloadHref = createMemo(() => (path() === "" ? "" : downloadUrl(path())));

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
    const nextPath = childPath(props.dir, next.name);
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
    const wanted = name();
    const index = images.findIndex((each) => sameName(each.name, wanted));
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
      case "Escape": {
        // A navbar panel (收藏 / 最近访问) open over the preview owns the key: Esc closes the panel, and
        // must not also dismiss the file behind it. Both listeners are capture-phase on `window`, and
        // this one was bound first, so the check has to happen here rather than in the panel.
        if (panelOpen()) {
          break;
        }
        // Fullscreen first, close second — the convention every video control follows. This listener runs
        // in the capture phase on `window`, i.e. *before* xgplayer's own `document` listener, so without
        // this branch Esc on a fullscreen video tore the whole overlay down and the visitor lost the
        // file they were watching on the way out of a mode they could have left with the same key.
        if (exitFullscreenIfActive()) {
          event.stopPropagation();
          break;
        }
        // Stop the player from also acting on it (it would try to leave fullscreen on its way out).
        event.stopPropagation();
        props.onClose();
        break;
      }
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
   * Leaves element fullscreen if something is in it, and says whether it did.
   *
   * `document.fullscreenElement` is the whole test — the player's own control sets it through the
   * standard API (xgplayer uses `requestFullscreen` on its root). The promise is deliberately not
   * awaited: the key handling must not stall on it, and a rejection (a user-gesture requirement, a
   * document already gone) is a fullscreen that stays on screen, which is what would have happened
   * without this branch at all.
   */
  function exitFullscreenIfActive(): boolean {
    const active = document.fullscreenElement ?? (document as { webkitFullscreenElement?: Element }).webkitFullscreenElement;
    if (!active) {
      return false;
    }
    const exit = document.exitFullscreen?.bind(document) as (() => Promise<void>) | undefined;
    if (exit) {
      void exit().catch(() => undefined);
      return true;
    }
    // The webkit-prefixed element implies the prefixed exit; without it, fall through and close.
    const webkitExit = (document as { webkitExitFullscreen?: () => void }).webkitExitFullscreen;
    if (webkitExit) {
      webkitExit.call(document);
      return true;
    }
    return false;
  }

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
            {/*
             * The right-hand controls, as one group: `margin-left: auto` on the wrapper rather than on
             * the close button, so the heart and 关闭 travel together instead of the heart being left
             * behind with the caption.
             */}
            <span class={styles.actions}>
              {/*
               * 已观看 xx% — the saved position, read from the listing rather than from the player, so a
               * text or PDF preview (which reports nothing) simply shows nothing. `watchedLabel` is empty
               * for a duration of 0, which is the live-stream case the backend refuses to call finished.
               */}
              <Show when={watched() !== ""}>
                <span class={styles.position}>{watched()}</span>
              </Show>
              {/*
               * The heart, in the header rather than on the card: a card is a `<button>`, and a nested one
               * would be invalid HTML. A preview of a file the listing cannot name has no id to key a
               * favourite on, so the button arrives disabled rather than hidden.
               *
               * Only for the admin: 收藏 is a private list, and a visitor's heart would be a control whose
               * one possible answer is 401 — and, because the list can never load, a permanently disabled
               * `…` that says 收藏状态读取中 forever.
               */}
              <Show when={props.adminAuthenticated}>
                <FavoriteButton snapshot={favoriteTarget()} />
              </Show>
              {/*
               * 下载 — the file saved to disk under its own name (spec §2 goal 6, §7.3's 悬停操作).
               * A plain anchor with `download`, so the browser streams it and keeps the name the
               * backend put in `Content-Disposition`; a fetch-and-blob would buffer a multi-gigabyte
               * file in the page for no benefit. Reachable by keyboard because it is a real link.
               */}
              <Show when={downloadHref() !== ""}>
                <a
                  class={styles.download}
                  href={downloadHref()}
                  download=""
                  title="下载（保留原始文件名）"
                  aria-label={`下载 ${name()}`}
                >
                  下载
                </a>
              </Show>
              <button class={styles.close} type="button" onClick={() => props.onClose()} title="关闭（Esc）">
                关闭
              </button>
            </span>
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
              <DeferredVideoPlayer
                path={path()}
                itemId={playerId()}
                progress={savedProgress()}
                adminAuthenticated={props.adminAuthenticated}
              />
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
        <AudioBar
          path={path()}
          name={name()}
          itemId={playerId()}
          progress={savedProgress()}
          adminAuthenticated={props.adminAuthenticated}
          snapshot={props.adminAuthenticated ? favoriteTarget() : null}
          onClose={() => props.onClose()}
        />
      </Show>
    </>
  );
}
