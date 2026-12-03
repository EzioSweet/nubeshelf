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
 * 1. Nothing works before the drive is configured once, so `setupRequired` wins outright — even over
 *    a site password the owner has already typed. `/api/config` reports it as "never configured"
 *    (no `client_id`), not "no refresh token", so rule 3 below is reachable: a configured instance
 *    with no token lands on the 授权引导页, which is what §7.2:265 and §6.3:158 enumerate.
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

/**
 * The route each gate landing owns.
 *
 * `browser` is not a key: the file browser is the catch-all `/*path`, so "browser" means "the page
 * you are already on", not a place to navigate to.
 */
export const LANDING_ROUTES: Record<Exclude<Landing, "browser">, string> = {
  setup: "/setup",
  login: "/login",
  authorize: "/authorize",
};

/** The three gate routes, as a set for membership tests. */
const GATE_ROUTES: readonly string[] = Object.values(LANDING_ROUTES);

/**
 * Routes a given gate landing must not redirect away from, even though it is not its own.
 *
 * Two, for two different traps:
 *
 * - `setup` leaves `/login` alone. `setupRequired` outranks the site password, so an instance that
 *   has a password but has never been configured reports `setup` — while `/api/setup` answers 403 to
 *   anyone without a session. `/login` is the only way in, and bouncing it back to `/setup` would
 *   seal the door. Logging in navigates to `/`, where the guard sends the visitor on to `/setup` with
 *   a session, so saving works again.
 * - `authorize` leaves `/setup` alone: the authorize page's "返回设置" link is how an owner fixes a
 *   wrong Azure registration, and the guard would yank them back the moment they clicked it.
 *
 * Every other gate route is still claimed, so a configured instance does not leave someone parked on
 * a form that can only answer 403.
 */
const STICKY_GATE_ROUTES: Partial<Record<Landing, readonly string[]>> = {
  setup: [LANDING_ROUTES.login],
  authorize: [LANDING_ROUTES.setup],
};

/**
 * Reduces a pathname to the form the landing decision compares against: no query, no hash, no
 * trailing slash (except on the root itself, which has none to lose).
 */
export function normalizePathname(path: string): string {
  const cut = path.search(/[?#]/);
  const bare = cut === -1 ? path : path.slice(0, cut);
  if (bare.length <= 1) {
    return "/";
  }
  return bare.endsWith("/") ? bare.slice(0, -1) : bare;
}

/** True when `path` names one of the three gate routes — and only a gate route. */
export function isGateRoute(path: string): boolean {
  return GATE_ROUTES.includes(normalizePathname(path));
}

/**
 * Where the landing decision sends the visitor from `path`, or `null` to stay put.
 *
 * The catch-all `/*path` matches `/` and every drive path, so the guard cannot simply "redirect to
 * the landing route": that would bounce a configured instance off its own root forever. Three rules
 * keep it terminating, and each is something the caller could not decide on its own:
 *
 * - A gate landing (`setup`/`login`/`authorize`) redirects from anywhere *except* its own route.
 *   Someone on `/相册` with `setupRequired` belongs on `/setup`; someone already on `/setup` stays.
 * - The `browser` landing owns no route, so a drive path or the root is left alone, and only a
 *   *gate* route is moved forward — to `/`. That is the case where setup finished, or the site
 *   password was entered, while the visitor sat on the gate page.
 * - A gate landing never redirects away from a route listed as its escape hatch below.
 *
 * Sitting on a *different* gate route is claimed, with the two documented exemptions above. The gate
 * pages link to one another on purpose, so the guard must not police the exact exits they offer.
 *
 * The consequence, pinned by tests: the answer is never the current path, so following it once
 * always settles the decision.
 */
export function landingRedirect(landing: Landing, path: string): string | null {
  const current = normalizePathname(path);
  if (landing === "browser") {
    return isGateRoute(current) ? "/" : null;
  }
  const target = LANDING_ROUTES[landing];
  if (current === target) {
    return null;
  }
  if (STICKY_GATE_ROUTES[landing]?.includes(current)) {
    return null;
  }
  return target;
}
