import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

/**
 * The 留空表示保持不变 rule, pinned at the source level.
 *
 * Both settings writes now read a blank secret as *keep*, and that agreement is the point. `POST /api/setup`
 * used to write all eight fields verbatim while `PUT /api/settings` ran the two secrets through
 * `keep_if_empty`, and the asymmetry was the root of a whole class of trap: neither secret is ever echoed
 * back, so both wizard fields always start blank on a returning owner's form, and the harmless-looking
 * "edit the title, save" path wiped the Azure secret and — worse — the site password, silently turning a
 * protected instance world-readable. The UI stood in front of that with a confirmation tick per field.
 * The write is no longer destructive, so the ticks are gone, and this file exists to keep it that way:
 *
 * - swap either endpoint back to verbatim and the copy assertions below fail, because the words on screen
 *   would then be a lie about what a save does;
 * - reintroduce a confirm-tick for a blank secret and the "nothing to confirm" assertions fail, because a
 *   confirmation for a hazard the server no longer has teaches the wrong rule.
 *
 * Comments are stripped before anything is matched (`code`), for two reasons: a prose mention of the other
 * form's copy must not satisfy an assertion about a component, and the same mention must not *fail* one.
 */
const panel = readFileSync(fileURLToPath(new URL("./components/SettingsPanel.tsx", import.meta.url)), "utf8");
const wizard = readFileSync(fileURLToPath(new URL("./views/SetupView.tsx", import.meta.url)), "utf8");

/** Strip comments, so a mention in prose cannot satisfy an assertion about the code. */
function code(text: string): string {
  return text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/^\s*\/\/.*$/gm, "");
}

const panelCode = code(panel);
const wizardCode = code(wizard);

describe("both settings writes promise keep-on-blank", () => {
  it("says 留空表示保持不变 on the fields that are prefilled", () => {
    // The site password, the Azure section's lead-in, and the secret's hint.
    expect(panelCode.match(/留空表示保持不变/g)?.length).toBeGreaterThanOrEqual(3);
  });

  it("says the same thing in the wizard, in the wizard's own words", () => {
    // 留空保持不变 (placeholder) for the secret, and 留空表示保持不变 for the password when one is set.
    expect(wizardCode).toContain("留空保持不变");
    expect(wizardCode).toContain("留空表示保持已保存的那个");
    expect(wizardCode).toContain("留空表示保持不变");
  });

  it("neither form promises a clear, because neither write can perform one", () => {
    // An empty `sitePassword` cannot clear anything on either endpoint, and neither can an empty
    // `clientSecret`. Promising a clear would be worse than saying nothing: the owner would believe the
    // credential was removed and leave it in place.
    expect(panelCode).not.toContain("留空将清除");
    expect(wizardCode).not.toContain("留空将清除");
  });

  it("still states, in both places, that a site password can be changed but not removed", () => {
    // Task 12's ledger rule, now true of both forms because both read a blank as keep.
    expect(panelCode).toContain("口令只能修改，不能清除");
    expect(wizardCode).toContain("口令只能修改，不能清除");
  });

  it("states the honest recovery route in both places", () => {
    // There is no clear-password write anywhere, so the only way out is the data directory.
    expect(panelCode).toContain("停止服务并删除数据目录");
    expect(wizardCode).toContain("停止服务并删除数据目录");
  });

  it("does not offer a control that clears the password", () => {
    // From the other side: a control promising a clear could only lie. A future "just add a checkbox"
    // change would put 将清除 and 口令 on the same line of one of these components, which is what this
    // refuses.
    for (const source of [panelCode, wizardCode]) {
      expect(source).not.toMatch(/将清除[^\n]*口令/);
    }
  });
});

describe("the wizard has nothing left to confirm", () => {
  /**
   * The tick machinery is gone, and it must stay gone.
   *
   * `setupSubmitBlockers` existed only because `POST /api/setup` wrote the two secrets verbatim. Once the
   * backend keeps a blank, a tick would be asking the owner to authorise a destructive write that cannot
   * happen — and worse, it would teach 留空将清除 to anyone who read it, which is the exact belief that
   * caused the original incident.
   */
  it("no longer computes or gates on blockers", () => {
    expect(wizardCode).not.toContain("setupSubmitBlockers");
    expect(wizardCode).not.toContain("clearsClientSecret");
    expect(wizardCode).not.toContain("clearsSitePassword");
  });

  it("renders no confirmation checkbox", () => {
    expect(wizardCode).not.toMatch(/type="checkbox"/);
    expect(wizardCode).not.toContain("我确认：本次保存将清除");
  });

  it("still refuses the one field the backend refuses: an empty client id", () => {
    // The check is not about destructiveness — an empty client id cannot work at all, and the backend
    // answers 400 for it (`src/web/api.rs`). Removing this would just move the failure to the server.
    expect(wizardCode).toMatch(/if \(form\(\)\.clientId\.trim\(\) === ""\) \{/);
    expect(wizardCode).toContain("Client ID 不能为空");
  });

  it("still sends all eight fields", () => {
    // The payload shape is unchanged: the backend defaults anything missing, so a partial body would
    // blank a setting that has no keep-if-empty rule (title, logo, tenant, redirect uri).
    expect(readFileSync(fileURLToPath(new URL("./api/setup.ts", import.meta.url)), "utf8")).toMatch(
      /tenant: joinTenant\(form\.tenant\),[\s\S]*clientId:[\s\S]*clientSecret: form\.clientSecret,[\s\S]*redirectUri:[\s\S]*siteTitle:[\s\S]*sitePassword: form\.sitePassword,[\s\S]*siteLogo: form\.siteLogo,[\s\S]*streamMode: form\.streamMode,/,
    );
  });
});

describe("the settings panel still gates a save that drops the refresh token", () => {
  /**
   * The one confirmation that remains, and why it is a different animal.
   *
   * Changing a credential really does delete `meta:refresh_token` server-side, so this tick authorises a
   * consequence that actually happens. It is also only ever shown when a credential *differs* — an
   * untouched prefilled field is neither a change nor a write.
   */
  it("asks for a tick only when a credential would change", () => {
    expect(panelCode).toMatch(/if \(changed\(\)\.length > 0 && !confirmReauth\(\)\) \{/);
    expect(panelCode).toMatch(/<Show when=\{changed\(\)\.length > 0\}>/);
  });

  it("re-arms the tick when a credential field is edited", () => {
    expect(panelCode).toMatch(/setConfirmReauth\(false\)/);
  });
});
