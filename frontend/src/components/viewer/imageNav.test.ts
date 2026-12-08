import { describe, expect, it } from "vitest";

import { imageSequence, nextImage } from "./imageNav";
import { sortItems } from "../../lib/sort";
import type { Item, ItemKind } from "../../types";

/**
 * `nextImage` is the lightbox's arrow keys: it must stay inside the current directory's image run,
 * follow the order the listing is displayed in, and wrap at both ends.
 *
 * The items arrive exactly as the store holds them — already sorted, mixed kinds, full drive paths.
 */
function item(name: string, kind: ItemKind, dir = "/相册"): Item {
  return {
    id: `${dir}/${name}`,
    name,
    kind,
    size: kind === "folder" ? null : 10,
    modified: null,
    progress: null,
  };
}

describe("imageSequence", () => {
  it("keeps only images, in the order it was given", () => {
    const items = [item("a.jpg", "image"), item("b.mp4", "video"), item("c.png", "image")];
    expect(imageSequence(items).map((each) => each.name)).toEqual(["a.jpg", "c.png"]);
  });

  it("drops folders and ordinary files, which have no image to show", () => {
    const items = [item("2024", "folder"), item("notes.txt", "file"), item("clip.mov", "video")];
    expect(imageSequence(items)).toEqual([]);
  });

  it("is empty for an empty listing", () => {
    expect(imageSequence([])).toEqual([]);
  });
});

describe("nextImage", () => {
  const items = [
    item("a.jpg", "image"),
    item("b.jpg", "image"),
    item("c.jpg", "image"),
  ];

  it("steps forward", () => {
    expect(nextImage(items, "/相册/a.jpg", 1)?.name).toBe("b.jpg");
    expect(nextImage(items, "/相册/b.jpg", 1)?.name).toBe("c.jpg");
  });

  it("steps backward", () => {
    expect(nextImage(items, "/相册/c.jpg", -1)?.name).toBe("b.jpg");
    expect(nextImage(items, "/相册/b.jpg", -1)?.name).toBe("a.jpg");
  });

  it("wraps forward off the last image", () => {
    expect(nextImage(items, "/相册/c.jpg", 1)?.name).toBe("a.jpg");
  });

  it("wraps backward off the first image", () => {
    expect(nextImage(items, "/相册/a.jpg", -1)?.name).toBe("c.jpg");
  });

  it("stays put on a single image, in both directions", () => {
    const only = [item("solo.jpg", "image")];
    expect(nextImage(only, "/相册/solo.jpg", 1)?.name).toBe("solo.jpg");
    expect(nextImage(only, "/相册/solo.jpg", -1)?.name).toBe("solo.jpg");
  });

  it("returns null when there are no images at all", () => {
    const none = [item("song.mp3", "audio"), item("notes.txt", "file")];
    expect(nextImage(none, "/相册/song.mp3", 1)).toBeNull();
    expect(nextImage([], "/相册/a.jpg", 1)).toBeNull();
  });

  it("skips the non-images sitting between two images", () => {
    const mixed = [
      item("a.jpg", "image"),
      item("movie.mp4", "video"),
      item("docs", "folder"),
      item("b.jpg", "image"),
    ];
    expect(nextImage(mixed, "/相册/a.jpg", 1)?.name).toBe("b.jpg");
    expect(nextImage(mixed, "/相册/b.jpg", -1)?.name).toBe("a.jpg");
  });

  it("treats a delta larger than one as a single step", () => {
    // The overlay only ever asks for ±1; a bigger delta must not index past the ends.
    expect(nextImage(items, "/相册/a.jpg", 5)?.name).toBe("b.jpg");
    expect(nextImage(items, "/相册/c.jpg", -5)?.name).toBe("b.jpg");
  });

  it("treats a zero delta as no move", () => {
    expect(nextImage(items, "/相册/b.jpg", 0)?.name).toBe("b.jpg");
  });

  it("lands on the first image when the current path names no image in this listing", () => {
    // A deep link into a directory whose listing has not arrived (or no longer holds the file): the
    // arrow must still land on something real rather than throw or do nothing forever.
    expect(nextImage(items, "/相册/gone.jpg", 1)?.name).toBe("a.jpg");
    expect(nextImage(items, "/相册/gone.jpg", -1)?.name).toBe("a.jpg");
  });

  it("reads the current entry by name, so the directory part of the path is not re-checked", () => {
    // A listing is always one directory deep, so a name identifies an entry inside it. The path only
    // has to say *which* name — which is also what makes a hand-typed `?preview=` in the right folder
    // work even if its directory is spelled differently.
    expect(nextImage(items, "/别的/a.jpg", 1)?.name).toBe("b.jpg");
  });

  it("follows the current sort order, not the server's", () => {
    // The store hands `nextImage` the sorted listing, so the arrow order is what the visitor sees.
    const raw = [item("a.jpg", "image"), item("b.jpg", "image"), item("c.jpg", "image")];
    const desc = sortItems(raw, "name", "desc");
    expect(nextImage(desc, "/相册/c.jpg", 1)?.name).toBe("b.jpg");
    expect(nextImage(desc, "/相册/a.jpg", -1)?.name).toBe("b.jpg");
  });

  it("matches paths ignoring the case the server folds", () => {
    // `normalize_path` lowercases, so a listing can echo `/相册/A.JPG` while the query says `A.JPG`.
    // Being strict here would strand the arrows on a file that is plainly on screen.
    const items = [item("A.JPG", "image"), item("b.jpg", "image")];
    expect(nextImage(items, "/相册/a.jpg", 1)?.name).toBe("b.jpg");
  });
});
