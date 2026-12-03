import { describe, expect, it } from "vitest";

import {
  breadcrumbSegments,
  canonicalPathname,
  canonicalSplat,
  childPath,
  decodeSplatParam,
  displayName,
  encodeApiPath,
  joinPath,
  normalizeDrivePath,
  parentPath,
  sameName,
  splitPath,
  spellLike,
} from "./path";
import { apiUrl } from "../api/client";

describe("splitPath", () => {
  it("drops the empty head and tail a leading or trailing slash produces", () => {
    expect(splitPath("/相册/2024")).toEqual(["相册", "2024"]);
    expect(splitPath("相册/2024")).toEqual(["相册", "2024"]);
    expect(splitPath("/相册/2024/")).toEqual(["相册", "2024"]);
  });

  it("reads the root as no segments at all", () => {
    expect(splitPath("/")).toEqual([]);
    expect(splitPath("")).toEqual([]);
  });

  it("collapses a doubled slash rather than yielding an empty segment", () => {
    // The backend answers 400 for an empty interior segment, so the frontend never sends one.
    expect(splitPath("/a//b")).toEqual(["a", "b"]);
  });

  it("keeps a segment that only looks like an escape, and leaves normalisation to the server", () => {
    // `..` is rejected by `normalize_path` server-side; the frontend must not silently rewrite it.
    expect(splitPath("/a/../b")).toEqual(["a", "..", "b"]);
    expect(splitPath("/./a")).toEqual([".", "a"]);
  });

  it("keeps the characters a real file name carries", () => {
    expect(splitPath("/相册/100% #1.mp4")).toEqual(["相册", "100% #1.mp4"]);
    expect(splitPath("/My%20Photos")).toEqual(["My%20Photos"]);
  });
});

describe("joinPath", () => {
  it("always yields an absolute path, and the root for nothing", () => {
    expect(joinPath()).toBe("/");
    expect(joinPath("")).toBe("/");
    expect(joinPath("/")).toBe("/");
    expect(joinPath("相册", "2024")).toBe("/相册/2024");
  });

  it("accepts segments that already carry slashes", () => {
    expect(joinPath("/相册", "/2024/")).toBe("/相册/2024");
    expect(joinPath("/相册/", "2024", "春节")).toBe("/相册/2024/春节");
  });

  it("is the inverse of splitPath for a normalised path", () => {
    for (const path of ["/", "/相册", "/相册/2024/春节", "/a/b/c"]) {
      expect(joinPath(...splitPath(path))).toBe(path);
    }
  });
});

describe("normalizeDrivePath", () => {
  it("puts exactly one slash in front and none behind", () => {
    expect(normalizeDrivePath("")).toBe("/");
    expect(normalizeDrivePath("/")).toBe("/");
    expect(normalizeDrivePath("相册")).toBe("/相册");
    expect(normalizeDrivePath("/相册/")).toBe("/相册");
    expect(normalizeDrivePath("//相册//2024//")).toBe("/相册/2024");
  });
});

describe("parentPath / childPath", () => {
  it("walks one segment up, and stops at the root", () => {
    expect(parentPath("/相册/2024")).toBe("/相册");
    expect(parentPath("/相册")).toBe("/");
    expect(parentPath("/")).toBe("/");
  });

  it("appends a name without doubling the separator", () => {
    expect(childPath("/", "相册")).toBe("/相册");
    expect(childPath("/相册", "2024")).toBe("/相册/2024");
    // A name never contains a slash on OneDrive, but a stray one must not break the path shape.
    expect(childPath("/相册", "a/b")).toBe("/相册/a/b");
  });
});

describe("encodeApiPath", () => {
  it("encodes each segment on its own, leaving / as the separator", () => {
    expect(encodeApiPath("/相册/2024")).toBe("/%E7%9B%B8%E5%86%8C/2024");
    expect(encodeApiPath("/a b/c#d")).toBe("/a%20b/c%23d");
    expect(encodeApiPath("/")).toBe("/");
  });

  it("escapes a percent sign so an already-encoded-looking name stays literal", () => {
    // A file really called `My%20Photos` must not arrive at the server as `My Photos`: the backend
    // normalises an already-decoded path and never decodes it again.
    expect(encodeApiPath("/My%20Photos")).toBe("/My%2520Photos");
    expect(encodeApiPath("/100% #1.mp4")).toBe("/100%25%20%231.mp4");
  });

  it("encodes the characters that would otherwise be read as a query or a fragment", () => {
    expect(encodeApiPath("/a?b")).toBe("/a%3Fb");
    expect(encodeApiPath("/a+b")).toBe("/a%2Bb");
    expect(encodeApiPath("/it's")).toBe("/it's");
  });
});

describe("the query round trip", () => {
  /** What the backend's query decoder sees for `GET /api/list?path=…`. */
  function decodedQueryPath(path: string): string {
    const url = new URL(apiUrl("/api/list", { path }), "http://x");
    return url.searchParams.get("path") ?? "";
  }

  it("carries 相册/100% #1.mp4 through the query untouched", () => {
    // The brief's case: `#`, `%`, a space and Chinese, in one name.
    const path = "/相册/100% #1.mp4";
    expect(decodedQueryPath(path)).toBe(path);
  });

  it("carries every awkward character the plan names through untouched", () => {
    for (const path of [
      "/a#b",
      "/a?b",
      "/a%b",
      "/a+b",
      "/it's",
      "/a b",
      "/📷 相册/春节 2024",
      "/My%20Photos",
      "/100%",
      "/~tilde-_.()",
    ]) {
      expect(decodedQueryPath(path), path).toBe(path);
    }
  });

  it("survives a name that is itself a percent-encoding of something else", () => {
    // `%20` in the *name* has to reach the server as the three characters `%`, `2`, `0`.
    expect(decodedQueryPath("/My%20Photos")).toBe("/My%20Photos");
    expect(decodedQueryPath("/%E7%9B%B8%E5%86%8C")).toBe("/%E7%9B%B8%E5%86%8C");
  });

  it("agrees with encodeApiPath about what a literal percent looks like", () => {
    // Query form (URLSearchParams) and path form (encodeURIComponent per segment) must escape `%`
    // the same way, or one of the two endpoints would read a different name.
    expect(encodeApiPath("/My%20Photos")).toBe("/My%2520Photos");
    expect(new URL(apiUrl("/api/list", { path: "/My%20Photos" }), "http://x").search).toBe(
      "?path=%2FMy%2520Photos",
    );
  });
});

describe("decodeSplatParam", () => {
  it("turns the router's still-encoded splat back into a drive path", () => {
    // `props.params.path` arrives percent-encoded: the router hands over the pathname segments.
    expect(decodeSplatParam("%E7%9B%B8%E5%86%8C/x")).toBe("/相册/x");
    expect(decodeSplatParam("相册/x")).toBe("/相册/x");
  });

  it("reads an absent or empty splat as the drive root", () => {
    expect(decodeSplatParam(undefined)).toBe("/");
    expect(decodeSplatParam("")).toBe("/");
    expect(decodeSplatParam("/")).toBe("/");
  });

  it("decodes the punctuation a file name really carries", () => {
    expect(decodeSplatParam("a%20b/c%23d")).toBe("/a b/c#d");
    expect(decodeSplatParam("a%3Fb/%2B")).toBe("/a?b/+");
    expect(decodeSplatParam("it%27s")).toBe("/it's");
    expect(decodeSplatParam("%F0%9F%93%B7")).toBe("/📷");
  });

  it("keeps a literal percent in the name, and does not invent one", () => {
    // `/My%2520Photos` is the URL for a folder literally named `My%20Photos`.
    expect(decodeSplatParam("My%2520Photos")).toBe("/My%20Photos");
    // A name typed straight into the address bar keeps its `%` sequence: the browser hands over
    // `My%20Photos`, which means a space, and a *second* decode would eat it.
    expect(decodeSplatParam("My%20Photos")).toBe("/My Photos");
  });

  it("refuses a decoded slash, which would invent a path segment", () => {
    // No drive item name can contain `/`, so `%2F` in a segment is either a typo or an attack: it
    // stays literal rather than splitting one directory into two.
    expect(decodeSplatParam("a%2Fb")).toBe("/a%2Fb");
    expect(decodeSplatParam("a%2fb")).toBe("/a%2fb");
  });

  it("falls back to the raw value on a malformed escape instead of throwing", () => {
    // A half-typed URL must not take the app down with a URIError.
    expect(decodeSplatParam("100%")).toBe("/100%");
    expect(decodeSplatParam("a/%E4%B8%")).toBe("/a/%E4%B8%");
    expect(decodeSplatParam("bad%zz")).toBe("/bad%zz");
    // Only the broken segment is left alone; the good ones still decode.
    expect(decodeSplatParam("%E7%9B%B8%E5%86%8C/%")).toBe("/相册/%");
  });

  it("is the inverse of encodeApiPath, which is what a folder click must satisfy", () => {
    for (const path of [
      "/",
      "/相册",
      "/相册/100% #1.mp4",
      "/My%20Photos",
      "/a?b/c#d",
      "/📷 相册",
      "/it's",
    ]) {
      expect(decodeSplatParam(encodeApiPath(path).slice(1)), path).toBe(path);
    }
  });
});

describe("canonicalSplat", () => {
  it("leaves a well-encoded path alone, so no navigation is rewritten", () => {
    // The whole point: a normal folder click must not trigger a second navigation. `""` is the
    // caller's signal for "already canonical", whatever the spelling of the root was.
    for (const raw of ["", "/", "//", "a", "a/b", "%E7%9B%B8%E5%86%8C/2024", "a%20b", "My%2520Photos", "a%3Fb"]) {
      expect(canonicalSplat(raw), raw).toBe("");
    }
  });

  it("rewrites a raw path typed into the address bar into its encoded form", () => {
    // A hand-typed `/相册` is handed over as `%E7%9B%B8%E5%86%8C` by the browser, but a pasted raw path
    // or a bare `100%` is not — and the raw forms are what break the router's own link matching.
    expect(canonicalSplat("100%")).toBe("100%25");
    expect(canonicalSplat("a/%")).toBe("a/%25");
    expect(canonicalSplat("a%2Fb")).toBe("a%252Fb");
  });

  it("rewrites a lowercase escape into the uppercase form encodeURIComponent produces", () => {
    expect(canonicalSplat("%e7%9b%b8")).toBe("%E7%9B%B8");
  });

  it("is idempotent: rewriting a rewritten path changes nothing", () => {
    // The view navigates on the difference, so a second rewrite would be a redirect loop.
    for (const raw of ["100%", "a%2Fb", "%e7%9b%b8", "/", "a//b", "相册/x"]) {
      const once = canonicalSplat(raw);
      expect(canonicalSplat(once === "" ? raw : once), raw).toBe("");
    }
  });

  it("collapses the shapes that are not a path the server would accept", () => {
    expect(canonicalSplat(undefined)).toBe("");
    expect(canonicalSplat("a//b")).toBe("a/b");
  });

  it("agrees with decodeSplatParam about what a path means", () => {
    // Rewriting the URL must not change which directory the path stands for.
    for (const raw of ["100%", "a%2Fb", "%E7%9B%B8%E5%86%8C/x", "My%2520Photos", "a%20b"]) {
      const canonical = canonicalSplat(raw);
      expect(decodeSplatParam(canonical === "" ? raw : canonical), raw).toBe(decodeSplatParam(raw));
    }
  });
});

describe("canonicalPathname", () => {
  it("leaves a canonical pathname alone, so the boundary rewrites nothing", () => {
    // The normal case, and the reason the rewrite cannot loop or fight the landing guard: the entry
    // point only touches the address bar when it has somewhere to move it.
    for (const pathname of ["/", "", "/a", "/a/b", "/%E7%9B%B8%E5%86%8C/2024", "/setup", "/login?next=/x"]) {
      expect(canonicalPathname(pathname), pathname).toBe("");
    }
  });

  it("repairs the pathname a hand-typed address produces", () => {
    // This is the case the router cannot read: a bare `%` makes its `<A>` active-state memo throw.
    expect(canonicalPathname("/100%")).toBe("/100%25");
    expect(canonicalPathname("/a/%")).toBe("/a/%25");
    expect(canonicalPathname("/a%2Fb")).toBe("/a%252Fb");
  });

  it("carries the query and the hash through untouched", () => {
    // Only the path part goes to the server, and only the path part can carry a broken escape; the
    // rest belongs to whoever put it there (a fragment, a preview query) and must survive the rewrite.
    expect(canonicalPathname("/100%?x=1")).toBe("/100%25?x=1");
    expect(canonicalPathname("/100%#top")).toBe("/100%25#top");
    expect(canonicalPathname("/100%?x=1#top")).toBe("/100%25?x=1#top");
  });

  it("is idempotent: rewriting a rewritten pathname changes nothing", () => {
    // The caller rewrites only on a difference, so a second rewrite would be a replaceState loop.
    for (const pathname of ["/100%", "/a%2Fb", "/%e7%9b%b8", "/a//b", "/相册/x"]) {
      const once = canonicalPathname(pathname);
      expect(canonicalPathname(once === "" ? pathname : once), pathname).toBe("");
    }
  });

  it("agrees with decodeSplatParam about which directory the pathname means", () => {
    // The rewrite is a spelling fix only: the same URL must still list the same folder.
    for (const pathname of ["/100%", "/a%2Fb", "/%E7%9B%B8%E5%86%8C/x", "/My%2520Photos", "/a%20b"]) {
      const canonical = canonicalPathname(pathname);
      const after = canonical === "" ? pathname : canonical;
      expect(decodeSplatParam(after.slice(1).split(/[?#]/, 1)[0]), pathname).toBe(
        decodeSplatParam(pathname.slice(1).split(/[?#]/, 1)[0]),
      );
    }
  });
});

describe("spellLike", () => {
  it("keeps the visitor's spelling when the server only folded it", () => {
    // `normalize_path` lowercases, so the echo of `/相册/Photos` is `/相册/photos`; the UI must show the
    // name the card carried, not the fold.
    expect(spellLike("/相册/Photos", "/相册/photos")).toBe("/相册/Photos");
    expect(spellLike("/MyPhotos/2024", "/myphotos/2024")).toBe("/MyPhotos/2024");
  });

  it("agrees on the root, whichever side is empty", () => {
    expect(spellLike("/相册", "/")).toBe("/");
    expect(spellLike("/", "/")).toBe("/");
  });

  it("falls back to the normalised path when the two do not line up", () => {
    // A hand-typed address, or a folder renamed between the two calls: there is no better spelling.
    expect(spellLike("/相册", "/其他")).toBe("/其他");
    expect(spellLike("/相册", "/相册/2024")).toBe("/相册/2024");
  });

  it("matches the server's own NFC fold, not just case", () => {
    // A decomposed "e" + U+0301 and a precomposed U+00E9 name the same directory server-side, so the
    // visitor's spelling still wins when the two shapes differ.
    const decomposed = "/caf\u0065\u0301/2024";
    const precomposed = "/caf\u00e9/2024";
    expect(spellLike(decomposed, precomposed)).toBe(decomposed);
  });

  it("folds the way the server folds even under a Turkish locale", () => {
    // The one cross-boundary fold in the frontend is compared against a path Rust normalised with
    // `to_lowercase`, which is locale-independent. `toLocaleLowerCase` is not: in Turkish `I` folds to
    // `ı` (dotless), so `IMG_001.JPG` would become `ımg_001.jpg`, the comparison would fail, and the
    // breadcrumb would fall back to the server's lowercased spelling instead of the name on the card.
    //
    // The test runner's own locale is fixed (zh-CN, where the two folds happen to agree for every BMP
    // codepoint — verified), so the only honest way to exercise the difference is to make the locale-
    // aware fold behave the way a Turkish browser's does. If the implementation calls `toLowerCase`, the
    // stub is never reached and the assertion holds; if it calls `toLocaleLowerCase`, the stub bites.
    const original = String.prototype.toLocaleLowerCase;
    String.prototype.toLocaleLowerCase = function (this: string, locale?: string): string {
      // Turkish folds `I` to dotless `ı`; applied to the input, since folding first would remove the
      // very character the locale treats specially.
      return original.call(this.replaceAll("I", "\u0131"), locale ?? "tr");
    };
    try {
      expect(spellLike("/相册/IMG_001.JPG", "/相册/img_001.jpg")).toBe("/相册/IMG_001.JPG");
      expect(sameName("IMG_001.JPG", "img_001.jpg")).toBe(true);
      // The stub really is live in this block, or the two assertions above would prove nothing.
      expect("IMG".toLocaleLowerCase()).toBe("\u0131mg");
    } finally {
      String.prototype.toLocaleLowerCase = original;
    }
  });
});

describe("sameName", () => {
  it("folds case and Unicode shape, and nothing else", () => {
    expect(sameName("A.JPG", "a.jpg")).toBe(true);
    expect(sameName("caf\u0065\u0301", "caf\u00e9")).toBe(true);
    expect(sameName("a.jpg", "b.jpg")).toBe(false);
    expect(sameName("a.jpg", "a.jpg ")).toBe(false);
  });

  it("is the fold the whole frontend shares", () => {
    // Four hand-written copies used to do this job, one of which crossed the server boundary (I7/I8).
    // The shared one is locale-independent, so a name compared against a server value cannot drift.
    expect(sameName("İ", "i")).toBe(false);
  });
});

describe("breadcrumbSegments", () => {
  it("names every step with the path it leads to", () => {
    expect(breadcrumbSegments("/相册/2024")).toEqual([
      { name: "根目录", path: "/" },
      { name: "相册", path: "/相册" },
      { name: "2024", path: "/相册/2024" },
    ]);
  });

  it("is just the root itself when there is nothing to walk", () => {
    expect(breadcrumbSegments("/")).toEqual([{ name: "根目录", path: "/" }]);
    expect(breadcrumbSegments("")).toEqual([{ name: "根目录", path: "/" }]);
  });

  it("carries the awkward characters through into both the name and the path", () => {
    expect(breadcrumbSegments("/相册/100% #1")).toEqual([
      { name: "根目录", path: "/" },
      { name: "相册", path: "/相册" },
      { name: "100% #1", path: "/相册/100% #1" },
    ]);
  });

  it("labels the root in Chinese rather than leaving the first crumb blank", () => {
    expect(breadcrumbSegments("/")[0]!.name).toBe("根目录");
  });
});

describe("displayName", () => {
  it("names the drive root for the empty path", () => {
    expect(displayName("/")).toBe("根目录");
    expect(displayName("")).toBe("根目录");
  });

  it("takes the last segment, with or without a trailing slash", () => {
    expect(displayName("/相册/2024")).toBe("2024");
    expect(displayName("/相册/2024/")).toBe("2024");
    expect(displayName("/相册/100% #1")).toBe("100% #1");
  });
});

