/**
 * Drive paths as the frontend sees them: split, join, and cross the URL boundary correctly.
 *
 * Normalisation itself (case folding, NFC, rejecting `..`) belongs to the backend's
 * `normalize_path`, so nothing here rewrites a segment's characters — the frontend's only job is to
 * make sure the server receives the name the visitor meant. Two boundaries matter:
 *
 * - **The query** (`GET /api/list?path=…`) is built by `apiUrl` with `URLSearchParams`, which
 *   escapes everything unsafe. `encodeApiPath` is the path-form equivalent, used for URLs the
 *   frontend puts in the address bar.
 * - **The router's splat** arrives still percent-encoded (`%E7%9B%B8%E5%86%8C/x` for `/相册/x`), so
 *   `decodeSplatParam` turns it back into a drive path before anything calls the API. Skipping that
 *   step asks the server for a directory literally named `%E7%9B%B8%E5%86%8C`. `canonicalSplat` is the
 *   other direction: it repairs an address bar that never went through the encoder.
 */

/** The label for the drive root, where a path has no last segment to show. */
const ROOT_LABEL = "根目录";

/**
 * The segments of a drive path, without the leading empty one a leading slash produces.
 *
 * Empty segments are dropped rather than kept: the backend answers 400 for `/a//b`, so a doubled
 * slash in a hand-typed URL must not be sent on. A segment that *is* `.` or `..` survives — the
 * server rejects those, and silently rewriting them here would hide the reason a path fails.
 */
export function splitPath(p: string): string[] {
  return p.split("/").filter(Boolean);
}

/**
 * Joins segments (or whole paths) into an absolute drive path.
 *
 * Each argument is split first, so `joinPath("/相册/", "2024")` and `joinPath("相册", "2024")` agree.
 * With nothing to join the answer is the root.
 */
export function joinPath(...segments: string[]): string {
  const parts = segments.flatMap(splitPath);
  return parts.length === 0 ? "/" : `/${parts.join("/")}`;
}

/**
 * Reduces a drive path to the shape the app uses internally: one leading slash, no trailing one.
 *
 * The root is `/`, never `""`, so a caller can compare paths and build crumbs without special-casing
 * an empty string.
 */
export function normalizeDrivePath(p: string): string {
  return joinPath(p);
}

/** The directory one level up, or `/` when already at the root. */
export function parentPath(p: string): string {
  const parts = splitPath(p);
  parts.pop();
  return joinPath(...parts);
}

/** The path of `name` inside `dir`. */
export function childPath(dir: string, name: string): string {
  return joinPath(dir, name);
}

/**
 * Percent-encodes a drive path for use as a *path*, segment by segment.
 *
 * `encodeURIComponent` on the whole path would eat the `/` separators; on one segment at a time it
 * escapes exactly what a URL cannot carry — `#` (a fragment), `?` (a query), `%` (an escape introducer),
 * a space, and non-ASCII. The `%` case is the one that bites: a folder really called `My%20Photos`
 * must go out as `My%2520Photos`, because the server decodes once and never re-decodes.
 *
 * An apostrophe is left literal, as `encodeURIComponent` does: it is a valid path character.
 */
export function encodeApiPath(p: string): string {
  const parts = splitPath(p).map(encodeURIComponent);
  return parts.length === 0 ? "/" : `/${parts.join("/")}`;
}

/**
 * Decodes one URL segment, and refuses a decode that would change the path's shape.
 *
 * Two failures are both answered by keeping the segment as it stands:
 *
 * - A malformed escape (`100%`, `%E4%B8%`) throws from `decodeURIComponent`. A half-typed address
 *   bar must produce a listing request for a name that does not exist, not a crashed page.
 * - A decode that yields `/` (`%2F`) would turn one segment into two, so a name that cannot exist on
 *   OneDrive could smuggle a different directory into the request. It stays literal instead.
 */
function decodeSegment(segment: string): string {
  if (!segment.includes("%")) {
    return segment;
  }
  try {
    const decoded = decodeURIComponent(segment);
    return decoded.includes("/") ? segment : decoded;
  } catch {
    return segment;
  }
}

/**
 * The drive path a router splat param stands for.
 *
 * The splat is handed over still encoded, segment by segment, so each is decoded on its own (which is
 * what makes the `%2F` rule above expressible). An absent or empty splat is the drive root — the
 * catch-all `/*path` matches `/` with an empty remainder.
 */
export function decodeSplatParam(raw: string | undefined): string {
  if (raw === undefined || raw === "") {
    return "/";
  }
  return joinPath(...splitPath(raw).map(decodeSegment));
}

/**
 * The encoded form a splat param *should* have, or `""` when it already does.
 *
 * A folder click always produces a well-encoded path, but the address bar does not: a hand-typed or
 * pasted path can arrive raw (`相册/x`), half-encoded, or with a bare percent (`100%`) — and the bare
 * percent is fatal, because the router's own link matching runs `decodeURI(location.pathname)` and
 * that throws a URIError the app cannot recover from (verified against @solidjs/router 1.0.3 with a
 * built bundle: the view never finishes rendering and stays on 加载中…).
 *
 * So the canonical form is "decode each segment the way `decodeSplatParam` would, then re-encode": a
 * broken escape survives the decode literally and comes back as `%25`, i.e. the URL is rewritten to
 * the only name it could mean — a folder actually called `100%`. A canonical path is always its own
 * canonical form, so a caller that navigates only on a difference cannot loop.
 *
 * This is the helper behind `canonicalPathname`, which is what the app entry actually uses: the fix
 * belongs at the boundary, before the router can read a pathname it cannot decode.
 */
export function canonicalSplat(raw: string | undefined): string {
  const parts = raw === undefined ? [] : splitPath(raw);
  if (parts.length === 0) {
    // The root, in whichever spelling (`""`, `"/"`, `"//"`) the router handed it over: there is no
    // canonical form to move it to, and `""` is what tells the caller to leave the URL alone.
    return "";
  }
  const canonical = parts.map(decodeSegment).map(encodeURIComponent).join("/");
  return canonical === raw ? "" : canonical;
}

/**
 * The canonical form of a whole `location.pathname`, or `""` when it is already canonical.
 *
 * The one place that turns the address bar into a path the router can survive, so it can run *before*
 * `@solidjs/router` is handed the location — see `index.tsx`. The query and the hash are carried
 * through untouched: only the path part goes through the encoder, and only the path part can carry a
 * broken escape the router would trip over.
 *
 * Idempotent for the same reason `canonicalSplat` is, so a caller that rewrites only on a difference
 * cannot loop, and a canonical URL is never rewritten at all.
 */
export function canonicalPathname(pathname: string): string {
  const cut = pathname.search(/[?#]/);
  const bare = cut === -1 ? pathname : pathname.slice(0, cut);
  const suffix = cut === -1 ? "" : pathname.slice(cut);
  // `canonicalSplat` compares in splat form (no leading slash), so strip exactly one.
  const splat = bare.startsWith("/") ? bare.slice(1) : bare;
  const canonical = canonicalSplat(splat);
  return canonical === "" ? "" : `/${canonical}${suffix}`;
}

/** One crumb of the breadcrumb: what it says, and where clicking it goes. */
export interface Crumb {
  name: string;
  path: string;
}

/**
 * The chain of directories from the root down to `p`, `p` included.
 *
 * Each crumb carries its own absolute path, so a component can link every one of them without
 * rebuilding prefixes. The root is named rather than left blank, which is what makes the first crumb
 * a clickable home button.
 */
export function breadcrumbSegments(p: string): Crumb[] {
  const parts = splitPath(p);
  const crumbs: Crumb[] = [{ name: ROOT_LABEL, path: "/" }];
  parts.forEach((name, index) => {
    crumbs.push({ name, path: joinPath(...parts.slice(0, index + 1)) });
  });
  return crumbs;
}

/** The name to show for a path: its last segment, or 根目录 for the root itself. */
export function displayName(p: string): string {
  const parts = splitPath(p);
  return parts.length === 0 ? ROOT_LABEL : parts[parts.length - 1]!;
}

/** The one fold that lets two spellings of the same directory be compared. */
function foldSegment(segment: string): string {
  // `toLowerCase`, not `toLocaleLowerCase`: this fold is compared against a path the *server* normalised,
  // and Rust's `to_lowercase` is locale-independent. Under a Turkish locale `toLocaleLowerCase` folds
  // `IMG_001.JPG` to `ımg_001.jpg` (dotless ı), the comparison silently fails, and the breadcrumb shows
  // the server's lowercased spelling instead of the name on the card.
  return segment.normalize("NFC").toLowerCase();
}

/**
 * Whether two names mean the same file, ignoring case and Unicode spelling.
 *
 * The single fold the whole frontend uses for name comparisons — previously four hand-written copies, one
 * of which crossed the server boundary (see `foldSegment`). Locale-aware collation is deliberately not a
 * goal here: this decides *identity*, not display order, and `sortItems` is where a locale-aware compare
 * belongs.
 */
export function sameName(a: string, b: string): boolean {
  return foldSegment(a) === foldSegment(b);
}

/**
 * The real spelling of a path the server echoed in normalised form.
 *
 * `normalize_path` lowercases and NFC-normalises, so `/相册/Photos` comes back as `/相册/photos`. A UI
 * that shows the echo contradicts the card the visitor just clicked, so the answer is taken from
 * `requested` — which a folder click built out of the listing's own `name`, and is therefore the only
 * spelling here that carries the case the drive really has. The server's path is always a prefix of
 * the requested one once case is ignored, so the prefix of `requested` at the same depth is the same
 * directory.
 *
 * Falls back to the normalised path whenever the two do not line up (a hand-typed address, a folder
 * renamed between the two calls), because then there is nothing better to show.
 */
export function spellLike(requested: string, normalized: string): string {
  const wanted = splitPath(normalized);
  const parts = splitPath(requested);
  if (wanted.length === 0 || wanted.length > parts.length) {
    return normalizeDrivePath(normalized);
  }
  const prefix = parts.slice(0, wanted.length);
  const lines = prefix.every((part, index) => foldSegment(part) === wanted[index]);
  return lines ? joinPath(...prefix) : normalizeDrivePath(normalized);
}
