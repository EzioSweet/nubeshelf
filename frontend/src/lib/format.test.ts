import { describe, expect, it } from "vitest";

import { formatDate, formatAgo, formatClock, formatSize, HIDDEN_ROW_HINT, HIDDEN_ROW_LABEL, isHiddenRow, kindIcon, kindLabel, logoImage } from "./format";
import type { ItemKind } from "../types";

describe("formatSize", () => {
  it("says nothing for a size the drive does not report", () => {
    // A folder has no size; a dash beats a fake "0 B".
    expect(formatSize(null)).toBe("");
  });

  it("counts bytes below the first threshold exactly", () => {
    expect(formatSize(0)).toBe("0 B");
    expect(formatSize(1)).toBe("1 B");
    expect(formatSize(1023)).toBe("1023 B");
  });

  it("switches unit at each 1024 and keeps one decimal", () => {
    expect(formatSize(1024)).toBe("1 KB");
    expect(formatSize(1536)).toBe("1.5 KB");
    expect(formatSize(1024 * 1024)).toBe("1 MB");
    expect(formatSize(1024 * 1024 * 1024)).toBe("1 GB");
    expect(formatSize(1024 ** 4)).toBe("1 TB");
  });

  it("rounds a large value to one decimal rather than spilling digits", () => {
    expect(formatSize(1536 * 1024)).toBe("1.5 MB");
    expect(formatSize(1024 * 1024 * 100 + 1024 * 1024 * 50)).toBe("150 MB");
  });

  it("drops a pointless .0", () => {
    expect(formatSize(2 * 1024 * 1024)).toBe("2 MB");
  });
});

describe("formatDate", () => {
  it("says nothing for a date the drive does not report", () => {
    expect(formatDate(null)).toBe("");
  });

  it("renders a timestamp as a local date and time", () => {
    // The exact text depends on the machine's zone, so the shape is what can be asserted here.
    const text = formatDate("2024-06-01T12:33:00Z");
    expect(text).toMatch(/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}$/);
    expect(text.startsWith("2024-06-0")).toBe(true);
  });

  it("renders a timestamp as a local date and time", () => {
    // The exact text depends on the machine's zone, so only the shape is asserted here.
    expect(formatDate("2024-06-01T12:33:00Z")).toMatch(/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}$/);
  });

  it("pads a single-digit month, and keeps every field two digits wide", () => {
    // The zone decides the day and the hour (some zones are half-hour offsets), so the month is the
    // one field a fixed UTC timestamp pins — plus the shape, which must never come out as `1:4`.
    expect(formatDate("2024-01-15T12:04:00Z")).toMatch(/^2024-01-\d{2} \d{2}:\d{2}$/);
  });

  it("survives a timestamp it cannot parse", () => {
    // The server passes Graph's strings through; a malformed one must not take the listing down.
    expect(formatDate("not a date")).toBe("");
  });
});

describe("formatClock", () => {
  it("says nothing for a duration the media never reported", () => {
    // A stream mid-load has no duration; printing 0:00 would claim a zero-length file.
    expect(formatClock(null)).toBe("");
    expect(formatClock(Number.NaN)).toBe("");
    expect(formatClock(Infinity)).toBe("");
    expect(formatClock(-1)).toBe("");
  });

  it("counts whole seconds and pads the seconds field", () => {
    expect(formatClock(0)).toBe("0:00");
    expect(formatClock(9)).toBe("0:09");
    expect(formatClock(65)).toBe("1:05");
    expect(formatClock(599.9)).toBe("9:59");
  });

  it("switches to hours past an hour, padding both low fields", () => {
    expect(formatClock(3600)).toBe("1:00:00");
    expect(formatClock(3725)).toBe("1:02:05");
    expect(formatClock(7325)).toBe("2:02:05");
  });
});

describe("formatAgo", () => {
  const now = 1_700_000_000_000;
  const MIN = 60_000;
  const HOUR = 3_600_000;
  const DAY = 86_400_000;

  it("says 刚刚 for anything under a minute old", () => {
    expect(formatAgo(now, now)).toBe("刚刚");
    expect(formatAgo(now - 59_000, now)).toBe("刚刚");
  });

  it("counts minutes, then hours, then days", () => {
    expect(formatAgo(now - MIN, now)).toBe("1 分钟前");
    expect(formatAgo(now - 59 * MIN, now)).toBe("59 分钟前");
    expect(formatAgo(now - HOUR, now)).toBe("1 小时前");
    expect(formatAgo(now - 23 * HOUR, now)).toBe("23 小时前");
    expect(formatAgo(now - DAY, now)).toBe("1 天前");
    expect(formatAgo(now - 6 * DAY, now)).toBe("6 天前");
  });

  it("switches to a date past a week, when relative stops being information", () => {
    expect(formatAgo(now - 7 * DAY, now)).toMatch(/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}$/);
  });

  it("rounds a partial unit down, so 'almost 2 hours' is still 1 小时前", () => {
    expect(formatAgo(now - (2 * HOUR - 1000), now)).toBe("1 小时前");
  });

  it("reads a timestamp ahead of now as 刚刚 rather than a negative count", () => {
    // The server writes these numbers, so a skew between its clock and this browser's is ordinary.
    expect(formatAgo(now + 5 * MIN, now)).toBe("刚刚");
  });

  it("says nothing for a value that is not a number", () => {
    expect(formatAgo(Number.NaN, now)).toBe("");
    expect(formatAgo(now, Number.NaN)).toBe("");
  });
});

describe("kindIcon", () => {
  it("gives every kind an icon, so no row is blank", () => {
    const kinds: ItemKind[] = ["folder", "image", "video", "audio", "file"];
    for (const kind of kinds) {
      expect(kindIcon(kind)).not.toBe("");
    }
    // Distinct per kind: a video must not read as a document.
    expect(new Set(kinds.map(kindIcon)).size).toBe(kinds.length);
  });
});

describe("kindLabel", () => {
  it("names every kind in Chinese", () => {
    const kinds: ItemKind[] = ["folder", "image", "video", "audio", "file"];
    for (const kind of kinds) {
      expect(kindLabel(kind)).not.toBe("");
    }
    expect(kindLabel("folder")).toBe("文件夹");
  });
});

describe("logoImage", () => {
  it("reads an absolute http(s) address as an image", () => {
    expect(logoImage("https://cdn.example.com/logo.png")).toBe("https://cdn.example.com/logo.png");
    expect(logoImage("http://10.0.0.5:8080/a.png")).toBe("http://10.0.0.5:8080/a.png");
    expect(logoImage("  https://example.com/x.png  ")).toBe("https://example.com/x.png");
  });

  it("reads a root-relative path as an image", () => {
    expect(logoImage("/logo.png")).toBe("/logo.png");
  });

  it("leaves an emoji or a word as text", () => {
    for (const text of ["", "   ", "🗂️", "云", "My Drive"]) {
      expect(logoImage(text)).toBeNull();
    }
  });

  it("refuses every scheme that is not an image protocol", () => {
    // The value ends up in an `<img src>`, so nothing that could be read as script or as inline content
    // of another document belongs there.
    for (const hostile of [
      "javascript:alert(1)",
      "data:text/html;base64,PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==",
      "//evil.example/logo.png",
      "HTTPSX://example/logo.png",
    ]) {
      expect(logoImage(hostile)).toBeNull();
    }
  });
});

describe("isHiddenRow", () => {
  it("fires only when both name and path are gone", () => {
    // The server redacts the pair together (`hide` in `src/web/api.rs`); one alone is a different
    // problem and must not be reported as a lock.
    expect(isHiddenRow("", "")).toBe(true);
    expect(isHiddenRow("a.mp4", "/相册/a.mp4")).toBe(false);
    expect(isHiddenRow("", "/相册/a.mp4")).toBe(false);
    expect(isHiddenRow("a.mp4", "")).toBe(false);
  });

  it("says what a hidden row is, in Chinese", () => {
    expect(HIDDEN_ROW_LABEL).not.toBe("");
    expect(HIDDEN_ROW_HINT).toContain("解锁");
  });
});
