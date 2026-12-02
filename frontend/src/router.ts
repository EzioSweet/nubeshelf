/**
 * The landing decision, as a pure function of `/api/config` and `/api/me`.
 *
 * Kept free of Solid and of the router library so the whole precedence is testable on its own;
 * `App.tsx` (Task 16) feeds it and navigates on the answer.
 */

import type { Config } from "./types";

/** Which screen the root route shows. */
export type Landing = "setup" | "authorize" | "login" | "browser";

/**
 * Resolves the landing screen.
 *
 * The order matters and is the spec's (§7.2):
 * 1. Nothing works before the drive is authorised once, so `setupRequired` wins outright — even over
 *    a site password the owner has already typed.
 * 2. A site password guards the whole instance, so it is asked for before the drive is.
 * 3. Settings saved but no refresh token: the visitor needs the Microsoft sign-in.
 * 4. Otherwise the file browser.
 *
 * `authenticated` is the session state from `/api/me`; when no site password is configured the
 * backend reports it true, so rule 2 only ever fires on an instance that actually asks.
 */
export function resolveLanding(cfg: Config, authenticated: boolean): Landing {
  if (cfg.setupRequired) {
    return "setup";
  }
  if (cfg.siteAuthRequired && !authenticated) {
    return "login";
  }
  if (!cfg.authorized) {
    return "authorize";
  }
  return "browser";
}
