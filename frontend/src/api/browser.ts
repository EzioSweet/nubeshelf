/**
 * The file browser's two calls: list a directory, and unlock one.
 *
 * Fetching stays in `api/` — these build a URL or a body and hand it to `request`, so the error
 * envelope, the session cookie and the content-type behaviour are shared with the rest of the app
 * rather than restated. The store in `stores/browser.ts` decides what an answer *means*; this module
 * only asks for it.
 */

import { apiUrl, request } from "./client";
import { normalizeDrivePath } from "../lib/path";
import type { ListResponse } from "../types";

/**
 * `GET /api/list?path=…`: one directory's children, with the lock answer included.
 *
 * The path rides in the **query**, not the request path, so `URLSearchParams` does the escaping: a
 * name like `相册/100% #1.mp4` reaches the server intact (`#` would otherwise start a fragment and
 * `%` would introduce an escape the server then decodes). An empty path is left out entirely, which
 * the backend reads as the drive root.
 *
 * A locked directory is **not** an error here: the response is a 200 whose `locked` is true and whose
 * `lockedAt` names the ancestor that wants a password.
 */
export function listPath(path: string): Promise<ListResponse> {
  const normalized = normalizeDrivePath(path);
  // The root sends no `path` at all rather than `path=/`: the backend's `ListQuery` defaults an
  // absent parameter to the root, so the shorter URL is also the one that cannot disagree with it.
  return request<ListResponse>(apiUrl("/api/list", { path: normalized === "/" ? "" : normalized }));
}

/** `POST /api/unlock`: the body the backend expects. */
export interface UnlockPayload {
  path: string;
  password: string;
}

/**
 * `POST /api/unlock {path, password}` → `{path}`.
 *
 * `path` is the directory the visitor tried to open; the server resolves the nearest locked ancestor
 * itself and answers with the directory it actually unlocked, so a caller cannot unlock a directory
 * that carries no `.password`. A wrong password is 403 `unauthorized`, a path with no lock ancestor
 * is 404 `not_found`, and a broken `.password` is 502 — all of them `ApiError`s with the backend's
 * own Chinese message.
 *
 * CROSS-LAYER: callers pass the path the store holds, which is the *display* spelling (`/MyPhotos` for
 * a server echo of `/myphotos`) — see the note in `stores/browser.ts`. This is correct only because the
 * backend runs `normalize_path` on the body (`src/web/api.rs`), which lowercases + NFC-folds it back to
 * the directory the server itself named. A new caller that sends a display path somewhere else must
 * check that endpoint normalises too.
 */
export function postUnlock(path: string, password: string): Promise<{ path: string }> {
  const payload: UnlockPayload = { path: normalizeDrivePath(path), password };
  return request<{ path: string }>("/api/unlock", { method: "POST", body: JSON.stringify(payload) });
}
