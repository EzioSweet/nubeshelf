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
 *
 * Two fields excepted by the backend itself: `clientSecret` and `sitePassword` are read as
 * *keep-if-empty*, exactly as `PUT /api/settings` reads them, because neither is ever echoed back and
 * so both are always blank on a returning owner's form. There used to be a UI-side guard for this
 * (`setupSubmitBlockers`, a tick per destructive field); it is gone because the write is no longer
 * destructive, and a confirmation for a hazard the server no longer has teaches the wrong rule.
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
 * `hasClientSecret` only says that one is stored) and `sitePassword`. Both start empty, and both are
 * now submitted as "keep what is stored" — the backend treats a blank in either field as no change,
 * so the untouched form is safe rather than destructive.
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

/**
 * `POST /api/logout`: clears the session cookie.
 *
 * The cookie lives seven days, so without this call a signed-out browser stays signed in until it
 * expires. The endpoint answers 200 whatever the caller's state, so there is nothing to handle here
 * beyond the envelope failure the shared client already turns into an `ApiError`.
 */
export function postLogout(): Promise<{ ok: boolean }> {
  return request<{ ok: boolean }>("/api/logout", { method: "POST" });
}

/** The address that starts the Microsoft sign-in; the browser follows the 302 itself. */
export const AUTH_START_PATH = "/api/auth/start";
