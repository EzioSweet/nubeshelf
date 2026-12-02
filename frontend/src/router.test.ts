import { describe, expect, it } from "vitest";

import { resolveLanding } from "./router";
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
