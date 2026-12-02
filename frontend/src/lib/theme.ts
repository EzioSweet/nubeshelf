/**
 * The theme choice: what the two words mean, and how they survive a reload.
 *
 * `styles/theme.scss` is the only place colours are defined: its `:root` block *is* the dark theme,
 * and `[data-theme="light"]` overrides the same tokens. So "dark" is the absence of the attribute,
 * not a value written on it — see `themeAttribute`.
 *
 * The same key is read by an inline script in `frontend/src/index.html` before the bundle loads,
 * which is what stops a remembered light theme from flashing dark on every navigation. `THEME_STORAGE_KEY`
 * is asserted against that script by `theme.test.ts`, so the two cannot drift apart silently.
 */

export type Theme = "dark" | "light";

/** The key this app's theme lives under; namespaced so a shared origin cannot collide. */
export const THEME_STORAGE_KEY = "one-go:theme";

/** The theme a visitor who never chose one gets — the one `:root` already paints. */
export const DEFAULT_THEME: Theme = "dark";

/** The slice of `Storage` this module needs, so a test can hand it a map. */
export interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

/** True for exactly the two themes the stylesheet defines. */
export function isTheme(value: unknown): value is Theme {
  return value === "dark" || value === "light";
}

/**
 * Reads a stored value as a theme, defaulting when it is anything else.
 *
 * A stale or hand-edited key must not leave the page half-lit: an unrecognised value falls back to
 * the default rather than writing `data-theme="neon"`, which would match no rule at all.
 */
export function parseTheme(value: unknown): Theme {
  return isTheme(value) ? value : DEFAULT_THEME;
}

/** The other theme, for the toggle. */
export function nextTheme(current: Theme): Theme {
  return current === "dark" ? "light" : "dark";
}

/**
 * The value to put on `<html data-theme>`, or `null` to remove the attribute.
 *
 * Dark is the stylesheet's own default, so writing it would be a second source of truth for the
 * same fact — and would keep the attribute lying if the default ever changed.
 */
export function themeAttribute(theme: Theme): string | null {
  return theme === "dark" ? null : theme;
}

/** Reads the stored theme; a storage that throws (private mode) reads as the default. */
export function readTheme(storage: StorageLike | undefined): Theme {
  try {
    return parseTheme(storage?.getItem(THEME_STORAGE_KEY));
  } catch {
    return DEFAULT_THEME;
  }
}

/**
 * Remembers a theme: writes the non-default one, clears the key for the default.
 *
 * Clearing rather than storing `"dark"` is what lets a future default change take effect for people
 * who never chose. Both operations swallow a throwing storage — a theme is never worth an exception.
 */
export function writeTheme(theme: Theme, storage: StorageLike | undefined): void {
  try {
    const attribute = themeAttribute(theme);
    if (attribute === null) {
      storage?.removeItem(THEME_STORAGE_KEY);
    } else {
      storage?.setItem(THEME_STORAGE_KEY, attribute);
    }
  } catch {
    // Nothing to do: the choice simply will not survive the reload.
  }
}

/** The browser's own storage, typed as the slice this module uses. */
function browserStorage(): StorageLike | undefined {
  return typeof localStorage === "undefined" ? undefined : localStorage;
}

/** The theme this browser remembers. */
export function loadTheme(): Theme {
  return readTheme(browserStorage());
}

/** Remembers a theme for the next visit. */
export function saveTheme(theme: Theme): void {
  writeTheme(theme, browserStorage());
}
