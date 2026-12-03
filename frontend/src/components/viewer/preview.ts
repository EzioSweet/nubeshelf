/**
 * Which viewer a listing entry gets, and how the `?preview=` query names it.
 *
 * Both halves are decisions the overlay must make before it renders anything, and both are pure: no
 * Solid, no DOM, no router. `BrowserView` reads the query through the router and hands the string to
 * `previewPath`; the overlay hands an `Item` to `viewerFor`.
 *
 * The query is the *only* record that a preview is open — spec §7.2 asks for a preview that does not
 * change the page and survives a refresh — so its encoding matters: the path goes out through
 * `URLSearchParams` (what `setSearchParams` uses) and comes back through the same parser, which is
 * why a path containing `#`, `%`, `+` or Chinese round-trips instead of being truncated.
 */

import { displayName, sameName } from "../../lib/path";
import { ApiError } from "../../api/client";
import type { Item, ItemKind } from "../../types";

/** The overlay's five states: four viewers, plus nothing open. */
export type ViewerKind = "image" | "video" | "audio" | "pdf" | "text";

/** The query key the open preview lives under. */
export const PREVIEW_PARAM = "preview";

/** A router query record; `useSearchParams` yields arrays when a hand-typed URL repeats a key. */
export type QueryRecord = Record<string, string | string[] | undefined>;

/**
 * The path the `preview` param names, or `null` when no preview is open.
 *
 * An empty value counts as closed: `setSearchParams({preview: ""})` is how the overlay closes itself,
 * and the router deletes a key set to `""` rather than leaving an empty one behind.
 */
export function previewPath(query: QueryRecord): string | null {
  const raw = query[PREVIEW_PARAM];
  const value = Array.isArray(raw) ? raw[0] : raw;
  return value === undefined || value === "" ? null : value;
}

/**
 * Whether a listing entry should ask `/api/thumb` for a card thumbnail (spec §7.3).
 *
 * Only images and videos: the spec names those two, and for the rest the drive either has nothing to
 * offer (a folder, a document) or the emoji icon says more than a blank frame would (audio).
 * The endpoint 404s when the drive has no thumbnail at all, so a "yes" here is a request that may
 * still fall back to the icon — the caller handles that, not this function.
 */
export function wantsThumbnail(kind: ItemKind): boolean {
  return kind === "image" || kind === "video";
}

/**
 * The viewer each extension falls back to, for a path the listing cannot describe.
 *
 * Only a *deep link* needs this: a normal open comes from a listing, where `Item.kind` already says
 * what the drive thinks the file is. The list is deliberately short and browser-shaped — these are the
 * types an `<img>`, a `<video>` or an `<audio>` can actually play.
 *
 * `.svg` is **not** listed as an image on purpose. In proxy mode the backend downgrades a scriptable
 * type to `text/plain` and sandboxes it (Task 11's ruling), so an `<img src="/api/stream?….svg">`
 * cannot render — showing it as text is the truth. A `.svg` that a real listing tags `image` still
 * goes to the lightbox, and the lightbox says 无法加载 when the bytes refuse to be a picture.
 *
 * `.ts` is **not** listed as a video for the same kind of reason: to a player it is MPEG-TS, to anyone
 * with a code folder it is TypeScript, and a `main.ts` that opened a video player shows a player error
 * where the text preview would have shown the file. A real MPEG-TS still plays when the drive tags it
 * `video`, because `viewerFor` consults `kind` first.
 */
const VIEWER_BY_EXTENSION: ReadonlyArray<readonly [string[], ViewerKind]> = [
  [[".jpg", ".jpeg", ".png", ".gif", ".webp", ".bmp", ".avif", ".heic", ".heif", ".ico", ".tif", ".tiff"], "image"],
  [[".mp4", ".m4v", ".mov", ".webm", ".mkv", ".avi", ".wmv", ".flv", ".mpg", ".mpeg", ".3gp"], "video"],
  [[".mp3", ".m4a", ".aac", ".wav", ".flac", ".ogg", ".oga", ".opus", ".wma", ".amr", ".mid", ".midi"], "audio"],
  [[".pdf"], "pdf"],
];

function hasExtension(name: string, extension: string): boolean {
  return name.toLocaleLowerCase().endsWith(extension);
}

/** The viewer a bare path implies, from its extension. */
function viewerByExtension(name: string): ViewerKind {
  for (const [extensions, viewer] of VIEWER_BY_EXTENSION) {
    if (extensions.some((extension) => hasExtension(name, extension))) {
      return viewer;
    }
  }
  // No known media suffix: the text preview is the honest default, and it is the one viewer that
  // explains itself when the bytes turn out to be unreadable (文件过大, or a page of mojibake).
  return "text";
}

/**
 * The viewer for one entry, or `null` when there is nothing to preview.
 *
 * `kind` decides first, because that is what the drive says the file is: Graph tags a `.jpg` with an
 * `image` facet and an `.mp3` with `audio`, so the kind is more trustworthy than a suffix. A `file`
 * is the leftover case, and there the suffix is all there is — a PDF gets the inline viewer, and
 * anything else is handed to the text preview, which is honest about a binary it cannot show (the
 * backend caps it at 1 MiB and says 文件过大 beyond that).
 *
 * A folder is `null` on purpose: entering one is a navigation, not a preview, and the view must not
 * open an overlay for it.
 */
export function viewerFor(item: Item): ViewerKind | null {
  switch (item.kind) {
    case "folder":
      return null;
    case "image":
      return "image";
    case "video":
      return "video";
    case "audio":
      return "audio";
    case "file":
      return viewerByExtension(item.name);
  }
}

/**
 * The viewer for a path with no listing entry behind it.
 *
 * A `?preview=` deep link can name a file the current directory does not contain — a bookmark, a link
 * pasted from elsewhere, a folder whose listing is still in flight. Rather than show nothing, the
 * overlay asks what the *name* implies and plays it. `folder` cannot be inferred from a path (only the
 * drive knows whether a name is a directory), so a bare path always gets a viewer.
 */
export function viewerForPath(path: string): ViewerKind {
  return viewerByExtension(displayName(path));
}

/**
 * The listing entry a preview path names, or `null` when this directory does not hold it.
 *
 * Matched by **name**, not by `Item.id`: the id is a Graph identifier, not a drive path, so it can
 * never equal the path in the query. Within one listing a name identifies an entry — OneDrive forbids
 * two entries with the same name in one folder — and the listing is always exactly one directory deep.
 * Case is folded the way `normalize_path` folds it, so a hand-typed query still finds the file on screen.
 */
export function findItem(items: readonly Item[], path: string | null): Item | null {
  if (path === null) {
    return null;
  }
  const wanted = displayName(path);
  return items.find((item) => sameName(item.name, wanted)) ?? null;
}

/** The kind a viewer shows in the overlay's caption. */
export const VIEWER_LABELS: Record<ViewerKind, string> = {
  image: "图片",
  video: "视频",
  audio: "音频",
  pdf: "PDF",
  text: "文本",
};

/**
 * Why a proxied read failed, in the visitor's words.
 *
 * Branching is on `ApiError.code`, never on the message: the codes are the backend's contract, and its
 * messages are already Chinese prose that may be reworded. The three the UI can act on:
 *
 * - `too_large` — `/api/raw` refuses anything past 1 MiB rather than buffering it, so the panel says
 *   文件过大 and stops there.
 * - `locked` — the folder wants a password. The listing behind the overlay will show the prompt once
 *   this is closed, so the message says where to go rather than offering a button that closes nothing.
 * - `unauthorized` — the site session is gone.
 *
 * Anything else (a 404 for a deleted file, a 502 from Graph, a network failure) keeps the backend's own
 * message when it has one, because that message is already specific and already Chinese.
 */
export function describePreviewFailure(reason: unknown): string {
  if (reason instanceof ApiError) {
    if (reason.code === "too_large") {
      return "文件过大";
    }
    if (reason.code === "locked") {
      return "该目录已加锁，关闭预览后输入口令即可查看。";
    }
    if (reason.code === "unauthorized") {
      return "登录已过期，请重新登录。";
    }
    return reason.message === "" ? "读取失败" : reason.message;
  }
  return "读取失败";
}
