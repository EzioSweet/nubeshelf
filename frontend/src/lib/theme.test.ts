import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import {
  isTheme,
  nextTheme,
  parseTheme,
  readTheme,
  themeAttribute,
  THEME_STORAGE_KEY,
  writeTheme,
  type StorageLike,
} from "./theme";

/** A localStorage stand-in backed by a map, so a case can read exactly what survived. */
function storage(initial: Record<string, string> = {}): StorageLike & { dump(): Record<string, string | null> } {
  const data = new Map(Object.entries(initial));
  return {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => void data.set(key, value),
    removeItem: (key: string) => void data.delete(key),
    dump: () => Object.fromEntries(data),
  };
}

describe("isTheme", () => {
  it("accepts only the two themes the stylesheet defines", () => {
    expect(isTheme("dark")).toBe(true);
    expect(isTheme("light")).toBe(true);
    expect(isTheme("auto")).toBe(false);
    expect(isTheme("")).toBe(false);
    expect(isTheme(undefined)).toBe(false);
    expect(isTheme(null)).toBe(false);
    expect(isTheme(3)).toBe(false);
  });
});

describe("parseTheme", () => {
  it("falls back to the dark default for anything unusable", () => {
    // The dark block is the one written on `:root`, so an unknown value must not leave a half-lit UI.
    expect(parseTheme("light")).toBe("light");
    expect(parseTheme("DARK")).toBe("dark");
    expect(parseTheme("neon")).toBe("dark");
    expect(parseTheme("")).toBe("dark");
    expect(parseTheme(null)).toBe("dark");
    expect(parseTheme(undefined)).toBe("dark");
  });
});

describe("nextTheme", () => {
  it("toggles between the two", () => {
    expect(nextTheme("dark")).toBe("light");
    expect(nextTheme("light")).toBe("dark");
  });
});

describe("themeAttribute", () => {
  it("leaves the attribute off for dark, which is what :root already is", () => {
    // Writing data-theme="dark" would be a second source of truth for the default; the stylesheet's
    // `:root` block *is* dark, so only the light override needs naming.
    expect(themeAttribute("dark")).toBeNull();
    expect(themeAttribute("light")).toBe("light");
  });
});

describe("readTheme", () => {
  it("reads back what writeTheme stored", () => {
    const store = storage();
    writeTheme("light", store);
    expect(readTheme(store)).toBe("light");
  });

  it("is dark when nothing was ever stored", () => {
    expect(readTheme(storage())).toBe("dark");
  });

  it("is dark when storage itself is unavailable", () => {
    // Private mode can make every access throw; the theme must not take the page down.
    const denied: StorageLike = {
      getItem: () => {
        throw new Error("denied");
      },
      setItem: () => {
        throw new Error("denied");
      },
      removeItem: () => {
        throw new Error("denied");
      },
    };
    expect(readTheme(denied)).toBe("dark");
    expect(() => writeTheme("light", denied)).not.toThrow();
    expect(() => writeTheme("dark", denied)).not.toThrow();
  });
});

describe("writeTheme", () => {
  it("remembers the choice under the app's own key", () => {
    const store = storage();
    writeTheme("light", store);
    expect(store.getItem(THEME_STORAGE_KEY)).toBe("light");
  });

  it("clears the key for the default, so stale storage cannot fight a later default", () => {
    const store = storage({ [THEME_STORAGE_KEY]: "light" });
    writeTheme("dark", store);
    expect(store.dump()).toEqual({});
  });
});

describe("THEME_STORAGE_KEY", () => {
  it("is namespaced to this app, and is the name the inline script in index.html uses", () => {
    // The two must agree byte for byte: the script runs before the bundle loads to avoid a flash,
    // and a drifted key would silently drop the remembered theme.
    expect(THEME_STORAGE_KEY).toBe("one-go:theme");
  });

  it("is applied by an inline script in the shell, before the bundle can run", () => {
    // The bundle is a deferred module: a theme set only from JS paints the wrong colours for a frame.
    // The shell must carry the attribute itself, from the same key this module reads.
    const shell = readFileSync(fileURLToPath(new URL("../index.html", import.meta.url)), "utf8");
    expect(shell).toContain(THEME_STORAGE_KEY);
    expect(shell).toMatch(/dataset\.theme/);
  });
});
