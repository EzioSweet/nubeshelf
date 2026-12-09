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

/**
 * `GET /api/settings` — the stored settings, for the admin page.
 *
 * Admin-only, so it may carry the registration: `hasClientSecret` is the only trace of the Azure secret,
 * and the site password is not a field the product has any more. That absence is what makes "blank means
 * keep" the only workable rule for the secret.
 *
 * **One field per field of the backend's `SettingsView`** (`src/web/api.rs`), and no more: the old
 * `settings` panel extended a `Prefill` interface that also described `/api/config`'s Azure prefill, but
 * `/api/config` stopped carrying one in Task 4 (spec §5.4), so the shared shape described a contract
 * neither endpoint has. `publicAccess` replaces the deleted `siteAuthRequired` — it is the switch this
 * page owns, and it is a boolean rather than a string, which is why `buildSettingsPayload` diffs it
 * separately from the seven text fields.
 */
export interface SettingsView {
  siteTitle: string;
  siteLogo: string;
  /** Whether anonymous visitors may read files. Directory locks apply in both positions. */
  publicAccess: boolean;
  streamMode: StreamMode;
  tenant: string;
  clientId: string;
  /** The secret itself is never sent down; this is the only trace of it on the wire. */
  hasClientSecret: boolean;
  redirectUri: string;
}

/**
 * `GET /api/config` — the landing state machine's whole input, and public.
 *
 * Seven fields and deliberately **no Azure prefill** (spec §5.4): a configuration that names the tenant,
 * client id and callback address belongs to `/api/settings`, which is admin-only now. Nothing here is a
 * secret, so an anonymous visitor may read it — and the guard calls it before anyone has a credential.
 *
 * - `publicAccess` is the switch the admin owns from `/admin`. `false` makes every anonymous read answer
 *   401 `unauthorized`, which is a normal configuration rather than an expired session.
 * - `adminConfigured` says an authenticator has been bound; `setupRequired` says the instance was never
 *   configured at all; `migrationRequired` says a legacy site password is still the only credential.
 * - `authorized` says a refresh token exists, which is a *later* fact than a `clientId`.
 */
export interface Config {
  siteTitle: string;
  siteLogo: string;
  publicAccess: boolean;
  adminConfigured: boolean;
  setupRequired: boolean;
  migrationRequired: boolean;
  authorized: boolean;
}

/**
 * `GET /api/me` — is this browser the admin, and may it read files.
 *
 * `canRead` is `publicAccess || adminAuthenticated`, so a single call answers both halves of the guard:
 * who is asking, and whether the site lets them in at all.
 */
export interface MeResponse {
  adminAuthenticated: boolean;
  canRead: boolean;
}

/**
 * A pending TOTP enrollment: the QR to scan, and when the record expires.
 *
 * Exactly two fields, and the backend is deliberate about that (spec §5.3): the secret and the
 * `otpauth://` URI stay server-side, because the QR is rendered from the URI and the URI is then
 * dropped. So there is no field here that could become a second copy of the second factor.
 */
export interface Enrollment {
  qrDataUrl: string;
  /** Unix seconds. Past this the pending record is gone and the code cannot be confirmed. */
  expiresAt: number;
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
