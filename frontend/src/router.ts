/**
 * The landing decision, as a pure function of `/api/config` and `/api/me`.
 *
 * Kept free of Solid and of the router library so the whole precedence is testable on its own;
 * `App.tsx` feeds it and navigates on the answer.
 */

import type { Config } from "./types";

/** Which screen the root route shows. */
export type Landing = "setup" | "admin" | "authorize" | "browser";

/**
 * Resolves the landing screen.
 *
 * The order is the spec's (§6.1), and every step is a fact the previous one cannot answer:
 *
 * 1. `setupRequired` → `setup`. Nothing works before the drive is configured once, and `/setup` is the
 *    only screen that can configure it — even for a visitor who is somehow already the admin.
 * 2. `publicAccess: false` and no admin session → `admin`. A private instance serves no read at all, so
 *    the file browser would be a page of 401s; the login is the only thing to offer.
 * 3. An admin whose drive is not connected yet → `authorize`. Settings are saved but there is no refresh
 *    token, and only a browser round trip to Microsoft can fix that.
 * 4. Otherwise the file browser — including for a *public visitor* on an unauthorised instance, who gets
 *    the read-only "the admin has not connected OneDrive yet" page. `/authorize` is the admin's screen
 *    (`/api/auth/start` requires a session), so sending a stranger there would be a dead end.
 *
 * `adminAuthenticated` is `/api/me.adminAuthenticated`; there is no site password any more, so an
 * anonymous visitor is simply not the admin, whatever `publicAccess` says.
 */
export function resolveLanding(cfg: Config, adminAuthenticated: boolean): Landing {
  if (cfg.setupRequired) {
    return "setup";
  }
  if (!cfg.publicAccess && !adminAuthenticated) {
    return "admin";
  }
  if (!cfg.authorized && adminAuthenticated) {
    return "authorize";
  }
  return "browser";
}

/**
 * The route each gate landing owns.
 *
 * `browser` is not a key: the file browser is the catch-all `/*path`, so "browser" means "the page
 * you are already on", not a place to navigate to. `/login` is not a key either — there is no login
 * *screen* any more, only a redirect to `/admin` for the bookmarks that still say /login.
 */
export const LANDING_ROUTES: Record<Exclude<Landing, "browser">, string> = {
  setup: "/setup",
  admin: "/admin",
  authorize: "/authorize",
};

/** The three gate routes, as a set for membership tests. */
const GATE_ROUTES: readonly string[] = Object.values(LANDING_ROUTES);

/**
 * The two admin pages, which the guard never claims.
 *
 * Spec §6.1 rule 2 names them explicitly: `/admin` and `/admin/recover` decide what to show from their
 * own state (`migrationRequired`, whether the caller is the admin, whether a recovery token is in hand).
 * The guard has no opinion on any of it, and bouncing either page would make the two flows it exists for
 * unreachable: a private instance's owner could not paste a recovery token, and a virgin instance's owner
 * would be yanked off `/admin` before reading why they were sent there.
 *
 * `/admin/recover` is a separate page rather than a query on `/admin` because it is the address the
 * README and the CLI's output point at.
 */
const UNGUARDED_ROUTES: readonly string[] = ["/admin", "/admin/recover"];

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

/** True for the two admin pages, which the guard leaves to themselves. */
function isUnguardedRoute(path: string): boolean {
  return UNGUARDED_ROUTES.includes(path);
}

/**
 * Where the landing decision sends the visitor from `path`, or `null` to stay put.
 *
 * The catch-all `/*path` matches `/` and every drive path, so the guard cannot simply "redirect to
 * the landing route": that would bounce a configured instance off its own root forever. Three rules
 * keep it terminating, and each is something the caller could not decide on its own:
 *
 * - `/admin` and `/admin/recover` are never redirected away from, for any landing. They own their own
 *   state (spec §6.1 rule 2), and the two flows they carry are the ones with no other door.
 * - A gate landing (`setup`/`admin`/`authorize`) redirects from anywhere *except* its own route.
 *   Someone on `/相册` with `setupRequired` belongs on `/setup`; someone already on `/setup` stays.
 * - The `browser` landing owns no route, so a drive path or the root is left alone, and only a *gate*
 *   route is moved forward — to `/`. That is the case where setup finished, or the admin logged in,
 *   while the visitor sat on the gate page.
 *
 * The consequence, pinned by tests: the answer is never the current path, so following it once
 * always settles the decision.
 *
 * `/login` is deliberately not a gate route any more. It is a redirect route to `/admin` in the route
 * table, so the guard treats a visitor parked there like one on any other non-gate path — which is also
 * what stops the guard and the route from bouncing a visitor between them.
 */
export function landingRedirect(landing: Landing, path: string): string | null {
  const current = normalizePathname(path);
  if (isUnguardedRoute(current)) {
    return null;
  }
  if (landing === "browser") {
    return isGateRoute(current) ? "/" : null;
  }
  const target = LANDING_ROUTES[landing];
  if (current === target) {
    return null;
  }
  return target;
}
