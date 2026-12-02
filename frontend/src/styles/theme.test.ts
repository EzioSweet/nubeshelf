import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

/**
 * theme.scss is the single theme entry point (spec §7.4): every token the dark default defines has
 * to be redefined by the light override, or switching themes leaves a dark colour behind.
 */
const source = readFileSync(fileURLToPath(new URL("./theme.scss", import.meta.url)), "utf8");

/**
 * Names of the custom properties declared by the top-level rule whose selector is `selector`.
 * Anchored to the start of a line so a mention inside a comment does not count.
 */
function tokensOf(selector: string): string[] {
  const rule = new RegExp(`^${selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\s*\\{`, "m");
  const match = rule.exec(source);
  if (!match) {
    throw new Error(`theme.scss has no "${selector}" block`);
  }
  const open = match.index + match[0].length - 1;
  const close = source.indexOf("}", open);
  return [...source.slice(open + 1, close).matchAll(/(--[\w-]+)\s*:/g)].map((found) => found[1]!);
}

describe("theme.scss", () => {
  const dark = tokensOf(":root");
  const light = tokensOf('[data-theme="light"]');

  it("defines the tokens the plan names", () => {
    for (const token of [
      "--bg",
      "--surface",
      "--text",
      "--muted",
      "--accent",
      "--radius",
      "--font-sans",
      "--font-mono",
    ]) {
      expect(dark).toContain(token);
    }
  });

  it("carries the extras later components need instead of inventing their own", () => {
    for (const token of [
      "--border",
      "--surface-hover",
      "--overlay",
      "--danger",
      "--shadow",
      "--accent-contrast",
    ]) {
      expect(dark).toContain(token);
    }
  });

  it("gives every dark token a light value", () => {
    expect(light.length).toBeGreaterThan(0);
    expect(new Set(light)).toEqual(new Set(dark));
  });

  it("declares no component selectors — only tokens", () => {
    // The theme file is tokens only; component styling belongs to *.module.scss.
    expect(source).not.toMatch(/^\s*\.(?!root)[\w-]+\s*\{/m);
    expect(source).not.toMatch(/^\s*(body|h1|h2|button|a)\s*\{/m);
  });
});
