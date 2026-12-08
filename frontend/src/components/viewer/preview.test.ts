import { describe, expect, it } from "vitest";

import { describePreviewFailure, findItem, previewPath, viewerFor, viewerForPath, wantsThumbnail } from "./preview";
import { apiUrl, ApiError } from "../../api/client";
import { childPath } from "../../lib/path";
import { sortItems } from "../../lib/sort";
import type { Item, ItemKind } from "../../types";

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

describe("wantsThumbnail", () => {
  it("asks for a thumbnail only where the drive has one worth showing", () => {
    // Spec §7.3 names images and videos; a folder, a document and a track keep the emoji icon.
    expect(wantsThumbnail("image")).toBe(true);
    expect(wantsThumbnail("video")).toBe(true);
    for (const kind of ["folder", "audio", "file"] as const) {
      expect(wantsThumbnail(kind)).toBe(false);
    }
  });
});

describe("previewPath", () => {
  it("reads the preview param back as a drive path", () => {
    expect(previewPath({ preview: "/相册/a.jpg" })).toBe("/相册/a.jpg");
  });

  it("treats an empty or absent param as no preview", () => {
    // The router deletes a key set to "", so both spellings mean "closed".
    expect(previewPath({})).toBeNull();
    expect(previewPath({ preview: "" })).toBeNull();
  });

  it("takes the first value when a hand-typed URL repeats the key", () => {
    expect(previewPath({ preview: ["/相册/a.jpg", "/相册/b.jpg"] })).toBe("/相册/a.jpg");
  });

  it("survives the round trip through the query string", () => {
    // The path goes out as `?preview=…` and comes back through the router's parser, which is
    // `URLSearchParams` — the same encoder `apiUrl` uses, so the two must agree.
    const path = "/相册/100% #1.mp4";
    const search = new URL(apiUrl("/x", { preview: path }), "http://x").search;
    const parsed = Object.fromEntries(new URLSearchParams(search));
    expect(previewPath(parsed)).toBe(path);
  });
});

describe("viewerFor", () => {
  it("gives media its own player", () => {
    expect(viewerFor(item("a.jpg", "image"))).toBe("image");
    expect(viewerFor(item("a.mp4", "video"))).toBe("video");
    expect(viewerFor(item("a.mp3", "audio"))).toBe("audio");
  });

  it("renders a PDF inline and everything else as text", () => {
    expect(viewerFor(item("报告.PDF", "file"))).toBe("pdf");
    expect(viewerFor(item("notes.txt", "file"))).toBe("text");
    expect(viewerFor(item("main.rs", "file"))).toBe("text");
  });

  it("treats a folder as nothing to preview", () => {
    // A folder is a navigation, not a preview; the view must not open an overlay for one.
    expect(viewerFor(item("2024", "folder"))).toBeNull();
  });

  it("follows the extension, not the kind, for a file", () => {
    // Graph classifies by facets, so a `.pdf` can arrive as `file` — and a `.jpg` the drive failed to
    // tag would still be an image worth showing rather than a wall of bytes. The `kind` here is what
    // the helper already sets; re-setting it in the spread would make the case assert nothing (M8).
    expect(viewerFor(item("scan.pdf", "file"))).toBe("pdf");
    expect(viewerFor(item("photo.heic", "file"))).toBe("image");
    // …and a drive-tagged image goes to the lightbox whatever its suffix says.
    expect(viewerFor(item("photo.bin", "image"))).toBe("image");
  });

  it("does not mistake a TypeScript file for an MPEG-TS video", () => {
    // `.ts` means both things. The extension table drops it, so a `main.ts` gets the text preview;
    // a real MPEG-TS still plays because the drive's own `kind` decides first.
    expect(viewerFor(item("main.ts", "file"))).toBe("text");
    expect(viewerForPath("/code/main.ts")).toBe("text");
    expect(viewerFor(item("clip.ts", "video"))).toBe("video");
  });

  it("is case-insensitive about the suffix", () => {
    expect(viewerFor(item("报告.PDF", "file"))).toBe("pdf");
    expect(viewerForPath("/相册/IMG_0042.JPG")).toBe("image");
  });

  it("does not call an svg an image, because a proxied svg is never rendered as one", () => {
    // The backend downgrades a scriptable type to text/plain, so an <img> of it cannot paint.
    expect(viewerForPath("/draw/logo.svg")).toBe("text");
  });

  it("gives an unknown suffix to the text preview", () => {
    expect(viewerForPath("/dev/main.rs")).toBe("text");
    expect(viewerForPath("/no-extension")).toBe("text");
  });
});

describe("viewerForPath", () => {
  it("reads a bare path's viewer off its name", () => {
    expect(viewerForPath("/相册/a.jpg")).toBe("image");
    expect(viewerForPath("/视频/b.mkv")).toBe("video");
    expect(viewerForPath("/音乐/c.flac")).toBe("audio");
    expect(viewerForPath("/文档/d.pdf")).toBe("pdf");
  });

  it("handles the drive root and a path with no name to read", () => {
    expect(viewerForPath("/")).toBe("text");
  });
});

describe("findItem", () => {
  const items = [item("a.jpg", "image"), item("b.mp4", "video"), item("2024", "folder")];

  it("finds the entry a preview path names", () => {
    expect(findItem(items, "/相册/b.mp4")?.name).toBe("b.mp4");
  });

  it("finds nothing for an absent path", () => {
    expect(findItem(items, null)).toBeNull();
  });

  it("finds nothing for a name this directory does not hold", () => {
    expect(findItem(items, "/别的/gone.mp4")).toBeNull();
    expect(findItem([], "/相册/a.jpg")).toBeNull();
  });

  it("matches regardless of the case the server folded", () => {
    expect(findItem(items, "/相册/A.JPG")?.name).toBe("a.jpg");
  });

  it("works on a re-sorted listing", () => {
    // Same-kind items only: `sortItems`' kind rule is only defined between a folder and a file (two
    // different non-folder kinds compare as "greater" in both directions), so a cross-kind order here
    // would be testing an accident rather than the lookup.
    const raw = [item("a.jpg", "image"), item("b.jpg", "image"), item("c.jpg", "image")];
    const desc = sortItems(raw, "name", "desc");
    expect(desc.map((each) => each.name)).toEqual(["c.jpg", "b.jpg", "a.jpg"]);
    expect(findItem(desc, "/相册/a.jpg")?.name).toBe("a.jpg");
  });
});

describe("describePreviewFailure", () => {
  it("says 文件过大 for a 413, whatever the backend's wording", () => {
    // The brief names this copy; the backend's own message is longer and could be reworded.
    expect(describePreviewFailure(new ApiError("too_large", "文件超过 1 MiB，无法在线预览", 413))).toBe("文件过大");
  });

  it("points at the lock prompt for a locked path, and at login for a dead session", () => {
    expect(describePreviewFailure(new ApiError("locked", "该目录已加锁", 403))).toContain("口令");
    expect(describePreviewFailure(new ApiError("unauthorized", "请先登录", 401))).toContain("登录");
  });

  it("keeps the backend's message for anything else, and never returns an empty string", () => {
    expect(describePreviewFailure(new ApiError("not_found", "资源不存在", 404))).toBe("资源不存在");
    expect(describePreviewFailure(new ApiError("internal", "", 500))).toBe("读取失败");
    expect(describePreviewFailure(new Error("boom"))).toBe("读取失败");
    expect(describePreviewFailure("a string")).toBe("读取失败");
  });

  it("keys the fixed copy off the code, not the message", () => {
    // The three codes with their own copy are each given a message that says something else entirely: if
    // any branch read the message instead of the code, these would come out wrong.
    expect(describePreviewFailure(new ApiError("too_large", "登录已过期", 413))).toBe("文件过大");
    expect(describePreviewFailure(new ApiError("locked", "文件超过 1 MiB", 403))).toContain("口令");
    expect(describePreviewFailure(new ApiError("unauthorized", "资源不存在", 401))).toContain("登录");
    // And a code with no fixed copy passes its own message through, whatever it says.
    expect(describePreviewFailure(new ApiError("not_found", "文件不存在", 404))).toBe("文件不存在");
  });
});

describe("the item a preview param names", () => {
  it("round-trips a nasty path from the query into a listed entry", () => {
    const items = [item("100% #1.mp4", "video")];
    const query = { preview: childPath("/相册", "100% #1.mp4") };
    expect(findItem(items, previewPath(query))?.name).toBe("100% #1.mp4");
  });
});
