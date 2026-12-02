import { describe, expect, it } from "vitest";

import { sortItems, type SortBy, type SortDir } from "./sort";
import type { Item, ItemKind } from "../types";

/** Builds a listing entry; only the fields sorting cares about are worth naming at each call. */
function item(
  name: string,
  overrides: { kind?: ItemKind; size?: number | null; modified?: string | null } = {},
): Item {
  return {
    id: name,
    name,
    kind: overrides.kind ?? "file",
    size: overrides.size ?? null,
    modified: overrides.modified ?? null,
    progress: null,
  };
}

function names(items: Item[]): string[] {
  return items.map((entry) => entry.name);
}

describe("sortItems", () => {
  it("puts every folder before every file, whatever the names say", () => {
    // `视频` sorts after `zzz` by code point, so a plain name sort would bury the folder.
    const sorted = sortItems([item("zzz.txt"), item("视频", { kind: "folder" }), item("aaa.txt")], "name");
    expect(names(sorted)).toEqual(["视频", "aaa.txt", "zzz.txt"]);
  });

  it("keeps folders first under every sort key and direction", () => {
    const mixed = [item("a.bin", { size: 10 }), item("z", { kind: "folder", size: 1 }), item("m.bin", { size: 5 })];
    for (const by of ["name", "size", "modified"] satisfies SortBy[]) {
      for (const dir of ["asc", "desc"] satisfies SortDir[]) {
        const sorted = sortItems(mixed, by, dir);
        expect(sorted[0]!.name, `${by}/${dir}`).toBe("z");
      }
    }
  });

  it("compares names ignoring case", () => {
    const sorted = sortItems([item("b.png"), item("C.png"), item("a.png"), item("D.png")], "name");
    expect(names(sorted)).toEqual(["a.png", "b.png", "C.png", "D.png"]);
  });

  it("does not let a folder's case decide its place among files", () => {
    const sorted = sortItems([item("Zed", { kind: "folder" }), item("apple")], "name");
    expect(names(sorted)).toEqual(["Zed", "apple"]);
  });

  it("is stable: entries that compare equal keep the order the server sent", () => {
    // Same name ignoring case, different ids: the backend's order is the tie-break, so a refresh
    // must not shuffle identical names around.
    const tied = [item("Report", { size: 7 }), item("report", { size: 7 }), item("REPORT", { size: 7 })];
    expect(names(sortItems(tied, "name"))).toEqual(["Report", "report", "REPORT"]);
    expect(names(sortItems(tied, "size", "desc"))).toEqual(["Report", "report", "REPORT"]);
  });

  it("sorts Chinese names by code point, deterministically and stably", () => {
    // No collator: the point is that the answer is the same every run and that equal names keep their
    // order, not that it matches a dictionary. 报 U+62A5 < 相 U+76F8 < 资 U+8D44.
    const shuffled = [item("资料"), item("相册"), item("报告"), item("资料")];
    const sorted = sortItems(shuffled, "name");
    expect(names(sorted)).toEqual(["报告", "相册", "资料", "资料"]);
    // The two identical names keep the order they arrived in, so the earlier one stays earlier.
    const tied = sorted.filter((entry) => entry.name === "资料");
    expect(shuffled.indexOf(tied[0]!)).toBeLessThan(shuffled.indexOf(tied[1]!));
  });

  it("orders by size, with the unknown sizes last", () => {
    const sorted = sortItems(
      [item("c", { size: 30 }), item("n", { size: null }), item("a", { size: 5 }), item("m", { size: null })],
      "size",
    );
    expect(names(sorted)).toEqual(["a", "c", "n", "m"]);
  });

  it("reverses size on desc but still keeps the unknown sizes last", () => {
    const sorted = sortItems(
      [item("c", { size: 30 }), item("n", { size: null }), item("a", { size: 5 })],
      "size",
      "desc",
    );
    expect(names(sorted)).toEqual(["c", "a", "n"]);
  });

  it("treats a folder's null size as unknown rather than as zero", () => {
    // A folder reports no size; sorting it to the top of "largest first" would be a lie.
    const sorted = sortItems(
      [item("big.bin", { size: 100 }), item("sub", { kind: "folder" }), item("small.bin", { size: 1 })],
      "size",
      "desc",
    );
    expect(names(sorted)).toEqual(["sub", "big.bin", "small.bin"]);
  });

  it("orders by modified, with the unknown dates last", () => {
    const sorted = sortItems(
      [
        item("b", { modified: "2024-06-01T00:00:00Z" }),
        item("x", { modified: null }),
        item("a", { modified: "2020-01-01T00:00:00Z" }),
        item("c", { modified: "2025-01-01T00:00:00Z" }),
      ],
      "modified",
    );
    expect(names(sorted)).toEqual(["a", "b", "c", "x"]);
  });

  it("puts the newest first on desc, which is what the 时间 sort wants", () => {
    const sorted = sortItems(
      [
        item("b", { modified: "2024-06-01T00:00:00Z" }),
        item("x", { modified: null }),
        item("a", { modified: "2020-01-01T00:00:00Z" }),
      ],
      "modified",
      "desc",
    );
    expect(names(sorted)).toEqual(["b", "a", "x"]);
  });

  it("never mutates the array it is given", () => {
    const original = [item("b"), item("a")];
    const snapshot = names(original);
    sortItems(original, "name");
    expect(names(original)).toEqual(snapshot);
  });

  it("returns an empty listing unchanged", () => {
    expect(sortItems([], "name")).toEqual([]);
  });

  it("defaults to ascending, so a caller that names no direction gets the plain order", () => {
    expect(names(sortItems([item("b"), item("a")], "name"))).toEqual(["a", "b"]);
  });
});
