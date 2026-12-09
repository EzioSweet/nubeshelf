import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

import { isSixDigits, normalizeCode } from "./lib/totpCode";

/**
 * The shell's wiring, pinned at the source level — the same technique as `index.test.ts`,
 * `copyRules.test.ts` and `styles/layers.test.ts`, because this suite has no DOM.
 *
 * Each assertion here names one line whose absence would silently remove a shipped feature. The class
 * this file exists for, from earlier reviews, is "implemented server-side, unreachable in the UI": a
 * download link, a logout button, a settings entry on the one landing where it was the only way to fix
 * the instance. A dead endpoint is invisible to every other test in the repo, because every other test
 * is about the endpoint.
 *
 * Task 7 moves the whole admin surface behind `/admin`, so the wiring assertions changed with it: the
 * gear panel is gone, the navbar lists are admin-only, and the entry to the settings is a link.
 *
 * Comments are stripped first, so a prose mention of a feature cannot satisfy an assertion about it.
 */
function read(url: URL): string {
  return readFileSync(fileURLToPath(url), "utf8")
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/^\s*\/\/.*$/gm, "");
}

const shell = read(new URL("./App.tsx", import.meta.url));
const authorize = read(new URL("./views/AuthorizeView.tsx", import.meta.url));
const browser = read(new URL("./views/BrowserView.tsx", import.meta.url));
const overlay = read(new URL("./components/viewer/ViewerOverlay.tsx", import.meta.url));
const audioBar = read(new URL("./components/viewer/AudioBar.tsx", import.meta.url));
const card = read(new URL("./components/FileCard.tsx", import.meta.url));
const list = read(new URL("./components/FileList.tsx", import.meta.url));
const previewApi = read(new URL("./api/preview.ts", import.meta.url));
const videoPlayer = read(new URL("./components/viewer/VideoPlayer.tsx", import.meta.url));

/**
 * The code from the last `opener` before the last `call` up to the end of that call.
 *
 * A "the guard is in this effect" assertion cannot be a plain regex over the whole file: the same guard
 * appears in several of them, and a file-wide match would stay green after the one under test lost its
 * own. Slicing from the enclosing opener is what makes each assertion about one block. `lastIndexOf` for
 * both halves, because the name also appears in the import list at the top of the file.
 */
function blockAround(source: string, opener: string, call: string): string {
  const at = source.lastIndexOf(call);
  expect(at, `${call} must be called`).toBeGreaterThanOrEqual(0);
  const start = source.lastIndexOf(opener, at);
  expect(start, `${opener} must open ${call}`).toBeGreaterThanOrEqual(0);
  return source.slice(start, at + call.length);
}

/** The `if` arm that follows `branch` in a view's `body()`, up to the next arm. */
function armAfter(source: string, branch: string, next: string): string {
  const start = source.indexOf(branch);
  expect(start, `${branch} must exist`).toBeGreaterThanOrEqual(0);
  const end = source.indexOf(next, start + branch.length);
  expect(end, `${next} must follow ${branch}`).toBeGreaterThan(start);
  return source.slice(start, end);
}

/** The source between two markers, so an assertion is about one section rather than the whole file. */
function sliceBetween(source: string, from: string, to: string): string {
  const start = source.indexOf(from);
  expect(start, `${from} must exist`).toBeGreaterThanOrEqual(0);
  const end = source.indexOf(to, start + from.length);
  expect(end, `${to} must follow ${from}`).toBeGreaterThan(start);
  return source.slice(start, end);
}

/** Reads a source that this task creates, without failing the whole suite at import time when absent. */
function readOptional(url: URL): string {
  return existsSync(fileURLToPath(url)) ? read(url) : "";
}

describe("the admin surface is routed and reachable", () => {
  /**
   * Spec §6.1: `/admin` and `/admin/recover` are the two admin screens, and the navbar's ⚙ became a
   * link to the first of them. Both halves matter — a route nothing links to is a page nobody finds,
   * and a link to a route that does not exist is a 404 painted by the catch-all file browser.
   */
  it("registers both admin routes", () => {
    // `[\s\S]` rather than `.`: the JSX is formatted with one prop per line, so a same-line pattern would
    // be asserting the formatter's output instead of the wiring.
    expect(shell).toMatch(/<Route[\s\S]{0,40}?path="\/admin"[\s\S]{0,60}?component=\{/);
    expect(shell).toMatch(/<Route[\s\S]{0,40}?path="\/admin\/recover"[\s\S]{0,60}?component=\{/);
    // The recover route is the same page with the recovery door, not a second component: one route table
    // entry each, and `/admin/recover` must not be shadowed by `/admin`.
    expect(shell).toMatch(/<AdminView[\s\S]{0,220}?recover/);
  });

  it("puts the admin entry in the top bar as a link to /admin", () => {
    // `A`, not a button with `onClick={() => navigate(...)}`: this is a place, so it should be
    // middle-clickable, bookmarkable and rendered as an anchor.
    expect(shell).toMatch(/<A[^>]*href="\/admin"[^>]*>\s*管理\s*<\/A>/);
  });

  it("keeps /login as a redirect to /admin rather than a screen", () => {
    // Bookmarks and the README's old copy still say /login. A redirect keeps them working without a
    // second login page — and the guard does not treat /login as a gate route any more.
    expect(shell).toMatch(/<Route\s+path="\/login"\s+component=\{\(\) => <Navigate href="\/admin" \/>\}\s*\/>/);
    expect(shell).not.toContain("LoginView");
  });

  it("no longer mounts the settings panel in the shell", () => {
    // The panel is deleted in Task 8; the mount had to go in Task 7, because `PANELS` drives a
    // settings entry that no longer exists and the shell would not typecheck with it.
    expect(shell).not.toContain("SettingsPanel");
  });
});

describe("the settings page replaces the panel", () => {
  /**
   * Spec §6.2: the settings are a *page* at `/admin`, not a 浮层 off the navbar.
   *
   * The move is not cosmetic. A panel is opened by the shell and closed by the shell, so its form state
   * lives and dies with a click; a page is a place, so it reads `GET /api/settings` when it mounts and
   * has no `open` condition to get wrong. That is why the assertions below pin the mount — a page that
   * only fetched while some `open` prop said so would show an empty form forever.
   */
  const adminView = read(new URL("./views/AdminView.tsx", import.meta.url));
  const settingsPage = readOptional(new URL("./views/AdminSettings.tsx", import.meta.url));
  const settingsStyles = readOptional(new URL("./views/AdminSettings.module.scss", import.meta.url));

  it("mounts AdminSettings on /admin's signed-in branch instead of the placeholder", () => {
    // The seam Task 7 left behind. A placeholder left in place would ship a 管理员设置 card with no
    // controls at all — and the deleted panel's form would be the only copy of that behaviour, gone.
    expect(adminView).toMatch(/<AdminSettings[\s\S]{0,200}?refreshConfig=\{props\.refreshConfig\}/);
    expect(adminView).not.toContain("设置加载中…");
    expect(settingsPage).not.toBe("");
  });

  it("deletes the old settings panel and its stylesheet", () => {
    // Both halves: an orphan `.tsx` would still typecheck (nothing imports it) and keep the component
    // alive as a second, untested settings form; an orphan `.module.scss` is dead CSS in the bundle.
    expect(existsSync(fileURLToPath(new URL("./components/SettingsPanel.tsx", import.meta.url)))).toBe(false);
    expect(existsSync(fileURLToPath(new URL("./components/SettingsPanel.module.scss", import.meta.url)))).toBe(
      false,
    );
  });

  it("ships a module alongside the view, following the app's convention", () => {
    // Every other view pairs `X.tsx` with `X.module.scss`; a view importing a stylesheet that does not
    // exist is a build failure, and this suite has no other way to catch a *deleted* one.
    expect(settingsStyles).toContain(".page");
  });

  it("reads the settings when the page mounts, not when a panel opens", () => {
    // There is no open/close on a page: mount is the only moment it has. A `createEffect` gated on an
    // `open` prop is the shape this replaced, and its absence is what the negative assertion pins.
    expect(settingsPage).toMatch(/onMount\(\(\) => \{\s*void load\(\);\s*\}\);/);
    expect(settingsPage).toMatch(/getSettings\(\)/);
    expect(settingsPage).not.toMatch(/props\.open/);
  });

  it("renames the save action 保存设置, and re-reads the config after every save", () => {
    // `refreshConfig()` is the whole point of the save being more than a PUT: the top bar's title and
    // the landing guard both read `/api/config`, which only the shell owns. Without it a save changes
    // the stored settings and leaves the screen showing the old title — and, for the switch, leaves the
    // router believing the site is still in the state it was loaded in.
    const submit = sliceBetween(settingsPage, "async function submit(", "function toAuthorize(");
    expect(submit).toMatch(/await putSettings\(/);
    const saved = submit.indexOf("await putSettings(");
    const refreshed = submit.indexOf("await props.refreshConfig()");
    expect(refreshed, "submit must call refreshConfig").toBeGreaterThanOrEqual(0);
    expect(refreshed, "refreshConfig must follow the write it reflects").toBeGreaterThan(saved);
    expect(settingsPage).toContain("保存设置");
  });

  it("states what the public switch does, in both positions", () => {
    /**
     * The copy is the feature. `publicAccess` is a one-checkbox switch that hands a stranger the whole
     * drive or takes it away, and the two consequences a reader could not guess are (a) that a directory
     * lock still applies when the site is public, and (b) that favourites, recents and playback progress
     * stay admin-only in *both* positions. Asserting the words 公开访问 exist would pin nothing; these
     * sentences are the two facts an admin is deciding with.
     *
     * Sliced from the section heading to the next one, so the assertions are about the switch's own block
     * rather than about the file. Comments are already stripped by `read`, so the heading found here is
     * the rendered one.
     */
    const section = sliceBetween(settingsPage, "公开访问", "Azure 应用凭据");
    expect(section).toContain("任何人可浏览、预览、播放和下载");
    expect(section).toContain("目录锁仍然有效");
    expect(section).toContain("都需要管理员登录");
    expect(section).toContain("收藏、最近访问和播放进度始终只有管理员可见");
  });

  it("binds the switch to the stored value rather than defaulting it", () => {
    // A checkbox hardcoded to `false` renders a public instance as closed — the one reading an admin
    // must never be given — and a save from it would then submit nothing, so nothing would correct it.
    expect(settingsPage).toMatch(/checked=\{current\(\)\.form\.publicAccess\}/);
    expect(settingsPage).toMatch(/patch\("publicAccess", event\.currentTarget\.checked\)/);
  });
});

describe("the reset flow can be started, confirmed, and cannot pretend to be cancelled", () => {
  /**
   * Spec §5.4's OTP 重置: the current authenticator authorises its own replacement.
   *
   * Two facts make this flow different from the wizard's. The reset record has **no cancel endpoint** —
   * only `DELETE /api/setup` exists, for the wizard's own record — so the UI may offer a way *back* to
   * the start form but must not claim the pending record was cancelled. And a second start while one is
   * live answers `409 enrollment_in_progress`, because replacing the secret would strand the browser
   * holding the first QR. Both are pinned here, because both are exactly the kind of copy a hasty
   * implementation gets wrong.
   */
  const settingsPage = readOptional(new URL("./views/AdminSettings.tsx", import.meta.url));

  it("proves the current authenticator before staging a replacement", () => {
    // `currentCode`, not `code`: the two codes belong to two different secrets, and requiring the current
    // one is what stops a stolen session from installing an authenticator of the attacker's own.
    expect(settingsPage).toMatch(/startOtpReset\(/);
    expect(settingsPage).toContain("当前动态码");
  });

  it("shows the new QR with the shared EnrollmentForm and commits through the shared confirm", () => {
    expect(settingsPage).toMatch(/<EnrollmentForm/);
    expect(settingsPage).toMatch(/confirmAdminEnrollment\(/);
  });

  it("re-reads the config after the new authenticator is confirmed, and says the old sessions die", () => {
    // The confirm bumps the session version, so every other browser's cookie is dead at that moment —
    // and the admin needs to be told, because their other devices will silently answer 401.
    const confirm = sliceBetween(settingsPage, "async function confirmReset(", "function returnToResetStart(");
    const confirmed = confirm.indexOf("await confirmAdminEnrollment(");
    const refreshed = confirm.indexOf("await props.refreshConfig()");
    expect(confirmed).toBeGreaterThanOrEqual(0);
    expect(refreshed, "the reset confirm must refresh the config").toBeGreaterThan(confirmed);
    expect(settingsPage).toContain("其它设备上的管理员会话已失效");
  });

  it("explains the 409 instead of cancelling, since no endpoint can cancel the record", () => {
    // The honest state: something *is* still pending for ~15 minutes. The message says so and names the
    // two ways forward; a bare 409 shown as an error would read like a failure of the start request.
    expect(settingsPage).toMatch(/enrollment_in_progress/);
    expect(settingsPage).toContain("已有一个待完成的重置");
    expect(settingsPage).toContain("15 分钟");
    // And nothing in the page may claim a cancellation happened.
    expect(settingsPage).not.toContain("取消重置");
    expect(settingsPage).not.toContain("已取消");
  });

  it("names the way back without promising the record is gone", () => {
    // A way back exists because a QR screen with no exit is a dead end if the admin changed their mind —
    // but it only returns the *screen* to the start form, and says the record outlives it.
    expect(settingsPage).toContain("返回上一步");
    expect(settingsPage).toContain("待完成的重置记录仍然保留");
  });

  it("does not nest the enrollment form inside the settings form", () => {
    /**
     * `EnrollmentForm` renders a `<form>` of its own, so a reset section inside the settings `<form>` would
     * be a nested form — which the HTML parser silently un-nests by dropping the inner opening tag. 确认并
     * 完成绑定 would then submit the *settings* form: a QR confirm that instead PUTs the page's fields, and
     * a pending authenticator that never gets committed.
     *
     * No DOM here, so the invariant is counted rather than parsed: open tags minus close tags is one form
     * per rendered branch, and the reset section starts after the settings form has been closed.
     */
    const opens = (settingsPage.match(/<form[\s>]/g) ?? []).length;
    const closes = (settingsPage.match(/<\/form>/g) ?? []).length;
    expect(opens, "the page must render its own forms in matched pairs").toBe(closes);
    // The settings form must close before 管理员安全 opens, so the reset's form cannot be its child.
    const settingsClose = settingsPage.indexOf("</form>");
    const security = settingsPage.indexOf("重置认证器");
    expect(settingsClose).toBeGreaterThanOrEqual(0);
    expect(security).toBeGreaterThan(settingsClose);
  });
});

describe("a failed confirm keeps the QR unless the record is genuinely gone", () => {
  /**
   * The defect this suite exists for: `AdminSettings.confirmReset` cleared `resetEnrollment` when
   * `reason.code === "unauthorized"` — and `unauthorized` is exactly what the backend answers for a
   * *wrong* code (`ApiError::unauthorized("动态码错误")`, `src/web/api.rs`). One mistyped digit in the
   * most error-prone field on the page therefore unmounted the QR, and this page has no way to show it
   * again (`GET /api/admin/enrollment` is deliberately not called from it). The admin was left with
   * 动态码错误, no QR, and a `409` on every retry until the ~15-minute record expired.
   *
   * The rule now lives in `keepsQrOnFailure` (`api/admin.ts`), table-tested in `admin.test.ts` — wrong or
   * replayed code keeps the QR, an expired record drops it, an unknown code keeps it. These assertions are
   * about the *wiring*, because the bug was an error-code branch and no behavioural test in this
   * DOM-less suite could see it: an inline `|| reason.code === "unauthorized"` reads perfectly.
   *
   * `AdminLogin` carried the identical arm for migration and recovery, where the asymmetry is even
   * sharper — a recovery token is one-time, so a lost QR is not recoverable by retrying the proof.
   */
  const cases = [
    ["AdminSettings", "./views/AdminSettings.tsx"],
    ["AdminLogin", "./views/AdminLogin.tsx"],
  ] as const;

  for (const [name, path] of cases) {
    it(`${name} asks the predicate instead of comparing the code inline`, () => {
      const view = read(new URL(path, import.meta.url));
      expect(view).toContain("keepsQrOnFailure(");
      // Negated: the predicate answers "keep", the arm clears the QR. The polarity is half the rule — a
      // dropped `!` would invert it while still calling the predicate.
      expect(view).toContain("!keepsQrOnFailure(");
      // Comments are stripped by `read`, so this is the code, not the prose explaining the codes.
      expect(view).not.toContain('"unauthorized"');
    });
  }

  it("keeps the two pages on one rule rather than two copies of it", () => {
    // Both import it from `api/admin.ts` — the module that already documents these codes — so neither can
    // grow a private version of the decision.
    const adminApi = read(new URL("./api/admin.ts", import.meta.url));
    expect(adminApi).toMatch(/export function keepsQrOnFailure\(/);
    for (const [, path] of cases) {
      const view = read(new URL(path, import.meta.url));
      expect(view).toContain("keepsQrOnFailure,");
    }
  });
});

describe("the panel shell grew no settings-only shape", () => {
  /**
   * `PanelShell`'s `wide` prop and `StatePanel.module.scss`'s `.wide` / `.formBody` existed for one
   * caller: the settings panel. With that panel gone there is no caller left, and a dead prop is worse
   * than dead code — it is a branch (`props.wide ? … : …`) that no test can reach and that the next
   * panel author would copy.
   */
  const shellSource = read(new URL("./components/StatePanel.tsx", import.meta.url));
  const shellStyles = readFileSync(
    fileURLToPath(new URL("./components/StatePanel.module.scss", import.meta.url)),
    "utf8",
  );

  it("drops the wide prop and its class expression from PanelShell", () => {
    expect(shellSource).not.toContain("wide");
    expect(shellSource).toMatch(/class=\{styles\.panel\}/);
  });

  it("drops the settings-only classes from the stylesheet", () => {
    expect(shellStyles).not.toMatch(/^\.wide\s*\{/m);
    expect(shellStyles).not.toMatch(/^\.formBody\s*\{/m);
  });
});

describe("the visitor-facing lists are admin-only", () => {
  /**
   * Spec §5.4: `/api/favorites`, `/api/recent` and the progress write all require an admin session.
   * On a public instance an anonymous visitor can browse, so the previous condition (a site password
   * being configured) is now simply "is an admin" — an entry shown to anyone else is a button whose
   * every click answers 401.
   */
  it("shows the 收藏 / 最近访问 entries only to the admin", () => {
    expect(shell).toMatch(
      /<Show when=\{state\.adminAuthenticated\(\) && onBrowser\(\)\}>[\s\S]{0,400}?<For each=\{PANELS\}/,
    );
  });

  it("shows 退出登录 only to the admin", () => {
    // There is no anonymous session to end on a public instance, so the button would change nothing.
    expect(shell).toMatch(/<Show when=\{state\.adminAuthenticated\(\)\}>[\s\S]{0,200}?退出登录/);
    expect(shell).toMatch(/await postLogout\(\)/);
  });

  it("leaves the shell even when the logout call fails", () => {
    // A 502 from a proxy must not strand the visitor inside an authenticated shell they asked to leave.
    expect(shell).toMatch(/finally \{\s*await state\.refreshConfig\(\);\s*navigate\("\/", \{ replace: true \}\);/);
  });

  it("feeds the guard the admin flag, not a site-password session", () => {
    // The whole landing decision is these two values (spec §6.1). `/api/me` reports
    // `adminAuthenticated`; passing the old `authenticated` name here is how a private instance would
    // render the browser to a stranger.
    expect(shell).toMatch(/resolveLanding\(cfg, state\.adminAuthenticated\(\)\)/);
    expect(shell).toMatch(/setAdminAuthenticated\(me\.adminAuthenticated\)/);
  });
});

describe("the authorize page is the admin's, and says so to everyone else", () => {
  /**
   * Spec §6.1: `/api/auth/start` requires an admin session. A public visitor who reached `/authorize`
   * — an unauthorised instance is `authorized: false` for everybody — must not be offered a button
   * that can only answer 401. What they get instead is the fact and a way to become the admin.
   */
  it("offers 登录 Microsoft only to the admin", () => {
    // `<Show when={props.adminAuthenticated} fallback={…}>`: the button is the *when* branch, and the
    // fallback is the public visitor's explanation. A gate that moved the other way round would show the
    // button to the one audience that cannot use it.
    expect(authorize).toMatch(/<Show\s+when=\{props\.adminAuthenticated\}/);
    expect(authorize).toContain("登录 Microsoft");
  });

  it("tells a public visitor the admin has not connected OneDrive yet", () => {
    expect(authorize).toContain("管理员尚未连接 OneDrive");
  });

  it("sends a public visitor to /admin rather than to a settings page they cannot use", () => {
    expect(authorize).toMatch(/<A[^>]*href="\/admin"/);
    // `/setup` is closed once a client id exists (`POST /api/setup` answers 403), so the old
    // 返回设置 link was a dead end for exactly the state this page describes.
    expect(authorize).not.toContain('href="/setup"');
  });
});

describe("the browser's 401 explains the switch instead of asking for a password", () => {
  it("names public access as the thing the admin turned off", () => {
    // `publicAccess: false` makes every anonymous read answer 401 `unauthorized` (spec §5.4), so this
    // state is a normal configuration rather than an expired session.
    expect(browser).toContain("站点已关闭公开访问，请让管理员登录");
    expect(browser).toMatch(/<A[^>]*href="\/admin"/);
  });

  it("no longer offers a login screen, because there is no site password to type", () => {
    // The old copy said 站点登录已过期，重新输入口令即可继续 with a 前往登录 link. Both are wrong now: the
    // 401 is the switch, and `/login` is only a redirect.
    expect(browser).not.toContain("前往登录");
    expect(browser).not.toContain("站点登录已过期");
    expect(browser).not.toContain('href="/login"');
    // 口令 still appears for a *locked directory*, which is a password the product keeps.
    expect(browser).toContain("此目录已加锁");
  });
});

describe("an unauthorised instance sends a public visitor to the admin, not to a retry", () => {
  /**
   * Spec §6.1 rule 4: 未授权时管理员 → `/authorize`；公开访客 → 只读说明/浏览器空态. The landing matrix
   * sends a public visitor to the *browser* on an unauthorised instance, so `AuthorizeView`'s
   * 管理员尚未连接 OneDrive paragraph is only reachable by typing `/authorize`. What they actually see is
   * the browser's failure arm — and the generic one offered 可以重试, advice that cannot restore a missing
   * OAuth token. `unconfigured` (503) is `graph_error`'s own arm for "no OneDrive authorization has been
   * stored yet" (`GraphError::NotConfigured`), and it is a code of its own precisely so that every
   * retryable 5xx (`upstream`) stays in the generic arm.
   */
  it("names the missing OneDrive authorization rather than a retryable failure", () => {
    expect(browser).toMatch(/state\.failure === "unconfigured"/);
    expect(browser).toMatch(/<A[^>]*href="\/admin"/);
  });

  it("tells the visitor a retry cannot fix it", () => {
    // The whole point of the branch: 重试 is the wrong advice for a token that no browser gesture grants.
    const arm = armAfter(browser, 'if (state.failure === "unconfigured")', 'if (state.failure === "generic")');
    expect(arm).not.toContain("可以重试");
    expect(arm).not.toContain("重试");
    expect(arm).toContain("管理员");
  });

  it("keeps 重试 for the failures a retry really can fix", () => {
    // The other direction of the same rule: a timeout or a 502 from Graph is worth a retry, and removing
    // the button from every failure would be an over-correction.
    const arm = armAfter(browser, 'if (state.failure === "generic")', "此目录已加锁");
    expect(arm).toContain("可以重试");
    expect(arm).toContain("重试");
  });

  it("does not overlay a preview on a page that has no token to stream from", () => {
    // `previewToShow` refuses to paint an overlay while the body is explaining a gate state; a missing
    // OneDrive authorization is one of them, or the overlay would cover the only copy that says so.
    const guard = armAfter(browser, "const previewToShow = createMemo", "return path;");
    expect(guard).toContain('state.failure === "unconfigured"');
  });
});

describe("the private writes are the admin's, even inside a preview", () => {
  /**
   * Spec §5.4: `/api/favorites`, `/api/recent` and `PUT /api/progress` all require an admin session, and
   * a public instance is browsable by anyone. The navbar already hides the two list entries from a
   * public visitor; the preview is the other half of the same rule, and the one that regressed when the
   * backend made those writes admin-only. Without these guards a stranger gets:
   *
   * - a heart that says 收藏状态读取中 forever, because `ensureLoaded` can never fill the list and
   *   `FavoriteButton` refuses to guess — a control claiming to be loading that can never load;
   * - one 401 per preview (`POST /api/recent`) and one every ten seconds of playback
   *   (`PUT /api/progress`), each with a `console.warn` attached.
   */
  it("hands the overlay the admin flag from the browser view", () => {
    expect(browser).toMatch(/<ViewerOverlay[\s\S]{0,300}?adminAuthenticated=\{props\.adminAuthenticated\}/);
  });

  it("renders the heart only for the admin", () => {
    // `<Show when={props.adminAuthenticated}>` around the button rather than a disabled one: a control a
    // visitor can never use is the same class of lie as the permanently-loading glyph.
    expect(overlay).toMatch(
      /<Show when=\{props\.adminAuthenticated\}>[\s\S]{0,200}?<FavoriteButton snapshot=\{favoriteTarget\(\)\} \/>/,
    );
  });

  it("does not fetch the favourites list for a public visitor", () => {
    expect(blockAround(overlay, "createEffect(", "favorites.ensureLoaded")).toMatch(/if \(!props\.adminAuthenticated\) \{\s*return;\s*\}/);
  });

  it("does not record the visit for a public visitor", () => {
    expect(blockAround(overlay, "createEffect(", "touchRecent")).toMatch(/if \(!props\.adminAuthenticated\) \{\s*return;\s*\}/);
  });

  it("forwards the flag to both players", () => {
    expect(overlay).toMatch(/<DeferredVideoPlayer[\s\S]{0,400}?adminAuthenticated=\{props\.adminAuthenticated\}/);
    expect(overlay).toMatch(/<AudioBar[\s\S]{0,400}?adminAuthenticated=\{props\.adminAuthenticated\}/);
  });

  it("never reports playback progress the server would refuse", () => {
    // Every ten-second tick, every pause and every teardown goes through these two functions, so the
    // guard has to be in both of them rather than at one call site.
    for (const [name, player] of [
      ["VideoPlayer", videoPlayer],
      ["AudioBar", audioBar],
    ] as const) {
      const tick = player.slice(player.indexOf("function report("), player.indexOf("function reportFinished("));
      const finished = player.slice(player.indexOf("function reportFinished("));
      expect(tick, `${name}'s report must skip a non-admin`).toMatch(
        /if \(!props\.adminAuthenticated\) \{\s*return;\s*\}/,
      );
      expect(finished, `${name}'s completion report must skip a non-admin`).toMatch(
        /if \(!props\.adminAuthenticated\) \{\s*return;\s*\}/,
      );
    }
  });

  it("hides the audio bar's heart, which is the same control", () => {
    // The bar *is* an audio file's preview, and the heart is drawn from the `snapshot` prop it is given.
    expect(overlay).toMatch(/snapshot=\{props\.adminAuthenticated \? favoriteTarget\(\) : null\}/);
  });
});

describe("the login door uses the wizard's six-digit rule", () => {
  const login = read(new URL("./views/AdminLogin.tsx", import.meta.url));

  it("normalises with the shared convert-then-filter, not a bare digit strip", () => {
    // A Chinese IME produces full-width digits (`１２３４５６`), and `normalizeCode` converts the block
    // *before* filtering. The inline `replace(/[^0-9]/g, "")` this page used dropped them, leaving the
    // field empty — so the admin was told 请输入 6 位动态码 with no hint why. That is the exact case the
    // shared module exists for, failing at the door an admin uses every seven days while working in the
    // wizard that shares the rule.
    expect(login).toMatch(/onInput=\{\(event\) => setCode\(normalizeCode\(event\.currentTarget\.value\)\)\}/);
    expect(login).not.toMatch(/\[\^0-9\]/);
  });

  it("gates the submit on the same predicate the wizard does", () => {
    expect(login).toMatch(/if \(!isSixDigits\(code\(\)\)\) \{/);
    expect(login).not.toMatch(/\^\[0-9\]\{6\}\$/);
  });

  it("accepts what a Chinese IME actually types, once the shared rule has run", () => {
    // The two halves of the same claim, checked against the functions rather than the source: the shared
    // normaliser turns full-width digits into ASCII ones, and the shared predicate then lets them through.
    // The inline rule this page used had neither property — it dropped the glyphs instead of converting.
    expect(isSixDigits(normalizeCode("１２３４５６"))).toBe(true);
    expect(isSixDigits("１２３４５６")).toBe(false);
    expect(normalizeCode("１２３４５６")).toBe("123456");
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

describe("logout is reachable from the admin shell", () => {
  it("posts to /api/logout", () => {
    expect(read(new URL("./api/setup.ts", import.meta.url))).toMatch(
      /request<\{ ok: boolean \}>\("\/api\/logout", \{ method: "POST" \}\)/,
    );
  });
});

describe("the site logo is drawn as an image when it is an address", () => {
  /**
   * The setting is documented as 一个 emoji，或图片地址 in three places (README, the wizard, the panel),
   * and the top bar used to render it as a text node — so a person who followed the docs got a truncated
   * URL painted in the header.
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

describe("the heart button has one shape", () => {
  /**
   * An `icon?: boolean` prop selected a labelled variant that no call site ever asked for, so half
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
   * The overlay's keydown listener is capture-phase on `window`, so it runs *before* xgplayer's own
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
   * tested server-side and nothing called it.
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
