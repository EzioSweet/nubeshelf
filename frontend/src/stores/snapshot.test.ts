import { describe, expect, it } from "vitest";

import { itemSnapshot } from "./snapshot";
import type { Item } from "../types";

function item(overrides: Partial<Item> = {}): Item {
  return {
    id: "01ABCDEF",
    name: "clip.mp4",
    kind: "video",
    size: 82237,
    modified: "2024-02-12T00:00:00Z",
    progress: null,
    ...overrides,
  };
}

describe("itemSnapshot", () => {
  it("is the body both POST /api/favorites and POST /api/recent expect", () => {
    // The backend decodes one `ItemBody` for both endpoints (`src/web/api.rs`), and stores these four
    // fields verbatim — so `kind` is whatever the listing said, which is what a panel renders an icon from.
    expect(itemSnapshot(item(), "/相册/clip.mp4")).toEqual({
      itemId: "01ABCDEF",
      name: "clip.mp4",
      path: "/相册/clip.mp4",
      kind: "video",
    });
  });

  it("carries the id, never the path, as the key", () => {
    // Spec §6.8: favourites and recents are keyed by the OneDrive item id; the path is display and
    // navigation only. A rename therefore leaves a stale path that 404s on click — by design.
    const renamed = item({ name: "renamed.mp4" });
    const snapshot = itemSnapshot(renamed, "/相册/renamed.mp4");
    expect(snapshot.itemId).toBe("01ABCDEF");
    expect(snapshot.name).toBe("renamed.mp4");
  });

  it("keeps a folder's kind, so a panel does not draw a folder as a file", () => {
    expect(itemSnapshot(item({ kind: "folder" }), "/相册").kind).toBe("folder");
  });

  it("normalises the root so a path is never an empty string", () => {
    // An empty path renders as a blank row and navigates nowhere.
    expect(itemSnapshot(item({ kind: "folder", name: "根目录" }), "").path).toBe("/");
  });

  it("keeps the display spelling of a path rather than a folded one", () => {
    // The panels show this text; `normalizeDrivePath` only shapes slashes, it does not case-fold.
    expect(itemSnapshot(item(), "/相册/My Clip.mp4").path).toBe("/相册/My Clip.mp4");
  });

  it("drops a doubled slash so a hand-built path cannot disagree with itself", () => {
    expect(itemSnapshot(item(), "/相册//clip.mp4").path).toBe("/相册/clip.mp4");
  });
});
