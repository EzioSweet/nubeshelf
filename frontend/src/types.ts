/**
 * The wire types of the JSON API, mirroring `src/web/api.rs` field for field.
 *
 * Every field is camelCase: the backend serialises with `#[serde(rename_all = "camelCase")]`.
 * Nothing here is configurable at runtime — the backend reads no config file and no environment
 * variable, so the frontend reads none either.
 */

/** How media reaches the browser: a Graph direct link, or relayed through this server. */
export type StreamMode = "redirect" | "proxy";

/** The five kinds the backend classifies a drive item into. */
export type ItemKind = "folder" | "image" | "video" | "audio" | "file";

/**
 * How far into a media file playback had reached.
 *
 * The backend stores an `updatedAt` alongside these two numbers, but deliberately does not put it on
 * the wire, so it is absent here too.
 */
export interface Progress {
  positionMs: number;
  durationMs: number;
}

/** A single drive entry as returned by the listing. */
export interface Item {
  id: string;
  name: string;
  kind: ItemKind;
  /** `null` for a folder. */
  size: number | null;
  /** ISO 8601, `null` when the drive does not report one. */
  modified: string | null;
  /** Only ever set for image/video/audio; a folder or an ordinary file has no playback position. */
  progress: Progress | null;
}

/** Values the setup form and the settings panel start from. The secret itself is never sent down. */
export interface Prefill {
  tenant: string;
  clientId: string;
  redirectUri: string;
  hasClientSecret: boolean;
  siteTitle: string;
  siteLogo: string;
  streamMode: StreamMode;
}

/**
 * `GET /api/settings` — the stored settings, for the settings panel.
 *
 * The wizard's prefill plus one flag: `siteAuthRequired` says a site password is set, which is all the
 * panel can know about it — the password itself, like the Azure secret, is never on the wire. That
 * absence is what makes "blank means keep" the only workable rule for both fields.
 */
export interface SettingsView extends Prefill {
  siteAuthRequired: boolean;
}

/** `GET /api/config` — the landing state machine's whole input. */
export interface Config {
  siteTitle: string;
  siteLogo: string;
  siteAuthRequired: boolean;
  authorized: boolean;
  setupRequired: boolean;
  prefill: Prefill;
}

/** `GET /api/me` — whether the session cookie is valid, and whether one is needed at all. */
export interface MeResponse {
  authenticated: boolean;
  siteAuthRequired: boolean;
}

/**
 * `GET /api/list`. When `locked` is true the directory demands a password: `items` is empty and
 * `lockedAt` names the ancestor that wants unlocking.
 */
export interface ListResponse {
  path: string;
  locked: boolean;
  lockedAt: string | null;
  truncated: boolean;
  items: Item[];
}

/**
 * The body both `POST /api/favorites` and `POST /api/recent` accept.
 *
 * The backend decodes one `ItemBody` for the two endpoints (`src/web/api.rs`) and stores the four fields
 * verbatim, which is why `kind` is a free string here while `Item.kind` is the closed five-way union: the
 * server never validates it, so whatever the listing said round-trips. `stores/snapshot.ts` is what builds
 * one from an `Item`; nothing else should have to guess at the field names.
 */
export interface ItemSnapshot {
  itemId: string;
  name: string;
  path: string;
  kind: string;
}

/** A favourited item; the panel shows this snapshot rather than re-resolving the item. */
export interface Favorite {
  itemId: string;
  name: string;
  path: string;
  kind: string;
  addedAt: number;
}

/** A recently opened item, deduplicated per file over a short window. */
export interface Recent {
  itemId: string;
  name: string;
  path: string;
  kind: string;
  openedAt: number;
}
