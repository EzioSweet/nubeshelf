import { describe, expect, it } from "vitest";

import { LANDING_ROUTES, isGateRoute, landingRedirect, normalizePathname, resolveLanding } from "./router";
import type { Config } from "./types";

/**
 * A fully open, enrolled, authorised instance: the caller overrides only what a case cares about.
 *
 * The fixture is the contract's own guard. `Config` no longer carries `siteAuthRequired` or `prefill`
 * (spec §5.4), so a stale fixture is a type error here rather than a silently-passing test.
 */
function config(overrides: Partial<Config> = {}): Config {
  return {
    siteTitle: "我的网盘",
    siteLogo: "",
    publicAccess: true,
    adminConfigured: true,
    setupRequired: false,
    migrationRequired: false,
    authorized: true,
    ...overrides,
  };
}

describe("resolveLanding", () => {
  it("sends an uninitialised instance to setup whatever else is true", () => {
    expect(resolveLanding(config({ setupRequired: true }), false)).toBe("setup");
    expect(resolveLanding(config({ setupRequired: true }), true)).toBe("setup");
    // setupRequired outranks the public-access switch and an existing admin session.
    expect(
      resolveLanding(config({ setupRequired: true, publicAccess: false, authorized: false }), true),
    ).toBe("setup");
    expect(
      resolveLanding(config({ setupRequired: true, publicAccess: true, authorized: true }), true),
    ).toBe("setup");
  });

  it("asks the admin to log in before anything else on a closed site", () => {
    // Spec §6.1 rule 3: a file path on a private instance belongs on /admin.
    expect(resolveLanding(config({ publicAccess: false }), false)).toBe("admin");
    expect(resolveLanding(config({ publicAccess: false, authorized: false }), false)).toBe("admin");
    // Authorised or not makes no difference: nothing is readable without the session.
    expect(resolveLanding(config({ publicAccess: false, authorized: true }), false)).toBe("admin");
  });

  it("guides a logged-in admin without a OneDrive token to the authorize page", () => {
    expect(resolveLanding(config({ publicAccess: false, authorized: false }), true)).toBe("authorize");
    expect(resolveLanding(config({ publicAccess: true, authorized: false }), true)).toBe("authorize");
  });

  it("leaves a public visitor to the browser, authorised or not", () => {
    // The drive is a separate fact from the site: an unauthorised instance shows the visitor the
    // read-only "the admin has not connected OneDrive yet" page, but it is still the browser route —
    // /authorize is the admin's screen and would be a dead end for anyone else.
    expect(resolveLanding(config({ publicAccess: true, authorized: false }), false)).toBe("browser");
    expect(resolveLanding(config({ publicAccess: true, authorized: true }), false)).toBe("browser");
  });

  it("lands an authorised admin in the browser", () => {
    expect(resolveLanding(config(), true)).toBe("browser");
    expect(resolveLanding(config({ publicAccess: false }), true)).toBe("browser");
  });

  it("covers the whole matrix of the four config flags against adminAuthenticated", () => {
    const cases: Array<
      [boolean, boolean, boolean, boolean, "setup" | "admin" | "authorize" | "browser"]
    > = [
      // [setupRequired, publicAccess, authorized, adminAuthenticated, expected]
      [true, true, true, true, "setup"],
      [true, true, true, false, "setup"],
      [true, true, false, true, "setup"],
      [true, true, false, false, "setup"],
      [true, false, true, true, "setup"],
      [true, false, true, false, "setup"],
      [true, false, false, true, "setup"],
      [true, false, false, false, "setup"],
      [false, true, true, true, "browser"],
      [false, true, true, false, "browser"],
      [false, true, false, true, "authorize"],
      [false, true, false, false, "browser"],
      [false, false, true, true, "browser"],
      [false, false, true, false, "admin"],
      [false, false, false, true, "authorize"],
      [false, false, false, false, "admin"],
    ];

    for (const [setupRequired, publicAccess, authorized, adminAuthenticated, expected] of cases) {
      const cfg = config({ setupRequired, publicAccess, authorized });
      expect(
        resolveLanding(cfg, adminAuthenticated),
        `setup=${setupRequired} public=${publicAccess} authorized=${authorized} admin=${adminAuthenticated}`,
      ).toBe(expected);
    }
  });

  it("is pure: it neither mutates the config nor keeps state between calls", () => {
    const cfg = config({ setupRequired: true });
    const before = JSON.stringify(cfg);
    expect(resolveLanding(cfg, false)).toBe("setup");
    expect(JSON.stringify(cfg)).toBe(before);
    // A second call with a clean config is unaffected by the first.
    expect(resolveLanding(config(), true)).toBe("browser");
  });
});

describe("LANDING_ROUTES", () => {
  it("names one route per gate landing, and none for the browser", () => {
    // `browser` is deliberately absent: it is the catch-all `/*path`, so it has no address to send
    // anyone to — a resolved browser means "stay where you are". `/login` is gone: it is not a screen
    // any more, only a redirect to /admin.
    expect(LANDING_ROUTES).toEqual({ setup: "/setup", admin: "/admin", authorize: "/authorize" });
    expect("browser" in LANDING_ROUTES).toBe(false);
    expect("login" in LANDING_ROUTES).toBe(false);
  });
});

describe("normalizePathname", () => {
  it("strips the trailing slash a browser may add, but keeps the root", () => {
    expect(normalizePathname("/")).toBe("/");
    expect(normalizePathname("/setup")).toBe("/setup");
    expect(normalizePathname("/setup/")).toBe("/setup");
    expect(normalizePathname("/相册/2024/")).toBe("/相册/2024");
  });

  it("ignores the query and the hash, which never take part in the decision", () => {
    expect(normalizePathname("/setup?preview=a.png")).toBe("/setup");
    expect(normalizePathname("/admin#top")).toBe("/admin");
  });

  it("treats an empty path as the root", () => {
    expect(normalizePathname("")).toBe("/");
  });
});

describe("isGateRoute", () => {
  it("recognises exactly the three gate routes", () => {
    for (const route of ["/setup", "/admin", "/authorize"]) {
      expect(isGateRoute(route)).toBe(true);
      expect(isGateRoute(`${route}/`)).toBe(true);
    }
    expect(isGateRoute("/")).toBe(false);
    expect(isGateRoute("/相册")).toBe(false);
  });

  it("no longer treats /login as a gate", () => {
    // /login is a redirect route now, not a screen: a visitor parked there is moved to /admin by the
    // route itself, and the guard must not fight it.
    expect(isGateRoute("/login")).toBe(false);
    expect(isGateRoute("/login/")).toBe(false);
  });

  it("leaves /admin/recover alone, because it is not a gate but a page the guard never owns", () => {
    expect(isGateRoute("/admin/recover")).toBe(false);
    // A directory called "admin" is a browser path, not the admin page.
    expect(isGateRoute("/admin/me")).toBe(false);
  });
});

describe("landingRedirect", () => {
  const routes = ["/", "/setup", "/login", "/admin", "/admin/recover", "/authorize", "/相册/2024"] as const;

  it("sends every landing that has a route there, and nowhere else", () => {
    const cases: Array<[ReturnType<typeof resolveLanding>, string, string | null]> = [
      // [landing, current path, expected target (null = stay)]
      ["setup", "/", "/setup"],
      ["setup", "/setup", null],
      ["setup", "/authorize", "/setup"],
      ["setup", "/相册/2024", "/setup"],
      // /login is a plain redirect route now, so the guard claims it like any other non-setup path.
      ["setup", "/login", "/setup"],
      ["admin", "/", "/admin"],
      ["admin", "/setup", "/admin"],
      ["admin", "/login", "/admin"],
      ["admin", "/admin", null],
      ["admin", "/authorize", "/admin"],
      ["admin", "/相册/2024", "/admin"],
      ["authorize", "/", "/authorize"],
      ["authorize", "/setup", "/authorize"],
      ["authorize", "/login", "/authorize"],
      ["authorize", "/authorize", null],
      ["authorize", "/相册/2024", "/authorize"],
      // The browser owns no route: a deep link stays put, and only a gate route is moved forward.
      ["browser", "/", null],
      ["browser", "/login", null],
      ["browser", "/相册/2024", null],
      ["browser", "/setup", "/"],
      ["browser", "/authorize", "/"],
    ];

    for (const [landing, path, expected] of cases) {
      expect(landingRedirect(landing, path), `${landing} from ${path}`).toBe(expected);
    }
  });

  it("never bounces /admin or /admin/recover, whatever the landing says", () => {
    // Spec §6.1 rule 2: both pages decide for themselves. A private instance whose admin opens
    // /admin/recover must be allowed to paste a recovery token, and a virgin instance whose owner
    // opens /admin must see the page's own explanation rather than being yanked to /setup.
    for (const landing of ["setup", "admin", "authorize", "browser"] as const) {
      for (const path of ["/admin", "/admin/", "/admin/recover", "/admin/recover/", "/admin?x=1"]) {
        expect(landingRedirect(landing, path), `${landing} from ${path}`).toBeNull();
      }
    }
  });

  it("never returns the current path, which is what stops a redirect loop", () => {
    for (const landing of ["setup", "admin", "authorize", "browser"] as const) {
      for (const path of routes) {
        const target = landingRedirect(landing, path);
        if (target !== null) {
          expect(target).not.toBe(normalizePathname(path));
        }
      }
    }
  });

  it("is idempotent: applying the answer once settles the decision", () => {
    for (const landing of ["setup", "admin", "authorize", "browser"] as const) {
      for (const path of routes) {
        const target = landingRedirect(landing, path);
        if (target === null) {
          // Already settled: staying put is the whole answer.
          expect(landingRedirect(landing, path)).toBeNull();
          continue;
        }
        // Following the redirect must land the visitor where no further redirect is due.
        expect(landingRedirect(landing, target), `${landing} via ${path} → ${target}`).toBeNull();
      }
    }
  });

  it("does not bounce a configured instance that simply opens the root", () => {
    // The catch-all `/*path` matches `/`, so a naive "always redirect" would loop here.
    expect(landingRedirect("browser", "/")).toBe(null);
    expect(landingRedirect("browser", "/?")).toBe(null);
  });

  it("moves a visitor still sitting on a gate route forward once the instance is ready", () => {
    expect(landingRedirect("browser", "/setup/")).toBe("/");
    expect(landingRedirect("browser", "/authorize")).toBe("/");
  });
});
