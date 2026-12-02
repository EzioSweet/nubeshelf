import { describe, expect, it } from "vitest";

import {
  isViewMode,
  parseViewMode,
  readViewMode,
  VIEW_MODE_STORAGE_KEY,
  writeViewMode,
} from "./viewMode";
import { THEME_STORAGE_KEY, type StorageLike } from "./theme";

/** A localStorage stand-in backed by a map, so a case can read exactly what survived. */
function storage(initial: Record<string, string> = {}): StorageLike & {
  dump(): Record<string, string | null>;
} {
  const data = new Map(Object.entries(initial));
  return {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => void data.set(key, value),
    removeItem: (key: string) => void data.delete(key),
    dump: () => Object.fromEntries(data),
  };
}

describe("isViewMode", () => {
  it("accepts only the two layouts the view renders", () => {
    expect(isViewMode("grid")).toBe(true);
    expect(isViewMode("list")).toBe(true);
    expect(isViewMode("table")).toBe(false);
    expect(isViewMode("")).toBe(false);
    expect(isViewMode(undefined)).toBe(false);
  });
});

describe("parseViewMode", () => {
  it("defaults to the grid, which is what a first visit gets", () => {
    expect(parseViewMode("list")).toBe("list");
    expect(parseViewMode("GRID")).toBe("grid");
    expect(parseViewMode("table")).toBe("grid");
    expect(parseViewMode(null)).toBe("grid");
    expect(parseViewMode(undefined)).toBe("grid");
  });
});

describe("readViewMode / writeViewMode", () => {
  it("reads back what was stored", () => {
    expect(readViewMode(storage({ [VIEW_MODE_STORAGE_KEY]: "list" }))).toBe("list");
  });

  it("defaults when nothing was stored", () => {
    expect(readViewMode(storage())).toBe("grid");
  });

  it("writes the mode it is given", () => {
    const store = storage();
    writeViewMode("list", store);
    expect(store.dump()).toEqual({ [VIEW_MODE_STORAGE_KEY]: "list" });
  });

  it("keeps both layouts, unlike the theme: neither is a default worth clearing", () => {
    // The theme removes its key for the default so a future default change can take effect. A layout
    // has no such history — an explicit "grid" means the visitor chose grid, so it is stored.
    const store = storage({ [VIEW_MODE_STORAGE_KEY]: "list" });
    writeViewMode("grid", store);
    expect(store.dump()).toEqual({ [VIEW_MODE_STORAGE_KEY]: "grid" });
  });

  it("survives a storage that refuses to be written", () => {
    // Private mode can make every access throw; a layout preference is not worth breaking the page.
    const denied: StorageLike = {
      getItem: () => {
        throw new Error("denied");
      },
      setItem: () => {
        throw new Error("denied");
      },
      removeItem: () => undefined,
    };
    expect(readViewMode(denied)).toBe("grid");
    expect(() => writeViewMode("list", denied)).not.toThrow();
  });

  it("tolerates no storage at all", () => {
    expect(readViewMode(undefined)).toBe("grid");
    expect(() => writeViewMode("list", undefined)).not.toThrow();
  });
});

describe("VIEW_MODE_STORAGE_KEY", () => {
  it("is namespaced, and does not collide with the theme key", () => {
    expect(VIEW_MODE_STORAGE_KEY).toMatch(/^one-go:/);
    expect(VIEW_MODE_STORAGE_KEY).not.toBe(THEME_STORAGE_KEY);
  });
});
