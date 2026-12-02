import { describe, expect, it } from "vitest";

import {
  PANELS,
  closePanel,
  isPanel,
  openPanel,
  panelTarget,
  type PanelKind,
} from "./panel";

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

describe("closePanel", () => {
  it("closes whatever is open", () => {
    expect(closePanel("favorites")).toBeNull();
    expect(closePanel("recent")).toBeNull();
    expect(closePanel(null)).toBeNull();
  });
});

describe("isPanel", () => {
  it("accepts only the two names the app has panels for", () => {
    expect(isPanel("favorites")).toBe(true);
    expect(isPanel("recent")).toBe(true);
    // 设置 is Task 20's; a panel the app does not have must not be openable by a stray string.
    expect(isPanel("settings")).toBe(false);
    expect(isPanel("")).toBe(false);
    expect(isPanel(undefined)).toBe(false);
    expect(isPanel(null)).toBe(false);
  });

  it("agrees with the type it guards", () => {
    const kinds: PanelKind[] = ["favorites", "recent"];
    for (const kind of kinds) {
      expect(isPanel(kind)).toBe(true);
    }
  });

  it("covers the panels in the order the navbar lists them", () => {
    expect(PANELS).toEqual(["favorites", "recent"]);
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
