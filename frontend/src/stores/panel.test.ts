import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

import { PANELS, PANEL_LABELS, createPanelStore, openPanel, panelTarget } from "./panel";

describe("openPanel", () => {
  it("opens the panel that was asked for", () => {
    expect(openPanel(null, "favorites")).toBe("favorites");
    expect(openPanel(null, "recent")).toBe("recent");
  });

  it("closes a panel by opening the other one, rather than stacking two", () => {
    // One overlay at a time: 收藏 and 最近访问 are two views of the same list, and two open panels
    // would fight over the same corner of the screen.
    expect(openPanel("favorites", "recent")).toBe("recent");
    expect(openPanel("recent", "favorites")).toBe("favorites");
  });

  it("closes the panel that is already open — the navbar button is a toggle", () => {
    expect(openPanel("favorites", "favorites")).toBeNull();
    expect(openPanel("recent", "recent")).toBeNull();
  });

  it("opens nothing when there is nothing to open", () => {
    expect(openPanel(null, null)).toBeNull();
  });
});

describe("PANELS", () => {
  /**
   * The navbar is rendered by mapping over `PANELS`, which is what makes the constant load-bearing.
   *
   * Asserted against the source for the same reason `index.test.ts` does it: without a DOM there is no way
   * to render `Shell`, but "the order on screen is the order of this list" is a fact a test can still hold
   * — and it is the fact the constant exists to state. A hand-written pair of `entry(...)` calls would
   * make `PANELS` a comment with a test that compared it to itself.
   *
   * The set is now the *two* list panels, and 设置 is deliberately absent: the settings became a page at
   * `/admin` (spec §6.2), so its navbar entry is a link rather than an entry in this map. A `settings` kind
   * left behind here would drive a panel that no longer exists — a toggle that opens nothing, which is the
   * one failure the "mounts a panel for every kind it lists" test below cannot catch if the mount were
   * deleted along with the panel.
   */
  const shell = readFileSync(fileURLToPath(new URL("../App.tsx", import.meta.url)), "utf8");

  it("is the list the navbar maps over, in the order the visitor reads it", () => {
    expect(shell).toMatch(/<For\s+each=\{PANELS\}/);
    expect(PANELS).toEqual(["favorites", "recent"]);
  });

  it("holds no settings kind, because the settings are a page now", () => {
    // From the other side: the kind is gone from the type, so this is a compile-time fact restated as an
    // explicit record. Its entry point is `/admin`, pinned in `appWiring.test.ts`.
    expect(PANELS).not.toContain("settings");
    expect(Object.keys(PANEL_LABELS)).not.toContain("settings");
  });

  it("names exactly the panels that have a label", () => {
    // A kind in `PANELS` with no label would render an empty button; a label with no kind is unreachable.
    expect(Object.keys(PANEL_LABELS)).toEqual([...PANELS]);
  });

  it("holds only kinds the store can be asked to open", () => {
    // `openPanel` is the only consumer of these values, and every entry must survive a toggle round trip.
    for (const kind of PANELS) {
      expect(openPanel(null, kind)).toBe(kind);
      expect(openPanel(kind, kind)).toBeNull();
    }
  });

  it("mounts a panel for every kind it lists", () => {
    // The load-bearing half of `PANELS` that the entry test above cannot see: a kind with a navbar button
    // but no mounted panel is a button that opens nothing, and it fails silently — the toggle flips,
    // `aria-expanded` says true, and the screen does not change.
    for (const kind of PANELS) {
      expect(shell, `App.tsx must mount the "${kind}" panel`).toContain(`panels.isOpen("${kind}")`);
    }
  });
});

describe("createPanelStore", () => {
  it("toggles through the same rule the pure function states", () => {
    const store = createPanelStore();
    expect(store.current()).toBeNull();
    store.toggle("favorites");
    expect(store.isOpen("favorites")).toBe(true);
    // Switching is one click, not two: the second entry replaces the first rather than stacking.
    store.toggle("recent");
    expect(store.isOpen("favorites")).toBe(false);
    expect(store.isOpen("recent")).toBe(true);
    store.toggle("recent");
    expect(store.current()).toBeNull();
  });

  it("closes whatever is open", () => {
    const store = createPanelStore();
    store.toggle("recent");
    store.close();
    expect(store.current()).toBeNull();
    // Closing an already-closed panel is not an error, and changes nothing.
    store.close();
    expect(store.current()).toBeNull();
  });

  it("hands a row's navigation to the browser and closes in the same action", () => {
    const store = createPanelStore();
    store.toggle("favorites");
    store.request({ dir: "/相册", preview: "/相册/clip.mp4" });
    expect(store.current()).toBeNull();
    expect(store.pending()).toEqual({ dir: "/相册", preview: "/相册/clip.mp4" });
    // `consume` is what stops the view applying one navigation twice on a re-render.
    store.consume();
    expect(store.pending()).toBeNull();
  });
});

describe("panelTarget", () => {
  it("sends a file to its own directory, with the preview open", () => {
    // The overlay reads the listing it sits on for its caption, its image sequence and its heart state,
    // so a preview has to be opened *over* the directory that holds the file.
    expect(panelTarget("/相册/clip.mp4", "video")).toEqual({
      dir: "/相册",
      preview: "/相册/clip.mp4",
    });
  });

  it("opens a folder as a directory, with no preview", () => {
    // A folder is a navigation, not a file to play (the same rule `viewerFor` applies to a listing).
    expect(panelTarget("/相册", "folder")).toEqual({ dir: "/相册", preview: null });
  });

  it("treats a file at the drive root as living in the root", () => {
    expect(panelTarget("/song.mp3", "audio")).toEqual({ dir: "/", preview: "/song.mp3" });
  });

  it("stays at the root for a row with no path", () => {
    // A snapshot whose path was never filled in: navigating to "" would produce a URL the router reads
    // as the current page, which looks like a dead click. "/" is at least a real place.
    expect(panelTarget("", "file")).toEqual({ dir: "/", preview: null });
  });

  it("keeps the display spelling of the path it hands back", () => {
    // The view encodes it on the way into the URL; folding it here would contradict the card text.
    expect(panelTarget("/相册/My Clip.mp4", "video").dir).toBe("/相册");
  });

  it("does not guess that a name with a suffix is a file", () => {
    // `kind` comes from the saved snapshot, not from the name — a folder can be called `v1.2`.
    expect(panelTarget("/v1.2", "folder").preview).toBeNull();
  });
});
