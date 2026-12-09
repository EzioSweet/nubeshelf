/**
 * The admin's own endpoints: TOTP login, the two ownership proofs, and the enrollment they stage.
 *
 * Four of these five calls are how a person becomes — or stays — the admin, and they are the only
 * endpoints in the SPA whose *body key names* are load-bearing: `MigrateBody` has one field called
 * `password`, `RecoverBody` one called `token`, `OtpStartBody` one called `currentCode`, and every one of
 * them is `#[serde(default)]` server-side. A renamed key therefore deploys cleanly and fails at run time
 * as a 401 that reads exactly like a wrong credential. That is why `admin.test.ts` pins each body field
 * by name rather than only checking the URL.
 *
 * The flows themselves are the backend's (spec §5.3, §5.4):
 *
 * - **Login** — `POST /api/login {code}`. Six digits from the authenticator, and a seven-day session
 *   cookie. The only credential-checking endpoint a stranger can reach, so it is metered.
 * - **Migration** — `POST /api/admin/migrate {password}`. Proves ownership of a legacy install with the
 *   old site password, then stages a TOTP enrollment. Open only while `migrationRequired` holds.
 * - **Recovery** — `POST /api/admin/recover {token}`. Redeems the one-time token that
 *   `one-go admin recovery` printed on the host, which is the only route into an instance that is
 *   configured, has no legacy password and whose authenticator is lost. The token is consumed atomically.
 * - **Reset** — `POST /api/admin/otp/start {currentCode}`. Requires a session *and* a code from the
 *   current authenticator, because replacing the second factor is the one action a stolen session must
 *   not be able to take alone.
 *
 * All four ends hand back an `Enrollment` (or, for login, `{ok}`), and the three enrollment flows share
 * `GET /api/admin/enrollment` to re-read the QR and `POST /api/admin/enrollment/confirm` to commit it.
 * The backend tells the three apart by the record it staged, not by the route, so this module only has to
 * start the right one.
 */

import { request } from "./client";
import type { Enrollment } from "../types";

/**
 * `POST /api/login`: verify a six-digit TOTP code and mint the admin session.
 *
 * Throws `ApiError` with `401 unauthorized` for a wrong code, `401 otp_replayed` for a correct code whose
 * 30-second step is already spent, `429 rate_limited` once the budget is gone, and `400 bad_request` on
 * an instance with no authenticator bound yet (the answer there is the wizard, not a login).
 */
export function postAdminLogin(code: string): Promise<{ ok: boolean }> {
  return request<{ ok: boolean }>("/api/login", {
    method: "POST",
    body: JSON.stringify({ code }),
  });
}

/**
 * `POST /api/admin/migrate`: prove ownership with the legacy site password, then stage a TOTP enrollment.
 *
 * The password is sent verbatim — it is opaque bytes, and trimming it would submit a different credential
 * than the one typed. A wrong one is `401 unauthorized` and is metered; an instance with no legacy
 * password at all is `403 recovery_required`, which names the local command instead.
 */
export function migrateLegacy(password: string): Promise<Enrollment> {
  return request<Enrollment>("/api/admin/migrate", {
    method: "POST",
    body: JSON.stringify({ password }),
  });
}

/**
 * `POST /api/admin/recover`: redeem the one-time token from `one-go admin recovery` and stage an
 * enrollment.
 *
 * Both "never issued" and "issued, then expired" answer `401 unauthorized`: reporting them apart would
 * tell an anonymous caller whether a recovery was ever started. The ticket is consumed in the same batch
 * that stages the record, so a token cannot be spent twice.
 */
export function recoverAdmin(token: string): Promise<Enrollment> {
  return request<Enrollment>("/api/admin/recover", {
    method: "POST",
    body: JSON.stringify({ token }),
  });
}

/**
 * `GET /api/admin/enrollment`: re-read the QR of the enrollment this browser started.
 *
 * Credentialed by the `onego_enroll` cookie rather than by a session — migration and recovery are reached
 * by a caller who has no session yet, which is their whole point. A reset additionally demands the
 * session, because it replaces a live authenticator.
 */
export function getAdminEnrollment(): Promise<Enrollment> {
  return request<Enrollment>("/api/admin/enrollment");
}

/**
 * `POST /api/admin/enrollment/confirm`: check the new code, then commit the migration, recovery or reset.
 *
 * One sled batch — new secret, session version `current + 1`, the spent step, and the removal of the
 * pending record — followed by a flush, and a fresh session cookie at the new version. So every other
 * browser's session dies at the same moment the new authenticator starts working.
 */
export function confirmAdminEnrollment(code: string): Promise<{ ok: boolean }> {
  return request<{ ok: boolean }>("/api/admin/enrollment/confirm", {
    method: "POST",
    body: JSON.stringify({ code }),
  });
}

/**
 * `POST /api/admin/otp/start`: prove the current authenticator, then stage a replacement QR.
 *
 * `currentCode`, not `code` — the two codes belong to two different secrets (the committed one
 * authorising the replacement, the pending one replacing it), and the backend declares separate body
 * types so a body threaded into the wrong handler would not type check. Requiring the current code is
 * what stops a stolen session from installing an authenticator of the attacker's own.
 */
export function startOtpReset(currentCode: string): Promise<Enrollment> {
  return request<Enrollment>("/api/admin/otp/start", {
    method: "POST",
    body: JSON.stringify({ currentCode }),
  });
}

/**
 * Whether a failed enrollment confirm should leave its QR on screen.
 *
 * The QR is the only on-screen copy of the new secret, and no screen here can ask for it again: the reset
 * page deliberately does not call `GET /api/admin/enrollment` (it cannot tell which flow's record it would
 * receive), and a migration or recovery replaces its proof with a fresh, one-time one. So clearing the QR
 * is the destructive answer, and only a code that *says* the record is unrecoverable may give it.
 *
 * There is exactly one such code:
 *
 * - `enrollment_expired` — the record timed out; every further confirm can only fail, so the start screen
 *   is the honest place to be.
 *
 * Everything else keeps the QR: a wrong code (`unauthorized`), a correct code whose 30-second step was
 * already spent (`otp_replayed`), a throttled attempt (`rate_limited`), and any code this build has never
 * heard of — the default has to be the forgiving side, because being wrong in that direction costs one
 * retry while being wrong in the other loses the enrollment for ~15 minutes.
 *
 * That forgiveness is a conscious trade for one ambiguous code. The backend answers a bare `401
 * unauthorized` both for a *wrong* code on a live record (`ApiError::unauthorized("动态码错误")`) and for
 * no live record at all, and nothing on the wire distinguishes the two. Keeping a QR whose record is gone
 * costs a failed retry; dropping a QR whose record is alive costs the reset. The cheaper mistake wins, and
 * `admin.test.ts` pins the table.
 */
export function keepsQrOnFailure(code: string): boolean {
  return code !== "enrollment_expired";
}
