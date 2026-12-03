import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

/**
 * The 留空表示保持不变 / 留空将清除 rule, pinned at the source level.
 *
 * The two forms look alike and mean opposite things, because the two endpoints read an empty string
 * differently:
 *
 * - `PUT /api/settings` runs `sitePassword`, `tenant` and `clientSecret` through `keep_if_empty`
 *   (`src/web/api.rs`), so a blank field **keeps** what is stored. The panel therefore says
 *   留空表示保持不变, and states that a site password can be changed but never removed.
 * - `POST /api/setup` writes all eight fields verbatim, so a blank field **clears** what is stored.
 *   The wizard therefore says 留空将清除 and demands a tick before it lets either secret through.
 *
 * The ledger flagged this as the copy that "getting backwards is a bug", and it is the kind of bug
 * nobody notices: swap the two words and both forms still save, still show 已保存, and one of them
 * now wipes a credential the owner meant to keep. The pure halves are covered by
 * `settingsValidation.test.ts` and `setup.test.ts`; what nothing else could catch is the *words on
 * screen*, and a component test would need a DOM this suite does not have. So this reads the two
 * sources the way `index.test.ts` and `styles/layers.test.ts` read theirs.
 *
 * Comments are stripped before anything is matched (`code`), for two reasons: a prose mention of the
 * other form's copy — the panel explains the wizard's rule at length — must not satisfy an assertion
 * about the panel, and the same mention must not *fail* one.
 */
const panel = readFileSync(fileURLToPath(new URL("./components/SettingsPanel.tsx", import.meta.url)), "utf8");
const wizard = readFileSync(fileURLToPath(new URL("./views/SetupView.tsx", import.meta.url)), "utf8");

/** Strip comments, so a mention in prose cannot satisfy an assertion about the code. */
function code(text: string): string {
  return text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/^\s*\/\/.*$/gm, "");
}

const panelCode = code(panel);
const wizardCode = code(wizard);

describe("the settings panel promises keep-on-blank", () => {
  it("says 留空表示保持不变 on the fields that are prefilled", () => {
    // The site password, the Azure section's lead-in, and the secret's hint.
    expect(panelCode.match(/留空表示保持不变/g)?.length).toBeGreaterThanOrEqual(3);
  });

  it("never says 留空将清除, which would be a lie about PUT /api/settings", () => {
    // An empty `sitePassword` cannot clear anything here, and an empty `clientSecret` cannot either:
    // both run through `keep_if_empty`. Promising a clear would be worse than saying nothing, because
    // the owner would believe the credential was removed and leave it in place.
    expect(panelCode).not.toContain("留空将清除");
  });

  it("still states that a site password can be changed but not removed", () => {
    // Task 12's ledger rule: no clear-password affordance, and copy that matches.
    expect(panelCode).toContain("口令只能修改，不能清除");
  });

  it("does not offer a control that clears the password", () => {
    // Task 12's ledger rule again, from the other side: `PUT /api/settings` has no clear-password
    // write, so a control promising one could only lie. A future "just add a checkbox" change would
    // put 将清除 and 口令 on the same line of this component, which is what this refuses.
    expect(panelCode).not.toMatch(/将清除[^\n]*口令/);
    // And the recovery route it does state is the honest one: stop the service, delete the data dir.
    expect(panelCode).toContain("停止服务并删除数据目录");
  });
});

describe("the setup wizard promises clear-on-blank", () => {
  it("says 留空将清除 for both secrets", () => {
    // The placeholder and the hint for the client secret, then the same pair for the site password.
    expect(wizardCode.match(/留空将清除/g)?.length).toBeGreaterThanOrEqual(4);
  });

  it("never says 留空表示保持不变, which would be a lie about POST /api/setup", () => {
    // Setup has no keep-if-empty rule: an omitted or empty field stores an empty value. Telling a
    // first-time visitor that blank means "keep" would leave them believing a secret was saved.
    expect(wizardCode).not.toContain("留空表示保持不变");
  });

  it("still spells out what a cleared site password means", () => {
    expect(wizardCode).toContain("任何人都能访问本站点");
  });
});

describe("both destructive wizard defaults need an explicit tick", () => {
  /**
   * The wiring, not just the words.
   *
   * `setupSubmitBlockers` is unit-tested in `api/setup.test.ts`; what nothing else would catch is the
   * view forgetting to *use* it — the same class of bug as a guard that computes the right answer and
   * then navigates anyway. Both flags come from `/api/config`: `prefill.hasClientSecret` for the
   * secret, `siteAuthRequired` for the password (`!site_password.is_empty()` in `src/web/api.rs`).
   */
  it("passes both stored-secret flags into the blocker", () => {
    expect(wizardCode).toContain("setupSubmitBlockers(");
    expect(wizardCode).toMatch(/setupSubmitBlockers\(\s*form\(\),\s*props\.config\.prefill,\s*props\.config\.siteAuthRequired\s*\)/);
  });

  it("refuses a submit while any blocker is unconfirmed", () => {
    // A filter over the whole list, so a third destructive field would fail closed rather than ship
    // unguarded — which is exactly how the password case got through the first time.
    expect(wizardCode).toMatch(/blockers\(\)\.filter\(\(blocker\) => !confirmed\(\)\[blocker\]\)/);
  });

  it("offers one checkbox per blocker, and both start unticked", () => {
    expect(wizardCode).toContain("我确认：本次保存将清除已保存的 client_secret");
    expect(wizardCode).toContain("我确认：本次保存将清除已保存的站点口令");
    expect(wizardCode).toMatch(/clearsClientSecret:\s*false/);
    expect(wizardCode).toMatch(/clearsSitePassword:\s*false/);
  });

  it("re-arms the tick when the field it covered is edited", () => {
    // A tick given for "the secret field is blank" must not survive the owner typing a secret — or
    // clearing it again — because it authorised a different submit.
    expect(wizardCode).toMatch(/if \(key === "clientSecret"\) \{\n\s*setConfirmed\(/);
    expect(wizardCode).toMatch(/if \(key === "sitePassword"\) \{\n\s*setConfirmed\(/);
  });
});
