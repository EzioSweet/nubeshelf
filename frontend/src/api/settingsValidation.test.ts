import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  buildSettingsPayload,
  credentialChanges,
  getSettings,
  isBlank,
  isKnownMode,
  putSettings,
  settingsFormFromView,
  SETTINGS_FIELDS,
  type SettingsForm,
  type SettingsView,
} from "./settings";
import type { StreamMode } from "../types";

/**
 * The rules that decide what a settings save sends, and therefore what it changes.
 *
 * Every one of these exists because of how `PUT /api/settings` reads a body (`src/web/api.rs`): seven of
 * the eight fields are `Option<String>`, and for the ones that matter an *absent or empty* value means
 * "keep what is stored" (`keep_if_empty`). The eighth, `publicAccess`, is an `Option<bool>` — absence
 * still means keep, but `false` is a real value there, so the switch is diffed rather than filtered.
 *
 * There is no site password in any of this any more (spec §5.4): access is the `publicAccess` switch, and
 * `SettingsBody` has no password key. The wizard reads the same two secret rules the same way, so both
 * forms agree where it matters.
 *
 * The fixtures below describe a *closed* instance — `publicAccess: false` everywhere — so "the form as it
 * opens" and "the stored view" agree, and an empty payload really is empty (`buildSettingsPayload(
 * blankForm(), stored())`). `true` is used only where the test is about the switch flipping.
 */

/** A form filled with nothing but blanks — the state a save must turn into an empty body. */
function blankForm(overrides: Partial<SettingsForm> = {}): SettingsForm {
  return {
    siteTitle: "",
    siteLogo: "",
    publicAccess: false,
    streamMode: "",
    tenant: "",
    clientId: "",
    clientSecret: "",
    redirectUri: "",
    ...overrides,
  };
}

/** A stored view as `GET /api/settings` answers it: configured, secret held but never echoed. */
function stored(overrides: Partial<SettingsView> = {}): SettingsView {
  return {
    siteTitle: "我的网盘",
    siteLogo: "",
    publicAccess: false,
    streamMode: "redirect",
    tenant: "organizations",
    clientId: "client-id",
    hasClientSecret: true,
    redirectUri: "",
    ...overrides,
  };
}

/** The form as the page opens it for that view, with the owner's edits on top. */
function edited(view: SettingsView, overrides: Partial<SettingsForm> = {}): SettingsForm {
  return { ...settingsFormFromView(view), ...overrides };
}

describe("isKnownMode", () => {
  it("accepts exactly the two the backend's StreamMode::parse accepts", () => {
    expect(isKnownMode("redirect")).toBe(true);
    expect(isKnownMode("proxy")).toBe(true);
    expect(isKnownMode("")).toBe(false);
    expect(isKnownMode("Proxy")).toBe(false);
    expect(isKnownMode("redirect ")).toBe(false);
  });
});

describe("the wire shape", () => {
  it("names the eight fields GET /api/settings serialises", () => {
    // The backend's `SettingsView` (src/web/api.rs) is camelCased by serde and carries exactly these
    // eight. A rename on either side would otherwise show up as a silently blank field on the page — and
    // an extra key here (`siteAuthRequired`, say) is a field the backend never sends.
    const view: SettingsView = stored();
    expect(Object.keys(view).sort()).toEqual([
      "clientId",
      "hasClientSecret",
      "publicAccess",
      "redirectUri",
      "siteLogo",
      "siteTitle",
      "streamMode",
      "tenant",
    ]);
  });

  it("names exactly the eight fields PUT /api/settings accepts", () => {
    // `SettingsBody` in src/web/api.rs declares exactly these eight keys: seven `Option<String>` and
    // `public_access: Option<bool>`. `sitePassword` is gone from the body, so a payload that still sent
    // it would be silently ignored and the owner would believe the site is protected.
    expect([...SETTINGS_FIELDS].sort()).toEqual([
      "clientId",
      "clientSecret",
      "publicAccess",
      "redirectUri",
      "siteLogo",
      "siteTitle",
      "streamMode",
      "tenant",
    ]);
  });
});

describe("isBlank", () => {
  it("calls the empty string blank", () => {
    expect(isBlank("")).toBe(true);
  });

  it("calls whitespace blank, because the backend would store it as a real secret", () => {
    // `keep_if_empty` filters on `is_empty()`, not on `trim()`: a submitted "   " would be *stored* as
    // the client secret and the drive would then fail to authorize. Treating whitespace as blank here
    // is what keeps such a value from ever going on the wire.
    expect(isBlank(" ")).toBe(true);
    expect(isBlank("\t\n  \r")).toBe(true);
  });

  it("does not call a value blank just because it is padded", () => {
    // " pw " is not blank; its spaces are part of the secret and are preserved by the payload.
    expect(isBlank(" pw ")).toBe(false);
  });
});

describe("buildSettingsPayload", () => {
  it("omits every blank field rather than sending an empty string", () => {
    // The whole point: `clientSecret: ""` would be a no-op the owner reads as "the secret is cleared".
    expect(buildSettingsPayload(blankForm(), stored())).toEqual({});
  });

  it("omits whitespace-only fields and keeps the padding that belongs to a value", () => {
    const payload = buildSettingsPayload(
      blankForm({ clientSecret: "   ", siteTitle: " 相册 " }),
      stored(),
    );
    // The title is free text the backend stores verbatim, so it is submitted as typed — spaces and all.
    expect(payload).toEqual({ siteTitle: " 相册 " });
  });

  it("never submits a blank clientSecret, whatever else the form holds", () => {
    // The field is always blank on load (the secret is not on the wire), so this *is* the ordinary
    // "edit the title and save" path. Sending "" here would be a needless write.
    const payload = buildSettingsPayload(blankForm({ siteTitle: "相册", clientSecret: "  " }), stored());
    expect("clientSecret" in payload).toBe(false);
    expect(payload.siteTitle).toBe("相册");
  });

  it("submits a typed clientSecret verbatim, spaces included", () => {
    // A secret is opaque bytes; trimming it would store something Microsoft would not accept.
    expect(buildSettingsPayload(blankForm({ clientSecret: " s3cret " }), stored()).clientSecret).toBe(
      " s3cret ",
    );
  });

  it("trims the identifiers the backend compares, and leaves the opaque text alone", () => {
    // `setupPayloadFromForm` trims the same three fields for the same reason: a tenant, a client id
    // and a callback address are compared or parsed, so surrounding space is noise. A title and a logo
    // are not, so trimming them would change what is stored.
    const payload = buildSettingsPayload(
      blankForm({
        tenant: " contoso.onmicrosoft.com ",
        clientId: " cid ",
        redirectUri: " https://x/api/auth/callback ",
        siteLogo: " 🗂️ ",
      }),
      stored(),
    );
    expect(payload).toEqual({
      tenant: "contoso.onmicrosoft.com",
      clientId: "cid",
      redirectUri: "https://x/api/auth/callback",
      siteLogo: " 🗂️ ",
    });
  });

  it("omits a blank streamMode, which the backend reads as keep", () => {
    expect(buildSettingsPayload(blankForm({ streamMode: "" }), stored())).toEqual({});
  });

  it("omits a whitespace-only title rather than storing a space as the site's name", () => {
    // `site_title` is taken literally by the backend, so " " would become the title and the top bar would
    // render blank. A title of nothing is a keep, not a rename to a space.
    expect(buildSettingsPayload(blankForm({ siteTitle: "   " }), stored())).toEqual({});
  });

  it("cannot be used to go back from an explicit callback to the derived one", () => {
    // A limitation, pinned so it is not mistaken for a bug: `redirect_uri` is one of the two fields where
    // the backend reads "" as a real value ("derive from the request"), but a blank field is omitted here,
    // so once an explicit address is stored the page can only replace it, not clear it. The owner types
    // the derived address instead — the same bytes Microsoft is sent.
    const view = stored({ redirectUri: "https://old.example/api/auth/callback" });
    expect(buildSettingsPayload(edited(view, { redirectUri: "" }), view)).not.toHaveProperty("redirectUri");
  });

  it("submits the two modes the backend parses", () => {
    // `stored()` is "redirect", so proxy is the only one of the two that is a change here.
    const modes: Array<[StreamMode, StreamMode]> = [
      ["redirect", "proxy"],
      ["proxy", "redirect"],
    ];
    for (const [was, now] of modes) {
      expect(buildSettingsPayload(blankForm({ streamMode: now }), stored({ streamMode: was })).streamMode).toBe(now);
    }
  });

  it("refuses a streamMode outside that pair", () => {
    // `StreamMode::parse` answers 400 for anything else. The page's select cannot produce one, but a
    // payload built from a stale or hand-written form must not discover that by being logged out.
    expect(() => buildSettingsPayload(blankForm({ streamMode: "transcode" }), stored())).toThrow(/streamMode/);
    expect(() => buildSettingsPayload(blankForm({ streamMode: "Redirect" }), stored())).toThrow(/streamMode/);
  });

  it("carries every field it is given, so the eight names cannot drift from the backend's body", () => {
    const payload = buildSettingsPayload(
      {
        siteTitle: "t",
        siteLogo: "🗂️",
        publicAccess: true,
        streamMode: "proxy",
        tenant: "consumers",
        clientId: "cid",
        clientSecret: "sec",
        redirectUri: "https://x/api/auth/callback",
      },
      stored(),
    );
    expect(Object.keys(payload).sort()).toEqual([...SETTINGS_FIELDS].sort());
  });
});

describe("buildSettingsPayload: the public-access switch", () => {
  /**
   * The switch is the one field that is not a string, so it cannot be diffed with `isBlank`/`trim`.
   *
   * `POST /api/setup` stages `public_access = true`, and `SettingsBody.public_access` is
   * `Option<bool>` — absent means keep, and `false` is a real value there rather than "keep". So the
   * rule is the same one every other field follows (send it exactly when it differs from what is
   * stored), applied to a boolean: `true → false` must reach the server or the site stays open, and
   * `false → true` must reach it or an admin who closed the site can never reopen it. A field that
   * still holds its stored value stays off the wire, so an ordinary title-only save cannot flip the
   * switch by accident.
   */
  it("sends publicAccess: false when the owner closes the site", () => {
    // The direction that matters most: dropping this write leaves the drive readable by anyone while
    // the admin believes it is closed.
    const view = stored({ publicAccess: true });
    const payload = buildSettingsPayload(settingsFormFromView(view), view);
    expect(payload).toEqual({});
    expect(buildSettingsPayload(edited(view, { publicAccess: false }), view)).toEqual({ publicAccess: false });
  });

  it("sends publicAccess: true when the owner re-opens the site", () => {
    // The other direction, and not a no-op: without it, a closed instance could never be opened again
    // short of re-initialising.
    const view = stored({ publicAccess: false });
    expect(buildSettingsPayload(edited(view, { publicAccess: true }), view)).toEqual({ publicAccess: true });
  });

  it("omits publicAccess while it still holds the stored value", () => {
    // Both stored states: an unchanged `false` is not a write (it would be a pointless body key), and an
    // unchanged `true` must not be re-asserted on every title edit.
    const closed = stored({ publicAccess: false });
    const open = stored({ publicAccess: true });
    expect(buildSettingsPayload(edited(closed, { siteTitle: "新标题" }), closed)).toEqual({ siteTitle: "新标题" });
    expect(buildSettingsPayload(edited(open, { siteTitle: "新标题" }), open)).toEqual({ siteTitle: "新标题" });
    expect("publicAccess" in buildSettingsPayload(settingsFormFromView(open), open)).toBe(false);
  });

  it("does not let a stale closed form re-open a site it never saw", () => {
    // The safe direction of the same rule: a payload built from the stored view can never invent a flip,
    // whatever else was edited.
    const view = stored({ publicAccess: true });
    const payload = buildSettingsPayload(edited(view, { siteTitle: "相册" }), view);
    expect("publicAccess" in payload).toBe(false);
  });
});

describe("buildSettingsPayload: an unchanged field is not a write", () => {
  /**
   * The rule that keeps the page alive on an `http` instance.
   *
   * The page prefills six of its seven string fields from `GET /api/settings`, and `PUT /api/settings`
   * *validates* what it is sent — including `redirectUri`, which must be `https`
   * (`validate_redirect_uri` in `src/web/api.rs`). `POST /api/setup` has no such check, and the README
   * tells a local trial to register `http://127.0.0.1:8080/api/auth/callback`. So an instance can
   * legitimately hold a callback that the settings endpoint would refuse, and a page that re-submits
   * what it was handed answers 400 for a save of the *site title*: nothing on the form can be saved,
   * ever, because the untouched field fails first. Blanking it does not help — a blank is omitted, so
   * the stored value survives and the next save fails identically.
   *
   * The general rule that fixes it: a field whose value equals the stored one is a no-op write, so it
   * does not go on the wire. That is true for every field the page can prefill, and it makes the
   * payload agree with `credentialChanges` by construction instead of by a test.
   */
  it("submits none of the six prefilled fields when only the title was edited", () => {
    const view = stored({ redirectUri: "https://x/api/auth/callback" });
    const payload = buildSettingsPayload(edited(view, { siteTitle: "新标题" }), view);
    expect(payload).toEqual({ siteTitle: "新标题" });
  });

  it("does not submit a prefilled callback the owner never touched, even an http one", () => {
    // The exact README local-trial state: an http callback stored by the wizard, which the settings
    // endpoint would reject if it were sent. A title-only save must not send it.
    const view = stored({ redirectUri: "http://127.0.0.1:8080/api/auth/callback" });
    const payload = buildSettingsPayload(edited(view, { siteTitle: "新标题" }), view);
    expect("redirectUri" in payload).toBe(false);
    expect(payload.siteTitle).toBe("新标题");
  });

  it("still submits a callback that was rewritten, http included", () => {
    // Omitting an *unchanged* value is not the same as refusing to change one: the backend still gets
    // the new address and still answers 400 for a non-https one, which is the correct outcome.
    const view = stored({ redirectUri: "https://old.example/api/auth/callback" });
    const payload = buildSettingsPayload(
      edited(view, { redirectUri: "http://127.0.0.1:8080/api/auth/callback" }),
      view,
    );
    expect(payload.redirectUri).toBe("http://127.0.0.1:8080/api/auth/callback");
  });

  it("omits every prefilled field that still holds its stored value, one by one", () => {
    const view = stored({
      siteTitle: "我的网盘",
      siteLogo: "🗂️",
      publicAccess: true,
      streamMode: "proxy",
      tenant: "consumers",
      clientId: "cid",
      redirectUri: "https://x/api/auth/callback",
    });
    // The form as it opens: nothing edited. A save here writes nothing at all.
    expect(buildSettingsPayload(settingsFormFromView(view), view)).toEqual({});
    // Whitespace the payload would trim away is still the same value.
    expect(
      buildSettingsPayload(edited(view, { clientId: "  cid  ", redirectUri: " https://x/api/auth/callback " }), view),
    ).toEqual({});
  });

  it("submits only the fields that actually moved", () => {
    const view = stored({ tenant: "consumers", clientId: "cid", redirectUri: "https://x/cb" });
    const payload = buildSettingsPayload(
      edited(view, { tenant: "organizations", redirectUri: "https://y/cb" }),
      view,
    );
    expect(payload).toEqual({ tenant: "organizations", redirectUri: "https://y/cb" });
  });

  it("cannot compare the stored clientSecret, so a typed one is always submitted", () => {
    // `hasClientSecret` is the only trace of the stored secret, so "unchanged" is unknowable. Submitting
    // a typed value is the safe side: writing the same secret twice is a no-op, while dropping one would
    // be a logout.
    const view = stored();
    expect(buildSettingsPayload(edited(view, { clientSecret: "s" }), view)).toEqual({ clientSecret: "s" });
  });

  it("treats a blank title as keep, not as a rename to nothing", () => {
    // The one place where "" would be a real value (`site_title` is written literally), and the page
    // still omits it — so the unchanged rule cannot be mistaken for "send whatever differs from stored".
    const view = stored({ siteTitle: "我的网盘" });
    expect(buildSettingsPayload(edited(view, { siteTitle: "" }), view)).toEqual({});
  });
});

describe("settingsFormFromView", () => {
  it("prefills the fields the server reports, and never the client secret", () => {
    const form = settingsFormFromView(stored({ siteLogo: "🗂️", redirectUri: "https://x/api/auth/callback" }));
    expect(form).toEqual({
      siteTitle: "我的网盘",
      siteLogo: "🗂️",
      publicAccess: false,
      streamMode: "redirect",
      tenant: "organizations",
      clientId: "client-id",
      clientSecret: "",
      redirectUri: "https://x/api/auth/callback",
    });
  });

  it("carries the stored switch, rather than assuming the site is closed", () => {
    // A form initialised to `false` regardless of the view would render a closed site as closed *and*
    // submit nothing — but it would show a public instance as closed, which is the one reading an admin
    // must never be given.
    expect(settingsFormFromView(stored({ publicAccess: true })).publicAccess).toBe(true);
    expect(settingsFormFromView(stored({ publicAccess: false })).publicAccess).toBe(false);
  });

  it("leaves the secret blank even when one is stored, because it is not on the wire", () => {
    expect(stored().hasClientSecret).toBe(true);
    expect(settingsFormFromView(stored()).clientSecret).toBe("");
  });

  it("leaves the callback blank when nothing is stored, rather than inventing one to submit", () => {
    // The wizard *does* fill the derived address in, because there the user has to copy it into Azure.
    // Here it would be a lie with consequences: submitting it would turn "derive from the request"
    // into a stored value, which the backend counts as a credential change — and a save would then
    // drop the refresh token for a field nobody touched. The page shows the derived address as a
    // hint instead; `defaultRedirectUri` (api/setup.ts) is what it renders.
    const form = settingsFormFromView(stored({ redirectUri: "" }));
    expect(form.redirectUri).toBe("");
  });

  it("keeps a stored callback, so the field shows the address Microsoft is actually sent", () => {
    expect(settingsFormFromView(stored({ redirectUri: "https://x/api/auth/callback" })).redirectUri).toBe(
      "https://x/api/auth/callback",
    );
  });
});

describe("credentialChanges", () => {
  it("names nothing when the form still matches what is stored", () => {
    // The ordinary case: the page prefilled these four and the owner only edited the title.
    expect(credentialChanges(settingsFormFromView(stored()), stored())).toEqual([]);
  });

  it("names nothing when the secret field was left blank, since blank means keep", () => {
    expect(credentialChanges(blankForm({ clientId: "client-id", tenant: "organizations" }), stored())).toEqual([]);
  });

  it("names the field a save would actually change", () => {
    const form = { ...settingsFormFromView(stored()), tenant: "consumers" };
    expect(credentialChanges(form, stored())).toEqual(["tenant"]);
  });

  it("names a new secret even though the old one is invisible", () => {
    // `hasClientSecret` is the only trace of the stored secret, so any typed value is a change.
    const form = { ...settingsFormFromView(stored()), clientSecret: "new" };
    expect(credentialChanges(form, stored())).toEqual(["clientSecret"]);
  });

  it("names a callback that was rewritten, and stays quiet about one left blank", () => {
    const view = stored({ redirectUri: "https://old.example/api/auth/callback" });
    expect(credentialChanges({ ...settingsFormFromView(view), redirectUri: "https://new.example/cb" }, view)).toEqual(
      ["redirectUri"],
    );
    // Blank is omitted from the payload, so the stored address survives: no change, no re-auth.
    expect(credentialChanges({ ...settingsFormFromView(view), redirectUri: "" }, view)).toEqual([]);
  });

  it("names every field that moved, in the order the backend compares them", () => {
    const view = stored();
    const form: SettingsForm = {
      ...settingsFormFromView(view),
      tenant: "consumers",
      clientId: "other",
      clientSecret: "new",
      redirectUri: "https://new.example/api/auth/callback",
    };
    expect(credentialChanges(form, view)).toEqual(["tenant", "clientId", "clientSecret", "redirectUri"]);
  });

  it("ignores whitespace the payload would trim away anyway", () => {
    const form = { ...settingsFormFromView(stored()), clientId: "  client-id  " };
    expect(credentialChanges(form, stored())).toEqual([]);
  });

  it("never counts the public switch, which the backend does not treat as a credential", () => {
    // `PUT /api/settings` drops the refresh token for tenant / client id / secret / callback only; the
    // switch is presentation (spec §5.4). Counting it would put a "this logs you out" tick in front of
    // the admin for a write that changes nothing about the Azure registration.
    const view = stored({ publicAccess: true });
    expect(credentialChanges({ ...settingsFormFromView(view), publicAccess: false }, view)).toEqual([]);
  });

  it("agrees with the payload: what it calls unchanged is what the payload does not send", () => {
    // The two functions read the same form for opposite purposes, and the page's warning rests on them
    // agreeing. They do now by construction: a field whose value equals the stored one is omitted from
    // the payload *and* not named as a change, so a save cannot warn about a field it left alone — nor
    // rewrite a credential it did not warn about.
    const view = stored({ redirectUri: "https://old.example/api/auth/callback" });
    const form: SettingsForm = { ...settingsFormFromView(view), siteTitle: "新标题", clientSecret: "" };
    expect(credentialChanges(form, view)).toEqual([]);
    const payload = buildSettingsPayload(form, view);
    // A prefilled tenant / client id / callback is *not* submitted: the backend's after-the-write
    // comparison would see no change, and a non-https stored callback would have been rejected on the
    // way there (see the "unchanged field is not a write" suite).
    expect("tenant" in payload).toBe(false);
    expect("clientId" in payload).toBe(false);
    expect("clientSecret" in payload).toBe(false);
    expect("redirectUri" in payload).toBe(false);
    expect(payload).toEqual({ siteTitle: "新标题" });
  });

  it("agrees with the payload in the other direction too: every credential it names is submitted", () => {
    const view = stored();
    const form: SettingsForm = {
      ...settingsFormFromView(view),
      tenant: "consumers",
      clientId: "other",
      clientSecret: "new",
      redirectUri: "https://new.example/api/auth/callback",
    };
    const changed = credentialChanges(form, view);
    const payload = buildSettingsPayload(form, view);
    expect(changed).toEqual(["tenant", "clientId", "clientSecret", "redirectUri"]);
    for (const field of changed) {
      expect(field in payload, `${field} named as changed but not submitted`).toBe(true);
    }
    // And nothing else was written, so the warning is complete rather than partial.
    expect(Object.keys(payload).sort()).toEqual([...changed].sort());
  });
});

/** Every suite below drives `fetch` through a stub, exactly as `api/setup.test.ts` does. */
function stubFetch() {
  beforeEach(() => {
    vi.stubGlobal("fetch", vi.fn());
  });
  afterEach(() => {
    vi.unstubAllGlobals();
  });
}

function respondWith(body: unknown, status = 200): void {
  vi.mocked(fetch).mockResolvedValue(
    new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } }),
  );
}

function lastCall(): { path: string; init: RequestInit } {
  const calls = vi.mocked(fetch).mock.calls;
  const [path, init] = calls[calls.length - 1]!;
  return { path: String(path), init: init as RequestInit };
}

describe("the settings endpoints", () => {
  stubFetch();

  it("reads GET /api/settings", async () => {
    respondWith(stored());
    await expect(getSettings()).resolves.toMatchObject({ siteTitle: "我的网盘", hasClientSecret: true });
    expect(lastCall().path).toBe("/api/settings");
  });

  it("puts exactly the payload it was handed, and nothing else", async () => {
    respondWith(stored());
    await putSettings(buildSettingsPayload(blankForm({ siteTitle: "相册" }), stored()));
    const { path, init } = lastCall();
    expect(path).toBe("/api/settings");
    expect(init.method).toBe("PUT");
    expect(JSON.parse(String(init.body))).toEqual({ siteTitle: "相册" });
  });

  it("puts a boolean publicAccess as a JSON boolean, not the string \"false\"", async () => {
    // `SettingsBody.public_access` is `Option<bool>`; serde would answer 400 for `"false"`, and the whole
    // save — a title edit included — would fail because of the switch.
    respondWith(stored());
    const view = stored({ publicAccess: true });
    await putSettings(buildSettingsPayload(edited(view, { publicAccess: false }), view));
    const body = JSON.parse(String(lastCall().init.body)) as Record<string, unknown>;
    expect(body).toEqual({ publicAccess: false });
    expect(typeof body.publicAccess).toBe("boolean");
  });

  it("surfaces the backend's refusal in its own words", async () => {
    respondWith({ error: { code: "unauthorized", message: "请先登录" } }, 401);
    const error = await putSettings({ siteTitle: "x" }).catch((reason: unknown) => reason);
    expect((error as Error).message).toBe("请先登录");
    expect((error as { code: string }).code).toBe("unauthorized");
  });
});
