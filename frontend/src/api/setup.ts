/**
 * The setup wizard and the site-password screen: their API calls and the pure mapping between the
 * `/api/config` prefill and the form state.
 *
 * Everything here is deliberately free of Solid so the mapping is testable on its own; the views in
 * `src/views/` only bind signals to it. Fetching stays in `api/client.ts` — this module builds a
 * body and hands it to `request`, so the error envelope, the credentials and the content-type
 * behaviour are shared rather than restated.
 */

import { request } from "./client";
import type { Prefill, StreamMode } from "../types";

/** The OAuth callback path the backend registers with Microsoft. */
const CALLBACK_PATH = "/api/auth/callback";

/**
 * The callback address a visitor must register in Azure for *this* origin.
 *
 * `prefill.redirectUri` is usually empty because the backend derives the callback from the request's
 * `Host` header, so the form has to show the address itself. Trailing slashes are stripped: the
 * backend compares the stored value byte for byte against what it sends Microsoft, and
 * `https://x//api/auth/callback` is a different registration than `https://x/api/auth/callback`.
 *
 * An empty origin yields the same-origin path `/api/auth/callback`, which is what a non-browser
 * caller (a test, a script) gets.
 */
export function defaultRedirectUri(origin: string): string {
  const base = origin.replace(/\/+$/, "");
  return `${base}${CALLBACK_PATH}`;
}

/** The tenant select: the two presets the spec names, or a tenant id typed in. */
export type TenantChoice = "organizations" | "consumers" | "custom";

/** The tenant field split the way the form needs it: a select value plus the custom text. */
export interface TenantField {
  choice: TenantChoice;
  custom: string;
}

/**
 * Splits a stored tenant onto the select.
 *
 * Anything that is not one of the two presets is a tenant id (`contoso.onmicrosoft.com`, or a GUID),
 * so it goes to the custom field. An empty tenant reads as `organizations`, which is the backend's
 * own default.
 */
export function splitTenant(tenant: string): TenantField {
  const value = tenant.trim();
  if (value === "consumers") {
    return { choice: "consumers", custom: "" };
  }
  if (value === "organizations" || value === "") {
    return { choice: "organizations", custom: "" };
  }
  return { choice: "custom", custom: value };
}

/** The tenant to submit: the preset, or the trimmed custom text (empty when nothing was typed). */
export function joinTenant(field: TenantField): string {
  return field.choice === "custom" ? field.custom.trim() : field.choice;
}

/** The setup form's state, one field per input in `SetupView`. */
export interface SetupForm {
  tenant: TenantField;
  clientId: string;
  clientSecret: string;
  redirectUri: string;
  siteTitle: string;
  sitePassword: string;
  siteLogo: string;
  streamMode: StreamMode;
}

/**
 * The body of `POST /api/setup` — all eight fields, always.
 *
 * The backend deserialises every field with `#[serde(default)]` and writes the whole `Settings`
 * struct, so an omitted key silently stores an empty value: leaving `siteLogo` out would wipe the
 * logo. The type makes that impossible to get wrong by accident.
 */
export interface SetupPayload {
  tenant: string;
  clientId: string;
  clientSecret: string;
  redirectUri: string;
  siteTitle: string;
  sitePassword: string;
  siteLogo: string;
  streamMode: StreamMode;
}

/**
 * Builds the form's starting values from the `/api/config` prefill.
 *
 * Two fields can never come from the server: `clientSecret` (the secret is not on the wire —
 * `hasClientSecret` only says that one is stored) and `sitePassword`. Both start empty, so on a
 * configured instance a returning owner's form is blank in both of the two fields where blank means
 * *clear* — which is what `setupSubmitBlockers` exists to catch.
 */
export function setupFormFromPrefill(prefill: Prefill, origin: string): SetupForm {
  return {
    tenant: splitTenant(prefill.tenant),
    clientId: prefill.clientId,
    clientSecret: "",
    redirectUri: prefill.redirectUri === "" ? defaultRedirectUri(origin) : prefill.redirectUri,
    siteTitle: prefill.siteTitle,
    sitePassword: "",
    siteLogo: prefill.siteLogo,
    streamMode: prefill.streamMode,
  };
}

/**
 * Why a submit must not go out as it stands, or `[]` when it may.
 *
 * `POST /api/setup` writes every field verbatim — it has no keep-if-empty rule, unlike
 * `PUT /api/settings` — so a blank field overwrites whatever is stored. Two of the eight fields are
 * secrets that the server never echoes back, which means both of them start empty on a returning
 * owner's form and the harmless-looking "edit the title, save" path is the destructive one:
 *
 * - `clearsClientSecret` — a blank `clientSecret` wipes the stored Azure secret, and the drive then
 *   fails at the next token refresh with an opaque Microsoft error.
 * - `clearsSitePassword` — a blank `sitePassword` wipes the site password, which is worse: the
 *   instance goes from password-protected to readable by anyone on the internet, silently. This is
 *   what an owner does when the landing guard drops them on `/setup` after a credential change and
 *   they press 保存 to get back to normal.
 *
 * Both are detectable from the flags `/api/config` already sends: `prefill.hasClientSecret` for the
 * secret, `siteAuthRequired` for the password (`!settings.site_password.is_empty()` in
 * `src/web/api.rs`). So the view asks for an explicit tick per field rather than trusting the hint
 * text, and the decision stays a tested function.
 *
 * Only a truly empty field counts: the secret and the password are submitted untrimmed, so whitespace
 * is stored and does not clear anything.
 */
export type SetupSubmitBlocker = "clearsClientSecret" | "clearsSitePassword";

/**
 * Every clear this form/prefill pair would cause, in the order the fields appear on the form.
 *
 * A list, not a single value: on a configured instance both secrets are stored and both fields are
 * blank, and an owner who ticks only for the one the view happened to name would still wipe the
 * other. `siteAuthRequired` is a separate argument because it comes from `Config`, not from `Prefill`.
 */
export function setupSubmitBlockers(
  form: SetupForm,
  prefill: Prefill,
  siteAuthRequired: boolean,
): SetupSubmitBlocker[] {
  const blockers: SetupSubmitBlocker[] = [];
  if (prefill.hasClientSecret && form.clientSecret === "") {
    blockers.push("clearsClientSecret");
  }
  if (siteAuthRequired && form.sitePassword === "") {
    blockers.push("clearsSitePassword");
  }
  return blockers;
}

/** Turns the form into the full payload. See `SetupPayload` for why nothing may be left out. */
export function setupPayloadFromForm(form: SetupForm): SetupPayload {
  return {
    tenant: joinTenant(form.tenant),
    // The identifiers are compared or parsed by the backend, so surrounding space is noise; the
    // secret and the password are opaque, so trimming them would change what is stored.
    clientId: form.clientId.trim(),
    clientSecret: form.clientSecret,
    redirectUri: form.redirectUri.trim(),
    siteTitle: form.siteTitle,
    sitePassword: form.sitePassword,
    siteLogo: form.siteLogo,
    streamMode: form.streamMode,
  };
}

/**
 * `POST /api/setup`: writes every setting and, when a site password was given, mints the session.
 *
 * Refused with 403 once the instance is configured unless the caller holds a session; the backend's
 * message says so and is what the form shows.
 */
export function postSetup(payload: SetupPayload): Promise<{ ok: boolean }> {
  return request<{ ok: boolean }>("/api/setup", { method: "POST", body: JSON.stringify(payload) });
}

/** `POST /api/login`: sets the session cookie. Throws `ApiError` on a wrong password (401). */
export function postLogin(password: string): Promise<{ ok: boolean }> {
  return request<{ ok: boolean }>("/api/login", {
    method: "POST",
    body: JSON.stringify({ password }),
  });
}

/** The address that starts the Microsoft sign-in; the browser follows the 302 itself. */
export const AUTH_START_PATH = "/api/auth/start";
