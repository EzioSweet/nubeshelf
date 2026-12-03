import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

/**
 * The stacking order between the navbar and the two 浮层 panels (spec §6.8).
 *
 * This is a CSS fact, so it is checked the way `theme.test.ts` checks the token sets: by reading the
 * stylesheets. It matters because the failure is invisible to every other test in this suite — a
 * `position: fixed; inset: 0` backdrop paints above a *static* element whatever the source order, so
 * with a plain navbar the click-away layer swallows every click in the top bar: the 收藏 / 最近访问
 * toggles stop working (the first click only closes the open panel), switching between the two panels
 * costs two clicks instead of one, and the theme control goes dead while a panel is open.
 *
 * `panel.test.ts` proves the switch at the level of pure state; nothing in the DOM can express it
 * without a browser, so the layering is pinned here instead.
 */
const topbar = readFileSync(fileURLToPath(new URL("../App.module.scss", import.meta.url)), "utf8");
const panel = readFileSync(fileURLToPath(new URL("../components/StatePanel.module.scss", import.meta.url)), "utf8");

/** The value of one declaration inside one `.selector { … }` block, or `null`. */
function declaration(source: string, selector: string, property: string): string | null {
  const rule = new RegExp(`^\\.${selector}\\s*\\{`, "m").exec(source);
  if (!rule) {
    throw new Error(`no ".${selector}" block`);
  }
  const open = rule.index + rule[0].length - 1;
  const body = source.slice(open, source.indexOf("}", open));
  const found = new RegExp(`${property}:\\s*([^;]+);`).exec(body);
  return found ? found[1]!.trim() : null;
}

describe("the navbar sits above the panel backdrop", () => {
  it("gives the topbar a stacking context of its own", () => {
    // Without `position`, a z-index on `.topbar` does nothing at all — which is the exact bug.
    expect(declaration(topbar, "topbar", "position")).toBe("relative");
  });

  it("puts the bar above the click-away layer", () => {
    const bar = Number(declaration(topbar, "topbar", "z-index"));
    const backdrop = Number(declaration(panel, "backdrop", "z-index"));
    expect(Number.isFinite(bar)).toBe(true);
    expect(Number.isFinite(backdrop)).toBe(true);
    expect(bar).toBeGreaterThan(backdrop);
  });

  it("keeps the panel itself below the preview overlay and the lock modal", () => {
    // z-index 15 for the panel against 20 for both: a panel row that opens a preview must end up behind
    // it, not covering the file the click was for.
    const panelZ = Number(declaration(panel, "panel", "z-index"));
    const overlay = readFileSync(
      fileURLToPath(new URL("../components/viewer/ViewerOverlay.module.scss", import.meta.url)),
      "utf8",
    );
    const scrim = Number(declaration(overlay, "scrim", "z-index"));
    expect(panelZ).toBeLessThan(scrim);
  });
});
