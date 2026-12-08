import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

/**
 * The shell's wiring, pinned at the source level — the same technique as `index.test.ts`,
 * `copyRules.test.ts` and `styles/layers.test.ts`, because this suite has no DOM.
 *
 * Each assertion here names one line whose absence would silently remove a shipped feature. Three of the
 * four are the class the final review called "implemented server-side, unreachable in the UI": download,
 * logout, and the settings panel on a landing where it is the only way to fix the instance. A dead
 * endpoint is invisible to every other test in the repo, because every other test is about the endpoint.
 *
 * Comments are stripped first, so a prose mention of a feature cannot satisfy an assertion about it.
 */
function read(url: URL): string {
  return readFileSync(fileURLToPath(url), "utf8")
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/^\s*\/\/.*$/gm, "");
}

const shell = read(new URL("./App.tsx", import.meta.url));
const panel = read(new URL("./components/SettingsPanel.tsx", import.meta.url));
const overlay = read(new URL("./components/viewer/ViewerOverlay.tsx", import.meta.url));
const audioBar = read(new URL("./components/viewer/AudioBar.tsx", import.meta.url));
const card = read(new URL("./components/FileCard.tsx", import.meta.url));
const list = read(new URL("./components/FileList.tsx", import.meta.url));
const previewApi = read(new URL("./api/preview.ts", import.meta.url));

describe("the settings panel is reachable on the authorize landing", () => {
  /**
   * The recovery path for a configured, unauthorised instance (final review C1).
   *
   * That state lands on `/authorize`: `POST /api/setup` is 403 (no session can be minted without a
   * password), `POST /api/login` is 400 (there is no password), yet `PUT /api/settings` is writable. If
   * the ⚙ panel mounts only on the browser landing, the one endpoint that can fix the instance has no
   * UI, and recovery means deleting the data directory.
   */
  it("decides the panel's visibility from the landing, not only from the browser", () => {
    // The gate names both landings it accepts, and the panel is mounted behind it rather than behind
    // `onBrowser` — the bug was exactly that the panel shared the browser's condition.
    expect(shell).toMatch(/landing\(\) === "browser" \|\| landing\(\) === "authorize"/);
    // The panel is mounted behind its own condition, not behind `onBrowser` — sharing that condition was
    // the bug. `[^<]*` skips the comment block the stripper already removed, without letting a *different*
    // element slip between the gate and the panel.
    expect(shell).toMatch(/<Show when=\{onSettings\(\)\}>[^<]*<SettingsPanel/);
  });

  it("keeps the two list panels browser-only", () => {
    // Their endpoints answer 401 on a gate route, so an entry there would be a button that can only fail.
    expect(shell).toMatch(/<Show when=\{onBrowser\(\)\}>\s*<FavoritesPanel/);
    expect(shell).toMatch(/kind === "settings" \? onSettings\(\) : onBrowser\(\)/);
  });
});

describe("download is reachable from every preview", () => {
  it("builds the URL through the shared encoder, with download=1", () => {
    // `apiUrl` rather than a template string: a drive path carries `#`, `%` and Chinese.
    expect(previewApi).toMatch(
      /export function downloadUrl\(path: string\): string \{\s*return apiUrl\("\/api\/stream", \{ path, download: "1" \}\);/,
    );
  });

  it("offers 下载 in the framed overlay's header", () => {
    // A real anchor (keyboard-reachable) with `download`, not a button that would need a fetch-and-blob.
    expect(overlay).toContain("downloadUrl");
    expect(overlay).toMatch(/<a[\s\S]{0,200}?href=\{downloadHref\(\)\}[\s\S]{0,80}?download=""/);
    expect(overlay).toContain("下载");
  });

  it("offers 下载 on the audio bar too, which is an audio file's only preview", () => {
    expect(audioBar).toContain("downloadUrl");
    expect(audioBar).toMatch(/<a[\s\S]{0,200}?href=\{downloadUrl\(props\.path\)\}[\s\S]{0,80}?download=""/);
  });

  it("does not also ask xgplayer for its own save button", () => {
    // The player's download control would save from the CDN URL and lose the file name; the overlay's
    // anchor is the one that keeps it (spec §2 goal 6).
    expect(read(new URL("./components/viewer/playerOptions.ts", import.meta.url))).toMatch(
      /download:\s*false/,
    );
  });
});

describe("logout is reachable when the site has a password", () => {
  it("posts to /api/logout", () => {
    expect(read(new URL("./api/setup.ts", import.meta.url))).toMatch(
      /request<\{ ok: boolean \}>\("\/api\/logout", \{ method: "POST" \}\)/,
    );
  });

  it("shows 退出登录 only where a session exists to end", () => {
    // On a passwordless site there is no session, so the control would be a button that changes nothing.
    expect(shell).toMatch(/<Show when=\{state\.config\(\)\?\.siteAuthRequired\}>/);
    expect(shell).toContain("退出登录");
    expect(shell).toMatch(/await postLogout\(\)/);
  });

  it("leaves the shell even when the call fails", () => {
    // A 502 from a proxy must not strand the visitor inside an authenticated shell they asked to leave.
    expect(shell).toMatch(/finally \{\s*await state\.refreshConfig\(\);\s*navigate\("\/", \{ replace: true \}\);/);
  });
});

describe("the site logo is drawn as an image when it is an address", () => {
  /**
   * The setting is documented as 一个 emoji，或图片地址 in three places (README, the wizard, the panel),
   * and the top bar used to render it as a text node — so a person who followed the docs got a truncated
   * URL painted in the header (final review C2).
   */
  it("routes the value through the address classifier", () => {
    expect(shell).toContain("logoImage");
    expect(shell).toMatch(/src=\{src\(\) \?\? ""\}/);
  });

  it("falls back to the text spelling when the image cannot load", () => {
    // A mistyped address must not leave the browser's broken-image glyph in the bar.
    expect(shell).toMatch(/onError=\{\(\) => setBroken\(true\)\}/);
    expect(shell).toMatch(/<span class=\{styles\.logo\}>\{props\.value\}<\/span>/);
  });
});

describe("the settings panel asks the server rather than guessing", () => {
  /**
   * `reauthRequired` used to exist for two reasons: to show 未连接, and to *avoid* `refreshConfig()` on a
   * credential save, on the theory that a dropped token would flip `setupRequired` and bounce the owner
   * out of the form. The backend keys `setupRequired` on "never configured", so the second reason is
   * false, and a panel that skips the refresh leaves the top bar showing a stale title.
   */
  it("refreshes the config after every save, including one that drops the token", () => {
    expect(panel).toMatch(/if \(wouldDropToken\) \{\s*setReauthRequired\(true\);\s*\}\s*await props\.refreshConfig\(\);/);
  });

  it("keeps the flag for what it is actually for: the banner and the connection row", () => {
    expect(panel).toMatch(/const connected = createMemo\(\(\) => props\.authorized && !reauthRequired\(\)\);/);
    expect(panel).toMatch(/<Show when=\{reauthRequired\(\)\}>/);
  });
});

describe("the heart button has one shape", () => {
  /**
   * M14: an `icon?: boolean` prop selected a labelled variant that no call site ever asked for, so half
   * the stylesheet and one branch of the class expression were unreachable — a branch no test can cover.
   */
  const button = read(new URL("./components/FavoriteButton.tsx", import.meta.url));

  it("takes no shape prop and picks one class", () => {
    expect(button).not.toMatch(/icon\?:/);
    expect(button).toMatch(/class=\{styles\.icon\}/);
    expect(button).not.toContain("props.icon");
  });
});

describe("Escape leaves fullscreen before it closes the preview", () => {
  /**
   * M17. The overlay's keydown listener is capture-phase on `window`, so it runs *before* xgplayer's own
   * `document` listener and calls `stopPropagation()` — the player never gets to exit fullscreen itself.
   * Without this branch, Esc on a fullscreen video tore the whole overlay down: the visitor loses the
   * file they were watching on the way out of a mode they could have left with the same key.
   */
  it("asks the document to leave fullscreen, and only then closes", () => {
    expect(overlay).toMatch(/document\.fullscreenElement/);
    expect(overlay).toMatch(/document\.exitFullscreen/);
    // The Escape arm of the switch, sliced between its own case label and the next one, so the ordering
    // is checked inside the arm rather than somewhere in the file.
    const start = overlay.indexOf('case "Escape":');
    const end = overlay.indexOf('case "ArrowRight"');
    expect(start, "the Escape arm must exist").toBeGreaterThanOrEqual(0);
    expect(end, "the ArrowRight arm must exist").toBeGreaterThan(start);
    const arm = overlay.slice(start, end);
    const guard = arm.indexOf("exitFullscreenIfActive()");
    const close = arm.indexOf("props.onClose()");
    expect(guard, "the fullscreen check must be in the Escape arm").toBeGreaterThanOrEqual(0);
    expect(close, "the close call must be in the Escape arm").toBeGreaterThanOrEqual(0);
    expect(guard, "fullscreen must be exited before the overlay closes").toBeLessThan(close);
  });
});

describe("a redacted saved row does not render as a blank line", () => {
  /**
   * The UI half of the favorites/recent lock probe (spec §10). The server blanks `name` and `path` for a
   * row whose directory is locked; a panel that rendered that verbatim would show an empty row with a
   * button that navigates nowhere.
   */
  const statePanel = read(new URL("./components/StatePanel.tsx", import.meta.url));

  it("draws a locked placeholder instead of the open button", () => {
    expect(statePanel).toMatch(/when=\{!isHiddenRow\(row\.name, row\.path\)\}/);
    expect(statePanel).toContain("HIDDEN_ROW_LABEL");
  });

  it("does not leave the remove button announcing an empty name", () => {
    expect(statePanel).toMatch(/row\.name === "" \? "取消收藏（文件名已加锁隐藏）"/);
  });
});

describe("card thumbnails", () => {
  /**
   * Spec §7.3: 文件卡片按类型给图标/缩略图（图片与视频取 /api/thumb）. The endpoint was complete and
   * tested server-side and nothing called it (final review I2).
   */
  it("asks /api/thumb for an image or video entry", () => {
    expect(card).toContain("thumbUrl");
    expect(card).toMatch(/wantsThumbnail\(props\.item\.kind\)/);
  });

  it("degrades to the emoji icon when the drive has no thumbnail", () => {
    // The endpoint 404s for "no thumbnail", which is normal, not an error to show.
    expect(card).toMatch(/onError=\{\(\) => setThumbFailed\(true\)\}/);
    expect(card).toMatch(/<Show\s+when=\{thumbSrc\(\)\}\s+fallback=\{[\s\S]*?kindIcon\(props\.item\.kind\)/);
  });

  it("passes the entry's path down, since /api/thumb is keyed by path so the lock applies", () => {
    // Spec §6.4 names that as the reason the endpoint takes a path at all.
    expect(list).toMatch(/path=\{childPath\(props\.dir, item\.name\)\}/);
    expect(card).toMatch(/thumbUrl\(props\.path\)/);
  });
});
