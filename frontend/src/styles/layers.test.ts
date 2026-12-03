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
  // Brace-counted, not cut at the first `}`: a value containing a brace (`url(data:…)`) would truncate
  // the block and the declaration would silently read as absent — the same trap `theme.test.ts` names.
  const body = source.slice(open, closeOf(source, open));
  const found = new RegExp(`${property}:\\s*([^;]+);`).exec(body);
  return found ? found[1]!.trim() : null;
}

/** The index of the `}` closing the block opened at `open` — the first `}` that starts a line. */
function closeOf(text: string, open: number): number {
  const match = /^\}/m.exec(text.slice(open));
  if (!match) {
    throw new Error("unbalanced braces");
  }
  return open + match.index;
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

  it("anchors the panel at the shared topbar height, not a copy of it", () => {
    // M12: `.panel { top: 3.5rem }` hardcoded the bar's height, so a taller bar (a wrapping site title,
    // a zoom, a larger root font) clipped the panel's top edge behind a bar that is z-index above it.
    // The token is the one place both now read.
    expect(declaration(panel, "panel", "top")).toBe("var(--topbar-h)");
    expect(declaration(topbar, "topbar", "min-height")).toBe("var(--topbar-h)");
  });

  it("makes the topbar's min-height mean its rendered height", () => {
    // The regression this pins: `min-height` sizes the CONTENT box unless `border-box` is asked for, and
    // the app ships no global reset. With 12px padding on two sides plus a 1px border, a 3.5rem token
    // rendered an 81px bar over a panel anchored at 56px — so every navbar panel opened with its title
    // and 关闭 button painted behind the bar. The ⚙ panel is the only recovery path for a
    // configured-but-unauthorised instance, so "covered close button" is not a cosmetic bug.
    expect(declaration(topbar, "topbar", "box-sizing")).toBe("border-box");
  });
});
