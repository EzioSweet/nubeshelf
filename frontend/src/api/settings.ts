/**
 * 设置浮层's API and the pure rules that decide what a save sends (spec §6.3, §6.4).
 *
 * The transport half is two calls. The interesting half is `buildSettingsPayload`, and it is
 * interesting because of one backend rule: every field of `PUT /api/settings` is an `Option<String>`,
 * and for the fields that matter most an absent **or empty** value means "keep what is stored"
 * (`SettingsBody::keep_if_empty` in `src/web/api.rs`). So the payload omits blank fields instead of
 * submitting them empty, and the panel can promise 留空表示保持不变 and have it be true for every field
 * on the form.
 *
 * The wizard follows the same rule for the same two fields. `POST /api/setup` used to write all eight
 * fields verbatim, so there a blank `clientSecret` cleared the stored secret and a blank `sitePassword`
 * cleared the password — an asymmetry that made "open the wizard, change the title, save" a destructive
 * action, since neither secret is ever echoed back and so both fields always start blank. The backend now
 * keeps a blank in either field on both endpoints, so both forms can promise 留空表示保持不变 and mean it,
 * and both state that a site password can be changed but never removed.
 *
 * Nothing here imports Solid, for the reason `settingsValidation.test.ts` exists: the three rules
 * (blank omitted, blank secret never submitted, unknown mode refused) are worth testing without a
 * DOM, and a component that only binds signals to them cannot drift from what the tests pin.
 */

import { request } from "./client";
import type { SettingsView, StreamMode } from "../types";

/** Re-exported so a caller can name the response type without reaching past this module for it. */
export type { SettingsView } from "../types";

/** The eight writable fields, in the order the backend declares them. */
export const SETTINGS_FIELDS = [
  "siteTitle",
  "siteLogo",
  "sitePassword",
  "streamMode",
  "tenant",
  "clientId",
  "clientSecret",
  "redirectUri",
] as const;

/** One field name, so a payload key cannot be a typo. */
export type SettingsField = (typeof SETTINGS_FIELDS)[number];

/**
 * The body of `PUT /api/settings`: every key optional, and *omission* is what means "keep".
 *
 * `Partial` rather than `Record<…, string | undefined>` because the difference is the whole rule:
 * `JSON.stringify` drops an `undefined` value, so an omitted field never reaches the server at all.
 * An empty string does reach it, and the backend treats `""` three different ways depending on the
 * field (`src/web/api.rs`):
 *
 * - **keep** — `sitePassword`, `tenant`, `clientSecret` (they run through `keep_if_empty`);
 * - **write literally** — `siteTitle`, `siteLogo` ("" clears the title/logo), and `redirectUri`
 *   ("" means "derive the callback from the request");
 * - **reject with 400** — `clientId` whose trim is empty, and any `streamMode` `StreamMode::parse`
 *   does not recognise (which includes `""`).
 *
 * Omitting every blank field sidesteps all three: nothing is cleared by accident, and nothing is
 * rejected. Building the payload field by field is what makes that possible without lying about the
 * two fields where "" would have been a real value.
 */
export type SettingsPayload = Partial<Record<SettingsField, string>>;

/** The panel's form state: one string per input, plus the mode as free text (see `isKnownMode`). */
export interface SettingsForm {
  siteTitle: string;
  siteLogo: string;
  /** Blank means "leave the password alone"; it can never mean "remove it" (see the panel's copy). */
  sitePassword: string;
  /** A string, not a `StreamMode`, so a stale or hand-built form is a *test failure*, not a silent cast. */
  streamMode: string;
  tenant: string;
  clientId: string;
  /** Blank means "keep the stored secret"; the secret itself is never on the wire. */
  clientSecret: string;
  redirectUri: string;
}

/** The four fields whose stored values decide whether a save forces re-authorization. */
export const CREDENTIAL_FIELDS = ["tenant", "clientId", "clientSecret", "redirectUri"] as const;

/** One of the four, named the way the panel's warning names it. */
export type CredentialField = (typeof CREDENTIAL_FIELDS)[number];

/**
 * True when a field carries nothing the backend would treat as a value.
 *
 * Whitespace counts as blank, and that is a deliberate difference from the backend: `keep_if_empty`
 * filters on `is_empty()`, so a submitted `"   "` *is* stored — as the client secret, as the site
 * password. A user who selects-all and deletes one character, leaving a space, would otherwise set
 * their Azure secret to a space and get an opaque failure at the next token refresh. Treating
 * whitespace as blank here means such a value never goes on the wire.
 *
 * Padding on a value that has one is not blank: `" pw "` is a password whose spaces are real.
 */
export function isBlank(value: string): boolean {
  return value.trim() === "";
}

/** The two modes the backend's `StreamMode::parse` accepts, and the panel's select offers. */
const KNOWN_STREAM_MODES: readonly string[] = ["redirect", "proxy"];

/** True for a mode the backend would store. */
export function isKnownMode(value: string): value is StreamMode {
  return KNOWN_STREAM_MODES.includes(value);
}

/**
 * The payload for this form: only what the owner actually wrote.
 *
 * `view` is the stored state the form was prefilled from, and it is what makes "wrote" mean anything:
 * the panel opens with six of its eight fields already filled with what the server sent, so without it
 * there is no way to tell "the owner typed this" from "this was already there". The rule that needs
 * both arguments:
 *
 * 1. A blank field is **omitted**, not sent empty. Sent empty, `sitePassword: ""` would be a no-op
 *    the owner reads as "the password is gone"; `clientSecret: ""` would be the same lie.
 * 2. A blank `clientSecret` is never submitted — the field is blank on every load, because the
 *    secret is not on the wire, so this is the ordinary "edit the title, save" path.
 * 3. An unknown `streamMode` is refused here rather than at the server: the backend answers 400 and
 *    the whole save is rejected, so a stale form would otherwise fail with no field to point at.
 * 4. **A field whose value equals the stored one is omitted.** A no-op write is not a write, and
 *    submitting one is not free: `PUT /api/settings` *validates* what it receives, so an untouched
 *    field can fail the save for a field nobody touched. The case that made this rule necessary is
 *    `redirectUri` — the wizard stores whatever it is given (no `https` check), the README suggests
 *    an `http` callback for a local trial, and `validate_redirect_uri` would reject that same string
 *    on any save, including a save of the site title. Omitting what did not change makes that
 *    unreachable for every field, and it makes this function and `credentialChanges` agree by
 *    construction: both read "equals the stored value" as "nothing happens here".
 *
 * The two secrets are the fields `view` cannot speak for — `hasClientSecret` is a boolean and the site
 * password is not on the wire at all — so a typed value there is always submitted. That is the safe
 * direction: rewriting the same secret is a no-op, while dropping one would be a logout.
 *
 * Trimming follows the same split the wizard makes: the tenant, the client id and the callback
 * address are compared or parsed by the backend, so surrounding space is noise; the title, the logo,
 * the password and the secret are opaque text, so trimming them would change what is stored.
 */
export function buildSettingsPayload(form: SettingsForm, view: SettingsView): SettingsPayload {
  const payload: SettingsPayload = {};

  // Free text: submitted as typed, so a title with a meaningful trailing space survives.
  if (!isBlank(form.siteTitle) && form.siteTitle !== view.siteTitle) {
    payload.siteTitle = form.siteTitle;
  }
  if (!isBlank(form.siteLogo) && form.siteLogo !== view.siteLogo) {
    payload.siteLogo = form.siteLogo;
  }
  // No stored value to compare against, for either secret: see the doc comment.
  if (!isBlank(form.sitePassword)) {
    payload.sitePassword = form.sitePassword;
  }
  if (!isBlank(form.streamMode)) {
    if (!isKnownMode(form.streamMode)) {
      throw new Error(`streamMode 只能是 redirect 或 proxy，收到的是 ${JSON.stringify(form.streamMode)}`);
    }
    if (form.streamMode !== view.streamMode) {
      payload.streamMode = form.streamMode;
    }
  }
  if (!isBlank(form.tenant) && form.tenant.trim() !== view.tenant) {
    payload.tenant = form.tenant.trim();
  }
  if (!isBlank(form.clientId) && form.clientId.trim() !== view.clientId) {
    payload.clientId = form.clientId.trim();
  }
  if (!isBlank(form.clientSecret)) {
    // Verbatim: a secret is opaque bytes, and a trimmed secret is a different secret.
    payload.clientSecret = form.clientSecret;
  }
  if (!isBlank(form.redirectUri) && form.redirectUri.trim() !== view.redirectUri) {
    payload.redirectUri = form.redirectUri.trim();
  }
  return payload;
}

/**
 * The form as it opens: the stored view, minus what the server cannot show.
 *
 * The two secrets start blank whatever is stored — `sitePassword` is not on the wire at all and
 * `clientSecret` only through `hasClientSecret` — which is exactly why blank has to mean "keep".
 *
 * `redirectUri` stays blank when nothing is stored, rather than being filled with the derived address
 * the way the wizard fills it. There, the visitor has to copy the address into Azure; here, writing
 * it into the field would make the next save submit a value that differs from the stored (empty)
 * one, and the backend counts that as a credential change — a save of the site title would drop the
 * refresh token for a field nobody touched. The panel shows the derived address as a hint instead.
 *
 * What a stored address is kept as, it is kept as: the panel shows the bytes Microsoft is actually
 * sent, and `buildSettingsPayload` omits it again unless the owner edits it, so a stored `http`
 * callback (which the wizard accepts and `PUT /api/settings` would reject) cannot break a save.
 */
export function settingsFormFromView(view: SettingsView): SettingsForm {
  return {
    siteTitle: view.siteTitle,
    siteLogo: view.siteLogo,
    sitePassword: "",
    streamMode: view.streamMode,
    tenant: view.tenant,
    clientId: view.clientId,
    clientSecret: "",
    redirectUri: view.redirectUri,
  };
}

/**
 * Which credentials this form would actually change, in the order the backend compares them.
 *
 * `PUT /api/settings` deletes `meta:refresh_token` when the stored tenant, client id, secret or
 * callback differs after the write (spec §6.3: 改凭据后需重新授权). The panel warns before saving when
 * this is non-empty, because the alternative is a user who edited a title and is suddenly back at the
 * Microsoft sign-in with no explanation.
 *
 * The comparison is made against what the payload will do, not against what the inputs contain: a
 * blank field is omitted, so it keeps its stored value and is not a change — and neither is a field
 * that still holds it, which `buildSettingsPayload` omits for exactly the same reason. The secret is
 * the one field that cannot be compared — the stored value is never sent down — so any typed secret
 * counts, which is the safe direction: a needless warning beats a surprise logout.
 */
export function credentialChanges(form: SettingsForm, view: SettingsView): CredentialField[] {
  const changed: CredentialField[] = [];
  const tenant = form.tenant.trim();
  if (tenant !== "" && tenant !== view.tenant) {
    changed.push("tenant");
  }
  const clientId = form.clientId.trim();
  if (clientId !== "" && clientId !== view.clientId) {
    changed.push("clientId");
  }
  if (!isBlank(form.clientSecret)) {
    changed.push("clientSecret");
  }
  const redirectUri = form.redirectUri.trim();
  if (redirectUri !== "" && redirectUri !== view.redirectUri) {
    changed.push("redirectUri");
  }
  return changed;
}

/**
 * `GET /api/settings`: the stored settings, with the secret reduced to `hasClientSecret`.
 *
 * Needs a site session when a password is set (401 `unauthorized` otherwise) — which is why the panel
 * is only reachable from the navbar on the browser landing, where a session already exists.
 */
export function getSettings(): Promise<SettingsView> {
  return request<SettingsView>("/api/settings");
}

/**
 * `PUT /api/settings`: writes what the payload carries and keeps the rest; returns the new view.
 *
 * A rejected body (a blank client id, a non-https callback, an unknown mode) changes nothing at all —
 * the backend validates before it writes — so the panel can show the backend's message and leave the
 * form as it was. That is also why the payload omits unchanged fields: a field the owner never touched
 * must not be able to fail the validation and take the whole save with it.
 */
export function putSettings(payload: SettingsPayload): Promise<SettingsView> {
  return request<SettingsView>("/api/settings", { method: "PUT", body: JSON.stringify(payload) });
}
