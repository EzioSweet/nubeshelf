/**
 * The three state endpoints: 播放进度, 收藏, 最近访问 (spec §6.8, §7.3).
 *
 * Transport only — a URL, a body, and whatever `request` decides an error means. What a *response*
 * implies for the UI (whether a position is worth sending, whether a revisit counts as a visit) lives
 * in `stores/progress.ts` and `stores/recent.ts`, which are the only callers of most of these.
 *
 * All six require a site session when a site password is set, so all six can answer 401
 * `unauthorized`; the folder-lock check does not apply to them (they are keyed by item id, not path).
 * The ids are OneDrive item ids — never paths — which is what makes a rename keep its progress and its
 * favourite attached to the file rather than to its name.
 */

import { apiUrl, request } from "./client";
import type { Favorite, ItemSnapshot, Recent } from "../types";

/**
 * `PUT /api/progress {itemId, positionMs, durationMs}` — store a position, or clear one.
 *
 * The server deletes the row when `durationMs > 0 && positionMs >= durationMs` and stores it
 * otherwise, so `durationMs: 0` means "no completion signal" (a live stream) and *keeps* whatever was
 * there. Callers that mean "finished" must send a real duration; see `finishedReport`.
 *
 * There is no matching `GET` call in this module on purpose, and there is no such endpoint to call:
 * `GET /api/progress` was deleted (see README §9) because the frontend never needed it — the listing
 * already carries `progress` on every media item (Task 13), and the one case with no listing to read —
 * a deep link — has no item id to ask by, which is the flag both players read to skip reporting
 * entirely. A helper here would be a round trip no caller can make.
 */
export function putProgress(itemId: string, positionMs: number, durationMs: number): Promise<{ ok: boolean }> {
  return request<{ ok: boolean }>(apiUrl("/api/progress"), {
    method: "PUT",
    body: JSON.stringify({ itemId, positionMs, durationMs }),
  });
}

/** `GET /api/favorites` — newest first; re-adding an item keeps its original `addedAt`. */
export function listFavorites(): Promise<Favorite[]> {
  return request<Favorite[]>("/api/favorites");
}

/** `POST /api/favorites` — idempotent: the snapshot is refreshed, the order is not. */
export function addFavorite(snapshot: ItemSnapshot): Promise<{ ok: boolean }> {
  return request<{ ok: boolean }>("/api/favorites", { method: "POST", body: JSON.stringify(snapshot) });
}

/**
 * `DELETE /api/favorites?itemId=…`.
 *
 * The id is a query parameter rather than a path segment, so an id carrying anything unusual is escaped
 * by `apiUrl` like every other query in this app.
 */
export function removeFavorite(itemId: string): Promise<{ ok: boolean }> {
  return request<{ ok: boolean }>(apiUrl("/api/favorites", { itemId }), { method: "DELETE" });
}

/** `GET /api/recent` — newest first, trimmed to the 200 newest by the server. */
export function listRecent(): Promise<Recent[]> {
  return request<Recent[]>("/api/recent");
}

/** `POST /api/recent` — upserts on the item id, so a revisit moves the entry rather than adding one. */
export function addRecent(snapshot: ItemSnapshot): Promise<Recent> {
  return request<Recent>("/api/recent", { method: "POST", body: JSON.stringify(snapshot) });
}
