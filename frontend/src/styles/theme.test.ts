import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

/**
 * theme.scss is the single theme entry point (spec §7.4): every token the dark default defines has
 * to be redefined by the light override, or switching themes leaves a dark colour behind.
 */
const source = readFileSync(fileURLToPath(new URL("./theme.scss", import.meta.url)), "utf8");

/**
 * The index of the `}` that closes the block opened at `open`.
 *
 * The block ends at the first `}` that starts a line, which is the file's own formatting rule. A naive
 * `indexOf("}", open)` stops at a brace *inside* a value — `url(data:…)`, an inline SVG — and truncates
 * the token set the symmetry test then compares against an equally truncated other set (M10).
 */
function closeOf(text: string, open: number): number {
  const match = /^\}/m.exec(text.slice(open));
  if (!match) {
    throw new Error("unbalanced braces");
  }
  return open + match.index;
}

/**
 * Names of the custom properties declared by the top-level rule whose selector is `selector`.
 * Anchored to the start of a line so a mention inside a comment does not count.
 */
function tokensOf(text: string, selector: string): string[] {
  const rule = new RegExp(`^${selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\s*\\{`, "m");
  const match = rule.exec(text);
  if (!match) {
    throw new Error(`theme.scss has no "${selector}" block`);
  }
  const open = match.index + match[0].length - 1;
  const body = text.slice(open + 1, closeOf(text, open));
  return [...body.matchAll(/(--[\w-]+)\s*:/g)].map((found) => found[1]!);
}

describe("theme.scss", () => {
  const dark = tokensOf(source, ":root");
  const light = tokensOf(source, '[data-theme="light"]');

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

describe("the token scanner", () => {
  it("reads a whole block even when a value contains a brace", () => {
    // The scanner's own regression test. A first-`}` cut stops inside the `url(data:x}y)` and drops
    // `--b`; compared against an equally truncated other set, the symmetry test would still pass.
    const sample = ':root {\n  --a: url("data:x}y");\n  --b: 1px;\n}\n';
    expect(tokensOf(sample, ":root")).toEqual(["--a", "--b"]);
    // …and the naive cut the fix replaced would have failed here, which is what makes this a real test.
    const open = sample.indexOf("{");
    expect(sample.slice(open + 1, sample.indexOf("}", open))).not.toContain("--b");
  });

  it("refuses an unbalanced block instead of reading to the end of the file", () => {
    expect(() => tokensOf(":root {\n  --a: 1px;\n", ":root")).toThrow(/unbalanced/);
  });
});
