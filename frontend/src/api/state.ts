/**
 * The three state endpoints: 播放进度, 收藏, 最近访问 (spec §6.8, §7.3).
 *
 * Transport only — a URL, a body, and whatever `request` decides an error means. What a *response*
 * implies for the UI (whether a position is worth sending, whether a revisit counts as a visit) lives
 * in `stores/progress.ts` and `stores/recent.ts`, which are the only callers of most of these.
 *
 * All seven require a site session when a site password is set, so all seven can answer 401
 * `unauthorized`; the folder-lock check does not apply to them (they are keyed by item id, not path).
 * The ids are OneDrive item ids — never paths — which is what makes a rename keep its progress and its
 * favourite attached to the file rather than to its name.
 */

import { apiUrl, request } from "./client";
import type { Favorite, ItemSnapshot, Progress, Recent } from "../types";

/**
 * `GET /api/progress?itemId=…` — a saved position, or a 404 `not_found` when there is none.
 *
 * Not used by the browser: the listing already carries `progress` on every media item (Task 13), so
 * asking again would be a second round trip for an answer already on screen. The endpoint stays
 * reachable for a deep link, where there is no listing to read.
 */
export function getProgress(itemId: string): Promise<Progress> {
  return request<Progress>(apiUrl("/api/progress", { itemId }));
}

/**
 * `PUT /api/progress {itemId, positionMs, durationMs}` — store a position, or clear one.
 *
 * The server deletes the row when `durationMs > 0 && positionMs >= durationMs` and stores it
 * otherwise, so `durationMs: 0` means "no completion signal" (a live stream) and *keeps* whatever was
 * there. Callers that mean "finished" must send a real duration; see `finishedReport`.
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
