/**
 * The lightbox's arrow keys, as a pure function over the current listing.
 *
 * "Next image" means the next *image* in the directory the visitor is standing in, in the order the
 * listing is displayed in — not the next entry, and not the next image in some other folder. The
 * listing arrives already sorted from the store (`sortItems`), so the order handed here *is* the order
 * on screen; re-sorting or filtering by name here would make the arrows disagree with the tiles.
 *
 * Solid-free on purpose: the same function drives the ← / → keys, the on-screen chevrons, and its own
 * tests.
 */

import { displayName, normalizeDrivePath } from "../../lib/path";
import type { Item } from "../../types";

/** The images of a listing, in the order given. */
export function imageSequence(items: readonly Item[]): Item[] {
  return items.filter((item) => item.kind === "image");
}

/** The one fold that lets two spellings of the same name be compared. */
function fold(value: string): string {
  return normalizeDrivePath(value).normalize("NFC").toLocaleLowerCase();
}

/**
 * The image `delta` steps from `currentPath`, wrapping at both ends.
 *
 * `delta` is ±1 in practice; anything larger is clamped to a single step, because "jump five images"
 * is not a gesture this UI offers and a raw modulo would silently land somewhere the visitor did not
 * ask for. A zero delta means stay put.
 *
 * The current entry is found by the **last segment** of `currentPath`, because a listing is always one
 * directory deep and OneDrive forbids two entries with the same name in one folder — so within the
 * listing a name identifies an entry, and the path only has to say which name. Case is folded the way
 * the server folds it (`normalize_path` lowercases), so a hand-typed `/相册/a.jpg` still matches `A.JPG`.
 *
 * Returns `null` when the listing holds no image at all — the arrows then do nothing rather than
 * opening an empty frame. When `currentPath` names no image in this listing (a deep link whose listing
 * has not arrived, a file deleted since, a path from another directory), the answer is the **first**
 * image in either direction: the arrows land on something real instead of throwing or going nowhere.
 */
export function nextImage(items: readonly Item[], currentPath: string, delta: number): Item | null {
  const images = imageSequence(items);
  if (images.length === 0) {
    return null;
  }
  const wanted = fold(displayName(currentPath));
  const index = images.findIndex((item) => fold(item.name) === wanted);
  if (index === -1) {
    return images[0] ?? null;
  }
  if (delta === 0) {
    return images[index] ?? null;
  }
  const step = delta > 0 ? 1 : -1;
  return images[mod(index + step, images.length)] ?? null;
}

/** A remainder that is never negative, so `-1 % 3` becomes 2 rather than -1. */
function mod(value: number, length: number): number {
  return ((value % length) + length) % length;
}
