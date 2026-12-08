import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

/**
 * The entry point is where the splat's safety guarantee is made, and the guarantee is about *order*, so
 * it is checked here the same way `styles/theme.test.ts` checks the inline theme script: by reading the
 * source and asserting the wiring is present and happens in the right sequence.
 *
 * Why it matters. `@solidjs/router` 1.0.3 runs `decodeURI(location.pathname)` inside the active-state
 * memo of every `<A>`, created eagerly during a render pass. A bare `%` in the address bar makes that
 * throw an unrecoverable `URIError` — no `ErrorBoundary` a route installs can catch it, because the
 * throw happens in router-owned code before any route effect of ours could run. So the repair cannot
 * live in a route: it has to happen before `render()`, and before `<Router>` binds its own `popstate`
 * listener (listeners bound earlier run first). A route-level mitigation would work only by accident
 * of render order, and any component that mounts a link in the same pass as a malformed location would
 * silently break it.
 *
 * The pure half — what "canonical" means, and that a rewrite never changes which directory a path
 * names — is `canonicalPathname` in `lib/path.ts`, tested in `lib/path.test.ts`. What is tested here
 * is that the boundary actually uses it.
 */
const source = readFileSync(fileURLToPath(new URL("./index.tsx", import.meta.url)), "utf8");

/** Strip comments, so a mention in prose cannot satisfy an assertion about the code. */
function code(text: string): string {
  return text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/^\s*\/\/.*$/gm, "");
}

describe("index.tsx — the splat boundary", () => {
  const body = code(source);

  it("imports the canonicaliser from lib/path rather than restating it", () => {
    expect(body).toMatch(/import\s*\{[^}]*canonicalPathname[^}]*\}\s*from\s*"\.\/lib\/path"/);
  });

  it("repairs the address bar before it renders the app", () => {
    // A bare statement call, not the `function canonicalizeLocation()` declaration above it.
    const call = /^\s*canonicalizeLocation\(\);$/m.exec(body);
    const rendered = body.indexOf("render(");
    expect(call, "index.tsx must call canonicalizeLocation() as a statement").not.toBeNull();
    expect(rendered).toBeGreaterThan(-1);
    expect(call!.index, "the rewrite must run before render()").toBeLessThan(rendered);
  });

  it("binds a popstate listener, so back/forward into a malformed entry is repaired too", () => {
    expect(body).toMatch(/addEventListener\(\s*"popstate"\s*,\s*canonicalizeLocation\s*\)/);
    // Bound before `render()`, which is where `<Router>` binds its own listener; ours must run first.
    //
    // Both indexes are checked for presence before they are compared. A bare `indexOf(a) < indexOf(b)`
    // passes when `a` is missing — `-1` is less than anything — so deleting the listener would have left
    // this half of the assertion green and the failure to the regex above alone.
    const bound = body.indexOf('addEventListener("popstate"');
    const rendered = body.indexOf("render(");
    expect(bound, "the popstate listener must be present").toBeGreaterThanOrEqual(0);
    expect(rendered, "render() must be present").toBeGreaterThanOrEqual(0);
    expect(bound, "the rewrite must run before render()").toBeLessThan(rendered);
  });

  it("rewrites with replaceState, never pushState, so a spelling fix adds no history entry", () => {
    expect(body).toMatch(/history\.replaceState\(/);
    expect(body).not.toMatch(/history\.pushState\(/);
  });

  it("only rewrites when there is somewhere to move the path, which is what stops a loop", () => {
    // `canonicalPathname` returns "" for an already-canonical path; the caller must not write then.
    expect(body).toMatch(/canonical\s*!==\s*""/);
  });

  it("feeds the canonicaliser the query and the hash too, so a repair cannot drop them", () => {
    // `location.pathname` alone carries neither, and a rewrite that lost `?preview=…` or a fragment
    // would silently break whatever put them there (Task 18's preview, an in-page anchor).
    expect(body).toMatch(/location\.pathname\s*\+\s*location\.search\s*\+\s*location\.hash/);
    expect(body).not.toMatch(/canonicalPathname\(\s*location\.pathname\s*\)/);
  });
});
