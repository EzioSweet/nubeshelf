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
 * Every one of these exists because of how `PUT /api/settings` reads a body (`src/web/api.rs`): all
 * eight fields are `Option<String>`, and for the ones that matter most an *absent or empty* value
 * means "keep what is stored" (`keep_if_empty`). A payload that sent `sitePassword: ""` would
 * therefore not clear the password — it would silently do nothing, and the owner would believe the
 * site is now open. So a blank field is omitted rather than submitted empty, and that is a rule with
 * consequences, not a style preference.
 *
 * The contrast with `POST /api/setup` is deliberate and must not be blurred: the wizard writes every
 * field verbatim, so there a blank secret really does clear it (see `setupSubmitBlockers` in
 * `api/setup.ts`). Same-looking form, opposite meaning, and the copy in the two places says so in
 * opposite words.
 */

/** A form filled with nothing but blanks — the state a save must turn into an empty body. */
function blankForm(overrides: Partial<SettingsForm> = {}): SettingsForm {
  return {
    siteTitle: "",
    siteLogo: "",
    sitePassword: "",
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
    siteAuthRequired: true,
    streamMode: "redirect",
    tenant: "organizations",
    clientId: "client-id",
    hasClientSecret: true,
    redirectUri: "",
    ...overrides,
  };
}

/** The form as the panel opens it for that view, with the owner's edits on top. */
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
    // The backend's `SettingsView` (src/web/api.rs) is camelCased by serde and carries exactly these.
    // A rename on either side would otherwise show up as a silently blank field in the panel.
    const view: SettingsView = stored();
    expect(Object.keys(view).sort()).toEqual([
      "clientId",
      "hasClientSecret",
      "redirectUri",
      "siteAuthRequired",
      "siteLogo",
      "siteTitle",
      "streamMode",
      "tenant",
    ]);
  });

  it("names exactly the eight fields PUT /api/settings accepts", () => {
    // `SettingsBody` in src/web/api.rs declares eight optional fields. A name that drifts would be
    // silently ignored by serde, so the panel would appear to save and change nothing.
    expect([...SETTINGS_FIELDS].sort()).toEqual([
      "clientId",
      "clientSecret",
      "redirectUri",
      "siteLogo",
      "sitePassword",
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
    // The whole point: `sitePassword: ""` would be a no-op the user reads as "the password is gone".
    expect(buildSettingsPayload(blankForm(), stored())).toEqual({});
  });

  it("omits whitespace-only fields and keeps the padding that belongs to a value", () => {
    const payload = buildSettingsPayload(
      blankForm({ sitePassword: "   ", clientSecret: " ", siteTitle: " 相册 " }),
      stored(),
    );
    // The title is free text the backend stores verbatim, so it is submitted as typed — spaces and all.
    expect(payload).toEqual({ siteTitle: " 相册 " });
  });

  it("never submits a blank clientSecret, whatever else the form holds", () => {
    // The field is always blank on load (the secret is not on the wire), so this *is* the ordinary
    // "edit the title and save" path. Sending "" here would be the bug the wizard has to confirm.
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
    // and a callback address are compared or parsed, so surrounding space is noise. A title, a logo
    // and a password are not, so trimming them would change what is stored.
    const payload = buildSettingsPayload(
      blankForm({
        tenant: " contoso.onmicrosoft.com ",
        clientId: " cid ",
        redirectUri: " https://x/api/auth/callback ",
        siteLogo: " 🗂️ ",
        sitePassword: " pw ",
      }),
      stored(),
    );
    expect(payload).toEqual({
      tenant: "contoso.onmicrosoft.com",
      clientId: "cid",
      redirectUri: "https://x/api/auth/callback",
      siteLogo: " 🗂️ ",
      sitePassword: " pw ",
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
    // so once an explicit address is stored the panel can only replace it, not clear it. The owner types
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
    // `StreamMode::parse` answers 400 for anything else. The panel's select cannot produce one, but a
    // payload built from a stale or hand-written form must not discover that by being logged out.
    expect(() => buildSettingsPayload(blankForm({ streamMode: "transcode" }), stored())).toThrow(/streamMode/);
    expect(() => buildSettingsPayload(blankForm({ streamMode: "Redirect" }), stored())).toThrow(/streamMode/);
  });

  it("carries every field it is given, so the eight names cannot drift from the backend's body", () => {
    const payload = buildSettingsPayload(
      {
        siteTitle: "t",
        siteLogo: "🗂️",
        sitePassword: "pw",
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

describe("buildSettingsPayload: an unchanged field is not a write", () => {
  /**
   * The rule that keeps the panel alive on an `http` instance.
   *
   * The panel prefills six of its eight fields from `GET /api/settings`, and `PUT /api/settings`
   * *validates* what it is sent — including `redirectUri`, which must be `https`
   * (`validate_redirect_uri` in `src/web/api.rs`). `POST /api/setup` has no such check, and the README
   * tells a local trial to register `http://127.0.0.1:8080/api/auth/callback`. So an instance can
   * legitimately hold a callback that the settings endpoint would refuse, and a panel that re-submits
   * what it was handed answers 400 for a save of the *site title*: nothing on the form can be saved,
   * ever, because the untouched field fails first. Blanking it does not help — a blank is omitted, so
   * the stored value survives and the next save fails identically.
   *
   * The general rule that fixes it: a field whose value equals the stored one is a no-op write, so it
   * does not go on the wire. That is true for every field the panel can prefill, and it makes the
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

  it("cannot compare the two secrets, so a typed one is always submitted", () => {
    // `hasClientSecret` is the only trace of the stored secret and the site password is not on the wire
    // at all, so "unchanged" is unknowable for these two. Submitting a typed value is the safe side:
    // writing the same secret twice is a no-op, while dropping one would be a logout.
    const view = stored();
    const payload = buildSettingsPayload(edited(view, { clientSecret: "s", sitePassword: "p" }), view);
    expect(payload).toEqual({ clientSecret: "s", sitePassword: "p" });
  });

  it("treats a blank title as keep, not as a rename to nothing", () => {
    // The one place where "" would be a real value (`site_title` is written literally), and the panel
    // still omits it — so the unchanged rule cannot be mistaken for "send whatever differs from stored".
    const view = stored({ siteTitle: "我的网盘" });
    expect(buildSettingsPayload(edited(view, { siteTitle: "" }), view)).toEqual({});
  });
});

describe("settingsFormFromView", () => {
  it("prefills the fields the server reports, and never the two secrets", () => {
    const form = settingsFormFromView(stored({ siteLogo: "🗂️", redirectUri: "https://x/api/auth/callback" }));
    expect(form).toEqual({
      siteTitle: "我的网盘",
      siteLogo: "🗂️",
      sitePassword: "",
      streamMode: "redirect",
      tenant: "organizations",
      clientId: "client-id",
      clientSecret: "",
      redirectUri: "https://x/api/auth/callback",
    });
  });

  it("leaves the secret blank even when one is stored, because it is not on the wire", () => {
    expect(stored().hasClientSecret).toBe(true);
    expect(settingsFormFromView(stored()).clientSecret).toBe("");
  });

  it("leaves the callback blank when nothing is stored, rather than inventing one to submit", () => {
    // The wizard *does* fill the derived address in, because there the user has to copy it into Azure.
    // Here it would be a lie with consequences: submitting it would turn "derive from the request"
    // into a stored value, which the backend counts as a credential change — and a save would then
    // drop the refresh token for a field nobody touched. The panel shows the derived address as a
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
    // The ordinary case: the panel prefilled these four and the owner only edited the title.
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

  it("agrees with the payload: what it calls unchanged is what the payload does not send", () => {
    // The two functions read the same form for opposite purposes, and the panel's warning rests on them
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

  it("surfaces the backend's refusal in its own words", async () => {
    respondWith({ error: { code: "unauthorized", message: "请先登录" } }, 401);
    const error = await putSettings({ siteTitle: "x" }).catch((reason: unknown) => reason);
    expect((error as Error).message).toBe("请先登录");
    expect((error as { code: string }).code).toBe("unauthorized");
  });
});
