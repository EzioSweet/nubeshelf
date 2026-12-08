import { describe, expect, it } from "vitest";

import { LANDING_ROUTES, isGateRoute, landingRedirect, normalizePathname, resolveLanding } from "./router";
import type { Config } from "./types";

/** Builds a fully authorised config: the caller overrides only what a case cares about. */
function config(overrides: Partial<Config> = {}): Config {
  return {
    siteTitle: "我的网盘",
    siteLogo: "",
    siteAuthRequired: false,
    authorized: true,
    setupRequired: false,
    prefill: {
      tenant: "organizations",
      clientId: "",
      redirectUri: "",
      hasClientSecret: false,
      siteTitle: "我的网盘",
      siteLogo: "",
      streamMode: "redirect",
    },
    ...overrides,
  };
}

describe("resolveLanding", () => {
  it("sends an uninitialised instance to setup whatever else is true", () => {
    expect(resolveLanding(config({ setupRequired: true }), false)).toBe("setup");
    expect(resolveLanding(config({ setupRequired: true }), true)).toBe("setup");
    // setupRequired outranks a site password and an existing session.
    expect(
      resolveLanding(config({ setupRequired: true, siteAuthRequired: true, authorized: false }), true),
    ).toBe("setup");
    expect(
      resolveLanding(config({ setupRequired: true, siteAuthRequired: true, authorized: true }), true),
    ).toBe("setup");
  });

  it("asks for the site password before anything else when it is required", () => {
    expect(resolveLanding(config({ siteAuthRequired: true }), false)).toBe("login");
    // Not authorised yet, but the site password comes first.
    expect(resolveLanding(config({ siteAuthRequired: true, authorized: false }), false)).toBe("login");
    // setupRequired still outranks the site password.
    expect(
      resolveLanding(config({ setupRequired: true, siteAuthRequired: true }), false),
    ).toBe("setup");
  });

  it("guides an authenticated visitor without a OneDrive token to the authorize page", () => {
    expect(resolveLanding(config({ authorized: false }), true)).toBe("authorize");
    expect(
      resolveLanding(config({ authorized: false, siteAuthRequired: true }), true),
    ).toBe("authorize");
  });

  it("lands a fully authorised session in the browser", () => {
    expect(resolveLanding(config(), true)).toBe("browser");
    // No site password configured: an anonymous session is already "authenticated" enough.
    expect(resolveLanding(config(), false)).toBe("browser");
  });

  it("covers the whole matrix of the four config flags against authenticated", () => {
    const cases: Array<[boolean, boolean, boolean, boolean, "setup" | "authorize" | "login" | "browser"]> = [
      // [setupRequired, siteAuthRequired, authorized, authenticated, expected]
      [true, true, true, true, "setup"],
      [true, true, true, false, "setup"],
      [true, true, false, true, "setup"],
      [true, true, false, false, "setup"],
      [true, false, true, true, "setup"],
      [true, false, true, false, "setup"],
      [true, false, false, true, "setup"],
      [true, false, false, false, "setup"],
      [false, true, true, true, "browser"],
      [false, true, true, false, "login"],
      [false, true, false, true, "authorize"],
      [false, true, false, false, "login"],
      [false, false, true, true, "browser"],
      [false, false, true, false, "browser"],
      [false, false, false, true, "authorize"],
      [false, false, false, false, "authorize"],
    ];

    for (const [setupRequired, siteAuthRequired, authorized, authenticated, expected] of cases) {
      const cfg = config({ setupRequired, siteAuthRequired, authorized });
      expect(resolveLanding(cfg, authenticated)).toBe(expected);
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
    // anyone to — a resolved browser means "stay where you are".
    expect(LANDING_ROUTES).toEqual({ setup: "/setup", login: "/login", authorize: "/authorize" });
    expect("browser" in LANDING_ROUTES).toBe(false);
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
    expect(normalizePathname("/login#top")).toBe("/login");
  });

  it("treats an empty path as the root", () => {
    expect(normalizePathname("")).toBe("/");
  });
});

describe("isGateRoute", () => {
  it("recognises exactly the three gate routes", () => {
    for (const route of ["/setup", "/login", "/authorize"]) {
      expect(isGateRoute(route)).toBe(true);
      expect(isGateRoute(`${route}/`)).toBe(true);
    }
    expect(isGateRoute("/")).toBe(false);
    expect(isGateRoute("/相册")).toBe(false);
    // A directory called "login" is a browser path, not the gate route.
    expect(isGateRoute("/login/me")).toBe(false);
  });
});

describe("landingRedirect", () => {
  const routes = ["/", "/setup", "/login", "/authorize", "/相册/2024"] as const;

  it("sends every landing that has a route there, and nowhere else", () => {
    const cases: Array<[ReturnType<typeof resolveLanding>, string, string | null]> = [
      // [landing, current path, expected target (null = stay)]
      // A gate landing owns the screen: any other address is redirected to it.
      ["setup", "/", "/setup"],
      ["setup", "/setup", null],
      // A configured, password-protected, unauthorised instance still reports `setup`, and /login is
      // the only door into it — so the guard must not slam it.
      ["setup", "/login", null],
      ["setup", "/authorize", "/setup"],
      ["setup", "/相册/2024", "/setup"],
      ["login", "/", "/login"],
      ["login", "/setup", "/login"],
      ["login", "/login", null],
      ["login", "/authorize", "/login"],
      ["login", "/相册/2024", "/login"],
      ["authorize", "/", "/authorize"],
      // The authorize page's "返回设置" link must survive the guard, so /setup is sticky here.
      ["authorize", "/setup", null],
      ["authorize", "/login", "/authorize"],
      ["authorize", "/authorize", null],
      ["authorize", "/相册/2024", "/authorize"],
      // The browser owns no route: a deep link stays put, and only a gate route is moved forward.
      ["browser", "/", null],
      ["browser", "/相册/2024", null],
      ["browser", "/setup", "/"],
      ["browser", "/login", "/"],
      ["browser", "/authorize", "/"],
    ];

    for (const [landing, path, expected] of cases) {
      expect(landingRedirect(landing, path), `${landing} from ${path}`).toBe(expected);
    }
  });

  it("never returns the current path, which is what stops a redirect loop", () => {
    // Every landing × every route: the answer is either null or a route the visitor is not on.
    for (const landing of ["setup", "login", "authorize", "browser"] as const) {
      for (const path of routes) {
        const target = landingRedirect(landing, path);
        if (target !== null) {
          expect(target).not.toBe(normalizePathname(path));
        }
      }
    }
  });

  it("is idempotent: applying the answer once settles the decision", () => {
    for (const landing of ["setup", "login", "authorize", "browser"] as const) {
      for (const path of routes) {
        const target = landingRedirect(landing, path);
        // Following the redirect must land the visitor where no further redirect is due.
        expect(target === null ? null : landingRedirect(landing, target)).toBe(null);
      }
    }
  });

  it("does not bounce a configured instance that simply opens the root", () => {
    // The catch-all `/*path` matches `/`, so a naive "always redirect" would loop here.
    expect(landingRedirect("browser", "/")).toBe(null);
    expect(landingRedirect("browser", "/?")).toBe(null);
  });

  it("moves a visitor still sitting on a gate route forward once setup is complete", () => {
    expect(landingRedirect("browser", "/setup/")).toBe("/");
  });

  it("keeps the two gate escape hatches open, and only those", () => {
    // /login while the landing is setup, and /setup while it is authorize: both are exits a gate page
    // offers on purpose. Everything else is claimed.
    expect(landingRedirect("setup", "/setup")).toBe(null);
    expect(landingRedirect("setup", "/login")).toBe(null);
    expect(landingRedirect("setup", "/authorize")).toBe("/setup");
    expect(landingRedirect("login", "/setup")).toBe("/login");
    expect(landingRedirect("login", "/authorize")).toBe("/login");
    expect(landingRedirect("authorize", "/setup")).toBe(null);
    expect(landingRedirect("authorize", "/login")).toBe("/authorize");
  });

  it("never sends anyone on a round trip through an escape hatch", () => {
    // An exemption is one hop only: the target of a redirect is never itself exempt, so following
    // the answer always arrives at the landing's own route.
    for (const landing of ["setup", "login", "authorize"] as const) {
      const target = landingRedirect(landing, "/相册/2024");
      expect(landingRedirect(landing, target ?? "")).toBe(null);
    }
  });
});
