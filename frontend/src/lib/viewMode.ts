/**
 * The browser's grid/list preference, remembered between visits.
 *
 * Same shape as `lib/theme.ts`: the parsing is a pure function over a string so it can be tested
 * without a DOM, and the storage access is a `StorageLike` the caller supplies. The view reads it
 * once on mount and writes it on every toggle.
 */

import type { StorageLike } from "./theme";

export type ViewMode = "grid" | "list";

/** The layout a visitor who never chose one gets: thumbnails, which is what a drive is for. */
export const DEFAULT_VIEW_MODE: ViewMode = "grid";

/** Namespaced like the theme key, so a shared origin cannot collide. */
export const VIEW_MODE_STORAGE_KEY = "one-go:viewMode";

/** True for exactly the two layouts the view renders. */
export function isViewMode(value: unknown): value is ViewMode {
  return value === "grid" || value === "list";
}

/** Reads a stored value as a view mode, defaulting when it is anything else. */
export function parseViewMode(value: unknown): ViewMode {
  return isViewMode(value) ? value : DEFAULT_VIEW_MODE;
}

/** The remembered layout; a throwing or absent storage reads as the default. */
export function readViewMode(storage: StorageLike | undefined): ViewMode {
  try {
    return parseViewMode(storage?.getItem(VIEW_MODE_STORAGE_KEY));
  } catch {
    return DEFAULT_VIEW_MODE;
  }
}

/** Remembers a layout; a storage that refuses to be written is ignored. */
export function writeViewMode(mode: ViewMode, storage: StorageLike | undefined): void {
  try {
    storage?.setItem(VIEW_MODE_STORAGE_KEY, mode);
  } catch {
    // The choice simply will not survive the reload.
  }
}
