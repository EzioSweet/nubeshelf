/**
 * The listing's sort, as a pure function over the items the server sent.
 *
 * Three rules, all of them the browser's own (the backend returns a directory in whatever order
 * Graph gives it):
 *
 * 1. **Folders first**, always, under every key and both directions. A directory is a place you go,
 *    not a thing you open, and mixing them makes a large folder list impossible to scan.
 * 2. **Names compare case-insensitively** via `toLocaleLowerCase()`, so `C.png` sits between `b.png`
 *    and `d.png` rather than above both.
 * 3. **Equal entries keep the server's order.** `Array.prototype.sort` is specified stable, and the
 *    comparators below return `0` rather than breaking a tie by name, so a refresh never shuffles
 *    identically-named entries around.
 *
 * A `null` size or modified date (a folder has neither; an item may lack the latter) is treated as
 * *unknown*, not as zero or as the epoch, and is parked at the end whatever the direction — a folder
 * with no size must not win "largest first".
 */

import type { Item } from "../types";

/** The key a listing can be sorted by; the labels live in the view's dropdown. */
export type SortBy = "name" | "size" | "modified";

/** Ascending, or reversed. Folders stay first either way. */
export type SortDir = "asc" | "desc";

/** Folders before files; the only rule that no key or direction can override. */
function byKind(a: Item, b: Item): number {
  if (a.kind === b.kind) {
    return 0;
  }
  return a.kind === "folder" ? -1 : 1;
}

/**
 * Compares two values that may be unknown, with unknowns last in both directions.
 *
 * Two concrete functions rather than one generic: narrowing a `T | null` away is something TypeScript
 * will not do for a type parameter, and a cast would hide the very case (`undefined` sneaking in from a
 * response the types do not describe) that these guards exist for. Returning `0` for two unknowns is
 * what keeps their relative order the server's.
 */
function compareNumbers(a: number | null, b: number | null, sign: number): number {
  if (a === null || b === null) {
    return a === b ? 0 : a === null ? 1 : -1;
  }
  return a < b ? -sign : a > b ? sign : 0;
}

function compareStrings(a: string | null, b: string | null, sign: number): number {
  if (a === null || b === null) {
    return a === b ? 0 : a === null ? 1 : -1;
  }
  return a < b ? -sign : a > b ? sign : 0;
}

/**
 * Sorts a listing for display.
 *
 * Returns a new array — the store keeps the response untouched so a re-sort cannot drift from what
 * the server sent.
 */
export function sortItems(items: readonly Item[], by: SortBy, dir: SortDir = "asc"): Item[] {
  const sign = dir === "asc" ? 1 : -1;
  const compare = (a: Item, b: Item): number => {
    const kind = byKind(a, b);
    if (kind !== 0) {
      return kind;
    }
    if (by === "name") {
      const left = a.name.toLocaleLowerCase();
      const right = b.name.toLocaleLowerCase();
      return left < right ? -sign : left > right ? sign : 0;
    }
    if (by === "size") {
      return compareNumbers(a.size, b.size, sign);
    }
    // ISO 8601 timestamps compare correctly as strings, so no Date parsing (and no invalid-date NaN).
    return compareStrings(a.modified, b.modified, sign);
  };
  return [...items].sort(compare);
}
