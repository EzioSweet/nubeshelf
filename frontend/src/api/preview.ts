/**
 * The endpoints a preview and a listing read, and what each is for.
 *
 * They differ in ways the UI has to respect, so the choice of endpoint is a decision worth keeping in
 * one file rather than repeating a string at each call site:
 *
 * - `/api/stream` is playback. In the default `redirect` mode it answers 302 to Microsoft's CDN; in
 *   `proxy` mode it relays the bytes with `Range` support, which is what seeking needs.
 * - `/api/stream?download=1` is a download: always proxied, always
 *   `Content-Disposition: attachment` with the file's own name (spec §2 goal 6).
 * - `/api/preview` is always proxied and forces `Content-Disposition: inline` plus a content type
 *   derived from the extension. A redirect cannot render a PDF inline, because Microsoft picks the
 *   headers — so this is the only endpoint an `<iframe>` preview may use.
 * - `/api/raw` returns the file body as UTF-8 text, capped at 1 MiB; over the cap it is a 413 whose
 *   code is `too_large`.
 * - `/api/thumb` is a card thumbnail: 302 to a presigned thumbnail, or 404 when the drive has none.
 *
 * Every one of them runs the site-session and folder-lock checks first, so any of them can answer
 * `locked`. Every URL here is built by `apiUrl`, never by concatenation: a drive path carries `#`,
 * `%`, `+` and Chinese, and an unescaped `#` would silently truncate the path into a fragment.
 */

import { apiUrl, requestText } from "./client";

/**
 * `GET /api/stream?path=…` — the playback URL, for a video, an audio file or an image.
 *
 * One name for all three on purpose: the endpoint does not care what the bytes are, and two identical
 * helpers (`streamUrl` / `imageStreamUrl`) would only invite them to drift apart.
 */
export function streamUrl(path: string): string {
  return apiUrl("/api/stream", { path });
}

/**
 * `GET /api/stream?path=…&download=1` — the save-this-file URL (spec §6.4).
 *
 * A plain href, not a fetch: the browser keeps the original file name because the backend sets
 * `Content-Disposition: attachment` from the *un-normalised* path it was given. Redirect mode is
 * bypassed on purpose — the presigned CDN URL's own disposition is not ours to set, and the browser
 * would save a meaningless name.
 */
export function downloadUrl(path: string): string {
  return apiUrl("/api/stream", { path, download: "1" });
}

/** `GET /api/preview?path=…` — inline rendering, always proxied. The PDF goes here. */
export function previewUrl(path: string): string {
  return apiUrl("/api/preview", { path });
}

/**
 * `GET /api/thumb?path=…` — a card thumbnail (spec §7.3: 图片与视频取 `/api/thumb`).
 *
 * Used as an `<img>` src, never fetched: the endpoint answers 302 to a presigned URL, which the
 * browser follows on its own, and 404 when the drive has no thumbnail for the file — the case the
 * caller degrades to an emoji icon by handling `onerror`.
 */
export function thumbUrl(path: string): string {
  return apiUrl("/api/thumb", { path });
}

/**
 * `GET /api/raw?path=…` — a text file's body, at most 1 MiB.
 *
 * Rejects with the backend's `ApiError`, so a 413 arrives as code `too_large` and a locked subtree as
 * `locked`; the caller branches on those codes rather than on the Chinese message.
 */
export function rawText(path: string): Promise<string> {
  return requestText(apiUrl("/api/raw", { path }));
}
