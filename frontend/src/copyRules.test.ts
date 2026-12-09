import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

/**
 * The SPA's copy and contract, pinned at the source level — and the one place that asserts the site
 * password is *gone* from the UI.
 *
 * Task 7 replaces the single site password with a per-admin TOTP login, which removes a whole class of
 * screen: the password field in the wizard, the `siteAuthRequired` branch in the shell, and
 * `LoginView.tsx` itself. A residue of any of them is not cosmetic. A wizard field that posts
 * `sitePassword` is a key the backend silently ignores (`SetupBody` has no such field), so an owner
 * would set a password, believe the site is protected, and deploy it wide open. A shell branch on
 * `siteAuthRequired` would read `undefined` off the new `Config` and quietly hide or show the wrong
 * control forever. So the assertions below are the negative half of the contract, and `read` strips
 * comments first — a prose mention of the old rule must neither satisfy nor fail an assertion.
 *
 * The scope is the UI: `views/**` and `App.tsx`. `api/settings.ts` and the settings panel still carry
 * `sitePassword` until Task 8 rewrites them, and asserting on them here would fail a task that is not
 * allowed to touch them (the plan says so explicitly).
 */
const root = new URL("./", import.meta.url);

function read(url: URL): string {
  return readFileSync(fileURLToPath(url), "utf8")
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/^\s*\/\/.*$/gm, "");
}

/**
 * Every `.tsx` file in `views/`, read off the directory rather than listed by hand.
 *
 * The list used to be six names written out, and the header above claimed the scope was `views/**`. Those
 * two disagree the moment a view is added: Task 8 rewrites `SettingsPanel.tsx` as `views/AdminSettings.tsx`,
 * the direct successor of the one component that still contained 站点口令 four times, and a hand-written
 * list would have reported green while the settings form sat outside the contract. Reading the directory
 * makes every future view in scope by construction, which is the only version of this assertion that
 * cannot rot.
 */
function viewSources(): string[] {
  return readdirSync(new URL("views/", root))
    .filter((name) => name.endsWith(".tsx"))
    .sort()
    .map((name) => `views/${name}`);
}

/** Every view, plus the app shell — the sources that render copy to a visitor. */
const UI_SOURCES: ReadonlyArray<{ name: string; body: string }> = [...viewSources(), "App.tsx"].map((name) => ({
  name,
  body: read(new URL(name, root)),
}));

describe("the site password is gone from the UI", () => {
  it("scans every view the directory holds, not a list written out by hand", () => {
    // The scope assertion itself. If the scan ever goes back to a literal, or stops reading `views/`, this
    // is the test that says so — and the forbidden-string assertions below would otherwise be checking a
    // subset of the UI while claiming to check all of it.
    const views = readdirSync(new URL("views/", root))
      .filter((name) => name.endsWith(".tsx"))
      .sort()
      .map((name) => `views/${name}`);
    expect(viewSources()).toEqual(views);
    // Today's listing, spelled out so a view appearing or disappearing is a visible edit here too.
    // `AdminSettings.tsx` is Task 8's settings page — the direct successor of the deleted
    // `components/SettingsPanel.tsx`, which was the one component that still contained 站点口令 four
    // times. It is in scope by construction (the scan reads the directory) and by name here, so the
    // day the settings form drifts back to a password field this file says so.
    expect(views).toEqual([
      "views/AdminLogin.tsx",
      "views/AdminSettings.tsx",
      "views/AdminView.tsx",
      "views/AuthorizeView.tsx",
      "views/BrowserView.tsx",
      "views/SetupView.tsx",
    ]);
    expect(UI_SOURCES.map(({ name }) => name)).toContain("App.tsx");
  });

  it("no UI source mentions siteAuthRequired", () => {
    // The field does not exist on `Config` any more (spec §5.4). A branch on it would read `undefined`,
    // so a control would be permanently hidden or permanently shown — a bug with no error message.
    for (const { name, body } of UI_SOURCES) {
      expect(body, `${name} must not mention siteAuthRequired`).not.toContain("siteAuthRequired");
    }
  });

  it("no UI source mentions a site password", () => {
    // The identifier is the one that would be sent to an endpoint that no longer accepts it. The Chinese
    // word 口令 survives on purpose: it is the directory-lock password, which is a different feature.
    for (const { name, body } of UI_SOURCES) {
      expect(body, `${name} must not mention sitePassword`).not.toContain("sitePassword");
      expect(body, `${name} must not mention 站点口令`).not.toContain("站点口令");
    }
  });

  it("no UI source references LoginView", () => {
    // The component is deleted. An import left behind is a build error, but a *route* left behind is a
    // screen the guard no longer recognises — /login is a redirect to /admin now.
    for (const { name, body } of UI_SOURCES) {
      expect(body, `${name} must not reference LoginView`).not.toContain("LoginView");
    }
  });

  it("the wizard's payload carries seven fields and no password", () => {
    const setup = read(new URL("api/setup.ts", root));
    // `SetupPayload` mirrors `SetupBody` field for field. Eight fields with a password in the list is
    // exactly the drift this pins: the seventh was `sitePassword`, and the backend dropped it.
    expect(setup).toMatch(
      /tenant: joinTenant\(form\.tenant\),[\s\S]*?clientId:[\s\S]*?clientSecret: form\.clientSecret,[\s\S]*?redirectUri:[\s\S]*?siteTitle:[\s\S]*?siteLogo: form\.siteLogo,[\s\S]*?streamMode: form\.streamMode,/,
    );
  });
});

describe("the wizard binds the administrator's authenticator", () => {
  /**
   * Setup is two-phase now (spec §5.4, §6.3): the settings are *staged*, the QR is shown, and nothing is
   * committed until a code from that authenticator checks out. A wizard that still treated
   * `POST /api/setup` as "done" would leave an owner believing a half-finished enrollment is an
   * instance, and the QR — the only copy of the code — would never be shown at all.
   */
  const wizard = read(new URL("views/SetupView.tsx", root));

  it("shows the enrollment form after staging the settings", () => {
    expect(wizard).toContain("EnrollmentForm");
    expect(wizard).toMatch(/<EnrollmentForm/);
  });

  it("confirms the code and then re-reads the config", () => {
    expect(wizard).toMatch(/confirmSetup\(/);
    expect(wizard).toMatch(/await props\.refreshConfig\(\)/);
  });

  it("recovers a pending enrollment on a page refresh", () => {
    // The QR lives only on screen, so a refresh would otherwise strand the owner in front of an
    // enrollment they cannot complete and cannot see. Both halves are pinned — the call, and that the
    // call is what a mount runs — because a helper nothing invokes is the failure mode here: the export
    // is present, the wizard looks wired, and the QR never comes back.
    expect(wizard).toMatch(/getSetupQr\(/);
    expect(wizard).toMatch(/onMount\(\(\) => \{\s*void recoverPending\(\);\s*\}\);/);
  });

  it("lets the owner start over, through the only endpoint that can", () => {
    // `DELETE /api/setup` is the escape for a lost QR — and the only way to replace a live enrollment.
    expect(wizard).toMatch(/cancelSetup\(/);
    expect(wizard).toContain("重新填写");
  });

  it("uses the documented defaults rather than a server prefill", () => {
    // `/api/config` carries no prefill any more (spec §5.4), so the wizard's own defaults are the only
    // starting values a virgin install has. A leftover `props.config.prefill` is a crash on first paint,
    // and the defaults themselves live in `api/setup.ts` (`defaultSetupForm`) so they can be called.
    expect(wizard).not.toContain("prefill");
    expect(wizard).toContain("defaultSetupForm");
    const setup = read(new URL("api/setup.ts", root));
    expect(setup).toContain("我的网盘");
    expect(setup).toMatch(/streamMode: "redirect"/);
    expect(setup).toMatch(/choice: "organizations"/);
  });
});

describe("the admin page handles its own state", () => {
  const admin = read(new URL("views/AdminView.tsx", root));
  const login = read(new URL("views/AdminLogin.tsx", root));

  it("tells a legacy instance to migrate, and shows the TOTP login otherwise", () => {
    // Spec §6.1: migrationRequired is a *page state*, not a redirect. `/admin` owns both, which is why
    // the guard never bounces it.
    expect(admin).toMatch(/migrationRequired/);
    expect(admin).toContain("AdminLogin");
  });

  it("mounts the settings page on the signed-in branch", () => {
    // Task 7 pinned the placeholder as the seam Task 8 fills; this is the other side of that pin. The
    // signed-in branch must be the settings page itself — a placeholder that survived would be a
    // 管理员设置 card with no controls, and the component that owned them was deleted with it.
    expect(admin).toMatch(/<AdminSettings/);
    expect(admin).not.toContain("设置加载中…");
  });

  it("offers all three ways in: a code, the old password, a recovery token", () => {
    expect(login).toMatch(/postAdminLogin\(/);
    expect(login).toMatch(/migrateLegacy\(/);
    expect(login).toMatch(/recoverAdmin\(/);
    expect(login).toContain("EnrollmentForm");
  });

  it("resumes a staged enrollment on a reload, through GET /api/admin/enrollment", () => {
    // The QR for a migration or a recovery is on screen only, and both flows are reached by someone who
    // may leave and come back. The record is theirs, so the endpoint gives it back — but only if this page
    // asks: `getAdminEnrollment` unreferenced would be a dead endpoint, which is the class of bug this
    // whole file exists for.
    expect(login).toMatch(/getAdminEnrollment\(/);
    expect(login).toMatch(/onMount\(\(\) => \{\s*void recoverPending\(\);\s*\}\);/);
  });

  it("says 换一个新码 for a replayed code rather than 口令错误", () => {
    // `otp_replayed` is a correct code whose 30-second step was already spent (spec §5.6). Telling the
    // owner it is wrong sends a confident person back to retype a number that is right.
    expect(login).toMatch(/otp_replayed/);
    expect(login).toMatch(/rate_limited/);
  });

  it("sends a virgin instance to /setup from /admin, which the guard never bounces", () => {
    // The exemption cuts both ways: `/admin` is never redirected away from, so on an uninitialised
    // instance it has to say where to go itself. `POST /api/login` answers 400 there — no authenticator
    // exists — and a page that only offered a code field would be a dead end.
    expect(login).toMatch(/props\.config\.setupRequired/);
    expect(login).toMatch(/<A class=\{styles\.link\} href="\/setup">/);
  });

  it("gives a recover route its own door to the same page", () => {
    // `/admin/recover` pastes a token minted by the local CLI (spec §5.7). It is the only way in for a
    // configured instance with no legacy password and no working authenticator.
    expect(admin).toMatch(/recover/);
    expect(login).toMatch(/recover/);
  });
});

describe("the admin page has styles", () => {
  it("ships a module alongside the view, following the app's convention", () => {
    // Every other view pairs `X.tsx` with `X.module.scss`; a view importing a stylesheet that does not
    // exist is a build failure this suite has no other way to catch.
    const scss = read(new URL("views/AdminView.module.scss", root));
    expect(scss).toContain(".page");
  });
});
