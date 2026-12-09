/**
 * The setup wizard's API calls and the pure mapping behind its form.
 *
 * Setup is two-phase (spec §5.4): `POST /api/setup` *stages* the settings, a TOTP secret and a
 * pending-enrollment record, and answers with the QR of that secret; only `POST /api/setup/confirm`,
 * holding a six-digit code from that QR, commits anything. That ordering is the fix for the first-run
 * exposure window — between opening the wizard and binding an authenticator the instance used to be
 * fully configured and reachable with the owner's own Azure credentials.
 *
 * The site password is gone from the product. Access is `Settings::public_access`, the switch the admin
 * owns from `/admin`, so neither the form nor the payload has a password field: `SetupBody` has no such
 * key, and a body that still sent one would be silently ignored.
 *
 * Everything here is deliberately free of Solid so the mapping is testable on its own; the views only
 * bind signals to it. Fetching stays in `api/client.ts` — this module builds a body and hands it to
 * `request`, so the error envelope, the credentials and the content-type behaviour are shared rather
 * than restated.
 */

import { request } from "./client";
import type { Enrollment, StreamMode } from "../types";

/** The OAuth callback path the backend registers with Microsoft. */
const CALLBACK_PATH = "/api/auth/callback";

/**
 * The callback address a visitor must register in Azure for *this* origin.
 *
 * Nothing is stored to prefer: `/api/config` carries no prefill any more, and the backend derives the
 * callback from the request's `Host` header when the stored value is empty. So the wizard has to *show*
 * the address, and this is where it comes from. Trailing slashes are stripped: the backend compares the
 * stored value byte for byte against what it sends Microsoft, and `https://x//api/auth/callback` is a
 * different registration than `https://x/api/auth/callback`.
 *
 * An empty origin yields the same-origin path `/api/auth/callback`, which is what a non-browser caller
 * (a test, a script) gets.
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
  siteLogo: string;
  streamMode: StreamMode;
}

/**
 * The body of `POST /api/setup` — all seven fields, always, and no password.
 *
 * The backend deserialises every field with `#[serde(default)]` and stages the whole `Settings` struct,
 * so an omitted key silently stages an empty value: leaving `siteLogo` out would blank the logo. The
 * type makes that impossible to get wrong by accident, and the absence of `sitePassword` makes the
 * opposite mistake impossible too — the field is not a key the backend accepts any more.
 *
 * `clientSecret` is read as *keep-if-empty* by the backend (`keep_if_empty`), exactly as
 * `PUT /api/settings` reads it, because it is never echoed back and so is always blank on a returning
 * owner's form.
 */
export interface SetupPayload {
  tenant: string;
  clientId: string;
  clientSecret: string;
  redirectUri: string;
  siteTitle: string;
  siteLogo: string;
  streamMode: StreamMode;
}

/**
 * The wizard's starting values.
 *
 * Built locally rather than prefilled from the server: `/api/config` stopped carrying an Azure prefill
 * when it became a public contract (spec §5.4), and `/setup` is only reachable on an instance that has
 * never been configured — so there is nothing stored to prefill *from*. The defaults are the spec's:
 * `organizations`, a blank client id and secret, the site title 我的网盘, no logo, and `redirect` mode.
 *
 * `redirectUri` is the one field that is not a constant: the owner has to copy it into Azure, and only
 * the visiting origin knows what it is.
 */
export function defaultSetupForm(origin: string): SetupForm {
  return {
    tenant: { choice: "organizations", custom: "" },
    clientId: "",
    clientSecret: "",
    redirectUri: defaultRedirectUri(origin),
    siteTitle: "我的网盘",
    siteLogo: "",
    streamMode: "redirect",
  };
}

/** Turns the form into the full payload. See `SetupPayload` for why nothing may be left out. */
export function setupPayloadFromForm(form: SetupForm): SetupPayload {
  return {
    tenant: joinTenant(form.tenant),
    // The identifiers are compared or parsed by the backend, so surrounding space is noise; the
    // secret is opaque, so trimming it would change what is stored.
    clientId: form.clientId.trim(),
    clientSecret: form.clientSecret,
    redirectUri: form.redirectUri.trim(),
    siteTitle: form.siteTitle,
    siteLogo: form.siteLogo,
    streamMode: form.streamMode,
  };
}

/**
 * `POST /api/setup`: stage the settings and a TOTP secret, and return that secret's QR.
 *
 * **Nothing is committed here.** A second call while a record is live answers `409
 * enrollment_in_progress` rather than silently replacing the secret, because replacing it would strand
 * the browser holding the first QR. Open only while the instance has never been configured: after the
 * first successful enrollment the wizard is closed, full stop.
 */
export function postSetup(payload: SetupPayload): Promise<Enrollment> {
  return request<Enrollment>("/api/setup", { method: "POST", body: JSON.stringify(payload) });
}

/**
 * `GET /api/setup/qr`: re-read the QR of the enrollment this browser started.
 *
 * The wizard's only other copy of the code is on screen, so a refresh or a second tab would otherwise
 * leave the owner with an enrollment they cannot complete and no way to see it. Answers `401
 * unauthorized` when there is no record for this cookie and `401 enrollment_expired` when there was
 * one and the deadline passed — two different recoveries, so they get two different codes.
 */
export function getSetupQr(): Promise<Enrollment> {
  return request<Enrollment>("/api/setup/qr");
}

/**
 * `POST /api/setup/confirm`: check the code, then commit everything at once.
 *
 * Succeeds with an admin session cookie: the settings, the TOTP secret, the session version and the
 * removal of the pending record are one sled batch, so the instance is never half-configured.
 */
export function confirmSetup(code: string): Promise<{ ok: boolean }> {
  return request<{ ok: boolean }>("/api/setup/confirm", {
    method: "POST",
    body: JSON.stringify({ code }),
  });
}

/**
 * `DELETE /api/setup`: cancel the enrollment this browser started and let the wizard start over.
 *
 * The only escape for an owner who lost the code — and the only way a legitimate owner can replace a
 * live enrollment, which is why the `409` above is not a dead end.
 */
export function cancelSetup(): Promise<{ ok: boolean }> {
  return request<{ ok: boolean }>("/api/setup", { method: "DELETE" });
}

/**
 * `POST /api/logout`: clears the admin session cookie.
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
