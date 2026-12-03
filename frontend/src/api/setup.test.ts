import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  defaultRedirectUri,
  joinTenant,
  postLogin,
  postSetup,
  setupFormFromPrefill,
  setupPayloadFromForm,
  setupSubmitBlockers,
  splitTenant,
  type SetupForm,
} from "./setup";
import type { Prefill } from "../types";

/** Every suite here drives `fetch` through a stub, exactly as `api/client.test.ts` does. */
function stubFetch() {
  beforeEach(() => {
    vi.stubGlobal("fetch", vi.fn());
  });
  afterEach(() => {
    vi.unstubAllGlobals();
  });
}

/** Queue one canned response on the stubbed `fetch`. */
function respondWith(init: { status: number; body?: string | null }) {
  const { status, body = "" } = init;
  vi.mocked(fetch).mockResolvedValue(
    new Response(status === 204 ? null : body, {
      status,
      headers: { "content-type": "application/json" },
    }),
  );
}

/** The body the stubbed `fetch` was last called with, parsed back from JSON. */
function lastBody(): Record<string, unknown> {
  const calls = vi.mocked(fetch).mock.calls;
  const [, init] = calls[calls.length - 1]!;
  return JSON.parse(String((init as RequestInit).body)) as Record<string, unknown>;
}

describe("defaultRedirectUri", () => {
  it("appends the callback path to a bare origin", () => {
    expect(defaultRedirectUri("https://x")).toBe("https://x/api/auth/callback");
    expect(defaultRedirectUri("http://localhost:8080")).toBe("http://localhost:8080/api/auth/callback");
  });

  it("does not double the slash when the origin already ends in one", () => {
    expect(defaultRedirectUri("https://x/")).toBe("https://x/api/auth/callback");
    // Repeated slashes are collapsed the same way; the backend compares byte for byte with Microsoft.
    expect(defaultRedirectUri("https://x///")).toBe("https://x/api/auth/callback");
  });

  it("keeps a path or a port that belongs to the origin", () => {
    expect(defaultRedirectUri("https://drive.example.com")).toBe("https://drive.example.com/api/auth/callback");
    expect(defaultRedirectUri("http://127.0.0.1:3000/")).toBe("http://127.0.0.1:3000/api/auth/callback");
  });

  it("treats an empty origin as a same-origin path", () => {
    // No origin to prefix with (a non-browser caller): the callback is still same-origin.
    expect(defaultRedirectUri("")).toBe("/api/auth/callback");
    expect(defaultRedirectUri("/")).toBe("/api/auth/callback");
  });
});

describe("splitTenant / joinTenant", () => {
  it("maps the two presets onto the select", () => {
    expect(splitTenant("organizations")).toEqual({ choice: "organizations", custom: "" });
    expect(splitTenant("consumers")).toEqual({ choice: "consumers", custom: "" });
    expect(joinTenant({ choice: "consumers", custom: "" })).toBe("consumers");
  });

  it("routes anything else — a tenant id — through the custom field", () => {
    expect(splitTenant("contoso.onmicrosoft.com")).toEqual({
      choice: "custom",
      custom: "contoso.onmicrosoft.com",
    });
    expect(splitTenant("8666f6a6-2e1a-4e1c-9c5f-1a1b1c1d1e1f")).toEqual({
      choice: "custom",
      custom: "8666f6a6-2e1a-4e1c-9c5f-1a1b1c1d1e1f",
    });
    expect(joinTenant({ choice: "custom", custom: "contoso.onmicrosoft.com" })).toBe(
      "contoso.onmicrosoft.com",
    );
  });

  it("falls back to organizations for an empty tenant, as the backend does", () => {
    expect(splitTenant("")).toEqual({ choice: "organizations", custom: "" });
    expect(splitTenant("   ")).toEqual({ choice: "organizations", custom: "" });
  });

  it("trims what the form submits", () => {
    expect(joinTenant({ choice: "custom", custom: "  consumers  " })).toBe("consumers");
    expect(joinTenant({ choice: "custom", custom: "   " })).toBe("");
  });
});

describe("setupFormFromPrefill", () => {
  /** A virgin instance: nothing stored but the defaults. */
  function virgin(overrides: Partial<Prefill> = {}): Prefill {
    return {
      tenant: "organizations",
      clientId: "",
      redirectUri: "",
      hasClientSecret: false,
      siteTitle: "我的网盘",
      siteLogo: "",
      streamMode: "redirect",
      ...overrides,
    };
  }

  it("defaults the callback to the visiting origin when the backend has none stored", () => {
    // The backend derives the callback from the Host header, so `prefill.redirectUri` is usually
    // empty and the form has to show the address the user must register in Azure.
    expect(setupFormFromPrefill(virgin(), "https://drive.example.com").redirectUri).toBe(
      "https://drive.example.com/api/auth/callback",
    );
  });

  it("keeps a stored callback verbatim", () => {
    const form = setupFormFromPrefill(
      virgin({ redirectUri: "https://other.example/api/auth/callback" }),
      "https://drive.example.com",
    );
    expect(form.redirectUri).toBe("https://other.example/api/auth/callback");
  });

  it("never prefills the secret or the site password, whatever hasClientSecret says", () => {
    const form = setupFormFromPrefill(virgin({ hasClientSecret: true }), "https://x");
    // The secret is not on the wire, so the field starts empty even once one is stored.
    expect(form.clientSecret).toBe("");
    expect(form.sitePassword).toBe("");
  });

  it("carries the rest of the prefill through, including a custom tenant", () => {
    const form = setupFormFromPrefill(
      virgin({
        tenant: "contoso.onmicrosoft.com",
        clientId: "cid",
        siteTitle: "相册",
        siteLogo: "🗂️",
        streamMode: "proxy",
      }),
      "https://x",
    );
    expect(form).toEqual({
      tenant: { choice: "custom", custom: "contoso.onmicrosoft.com" },
      clientId: "cid",
      clientSecret: "",
      redirectUri: "https://x/api/auth/callback",
      siteTitle: "相册",
      sitePassword: "",
      siteLogo: "🗂️",
      streamMode: "proxy",
    });
  });
});

describe("setupPayloadFromForm", () => {
  it("fills every field the backend writes, so none is reset to its default", () => {
    // POST /api/setup deserialises with `#[serde(default)]` on every field: a missing key silently
    // stores an empty value. The payload must therefore always carry all eight.
    const payload = setupPayloadFromForm({
      tenant: { choice: "organizations", custom: "" },
      clientId: "cid",
      clientSecret: "",
      redirectUri: "https://x/api/auth/callback",
      siteTitle: "我的网盘",
      sitePassword: "",
      siteLogo: "",
      streamMode: "redirect",
    });
    expect(Object.keys(payload).sort()).toEqual([
      "clientId",
      "clientSecret",
      "redirectUri",
      "siteLogo",
      "sitePassword",
      "siteTitle",
      "streamMode",
      "tenant",
    ]);
    expect(payload).toEqual({
      tenant: "organizations",
      clientId: "cid",
      clientSecret: "",
      redirectUri: "https://x/api/auth/callback",
      siteTitle: "我的网盘",
      sitePassword: "",
      siteLogo: "",
      streamMode: "redirect",
    });
  });

  it("submits the joined tenant and the trimmed identifiers", () => {
    const payload = setupPayloadFromForm({
      tenant: { choice: "custom", custom: "contoso.onmicrosoft.com" },
      clientId: "  cid  ",
      clientSecret: " s3cret ",
      redirectUri: " https://x/api/auth/callback ",
      siteTitle: "我的网盘",
      sitePassword: "pw",
      siteLogo: "🗂️",
      streamMode: "proxy",
    });
    expect(payload.tenant).toBe("contoso.onmicrosoft.com");
    expect(payload.clientId).toBe("cid");
    expect(payload.redirectUri).toBe("https://x/api/auth/callback");
    // The secret and the password are secrets: trimming them would silently change what is stored.
    expect(payload.clientSecret).toBe(" s3cret ");
    expect(payload.sitePassword).toBe("pw");
  });
});

describe("setupSubmitBlockers", () => {
  /** A form as `setupFormFromPrefill` builds it: the secret and the password always start empty. */
  function form(overrides: Partial<SetupForm> = {}): SetupForm {
    return {
      tenant: { choice: "organizations", custom: "" },
      clientId: "cid",
      clientSecret: "",
      redirectUri: "https://x/api/auth/callback",
      siteTitle: "我的网盘",
      sitePassword: "",
      siteLogo: "",
      streamMode: "redirect",
      ...overrides,
    };
  }

  function prefill(overrides: Partial<Prefill> = {}): Prefill {
    return {
      tenant: "organizations",
      clientId: "cid",
      redirectUri: "",
      hasClientSecret: false,
      siteTitle: "我的网盘",
      siteLogo: "",
      streamMode: "redirect",
      ...overrides,
    };
  }

  it("says nothing on a virgin instance, where a blank secret has nothing to clear", () => {
    expect(setupSubmitBlockers(form(), prefill(), false)).toEqual([]);
  });

  it("blocks a blank secret when one is stored, because POST /api/setup writes it verbatim", () => {
    // `POST /api/setup` stores `client_secret` as sent — unlike `PUT /api/settings`, it has no
    // keep-if-empty rule — so submitting the untouched (blank) field clears the stored secret.
    expect(setupSubmitBlockers(form(), prefill({ hasClientSecret: true }), false)).toEqual([
      "clearsClientSecret",
    ]);
  });

  it("lets a typed secret through", () => {
    expect(
      setupSubmitBlockers(form({ clientSecret: "s3cret" }), prefill({ hasClientSecret: true }), false),
    ).toEqual([]);
  });

  it("treats only a truly empty field as a clear, since the secret is submitted untrimmed", () => {
    // The backend compares emptiness on what it receives; a whitespace secret is stored as-is and so
    // does not clear anything. The blocker must not promise a wipe that will not happen.
    expect(setupSubmitBlockers(form({ clientSecret: "  " }), prefill({ hasClientSecret: true }), false)).toEqual(
      [],
    );
  });

  it("agrees with the payload: what it calls a clear really sends an empty secret", () => {
    const blocked = form();
    expect(setupSubmitBlockers(blocked, prefill({ hasClientSecret: true }), false)).toEqual([
      "clearsClientSecret",
    ]);
    expect(setupPayloadFromForm(blocked).clientSecret).toBe("");
  });

  describe("the site password", () => {
    /**
     * The same destructive default, one field over — and the one that actually exposes the drive.
     *
     * `POST /api/setup` writes `site_password` verbatim too, and the field always starts empty because
     * a password is never echoed back. So an owner bounced to the wizard after a credential change who
     * presses 保存 to get on with their day silently turns a password-protected instance into a
     * world-readable one. `Config.siteAuthRequired` (`!site_password.is_empty()` in `src/web/api.rs`)
     * is exactly the flag needed to detect it, so the wizard asks for a tick rather than trusting the
     * hint text — the same rule the secret already follows.
     */
    it("blocks a blank password on an instance that has one", () => {
      expect(setupSubmitBlockers(form(), prefill(), true)).toEqual(["clearsSitePassword"]);
    });

    it("says nothing on a passwordless instance, where blank is not a change", () => {
      expect(setupSubmitBlockers(form(), prefill(), false)).toEqual([]);
    });

    it("lets a typed password through", () => {
      expect(setupSubmitBlockers(form({ sitePassword: "pw" }), prefill(), true)).toEqual([]);
    });

    it("treats only a truly empty field as a clear, since the password is submitted untrimmed", () => {
      expect(setupSubmitBlockers(form({ sitePassword: " " }), prefill(), true)).toEqual([]);
    });

    it("names both clears at once, because both fields are blank on a returning owner's form", () => {
      // The real case: a configured instance with a secret and a password. Reporting only the first
      // would leave the password to be cleared behind a tick the owner already gave for the secret.
      expect(setupSubmitBlockers(form(), prefill({ hasClientSecret: true }), true)).toEqual([
        "clearsClientSecret",
        "clearsSitePassword",
      ]);
    });

    it("agrees with the payload: what it calls a clear really sends an empty password", () => {
      const blocked = form();
      expect(setupSubmitBlockers(blocked, prefill(), true)).toEqual(["clearsSitePassword"]);
      expect(setupPayloadFromForm(blocked).sitePassword).toBe("");
    });
  });
});

describe("postSetup", () => {
  stubFetch();

  it("posts the whole body to /api/setup", async () => {
    respondWith({ status: 200, body: JSON.stringify({ ok: true }) });
    const payload = setupPayloadFromForm({
      tenant: { choice: "consumers", custom: "" },
      clientId: "cid",
      clientSecret: "secret",
      redirectUri: "https://x/api/auth/callback",
      siteTitle: "我的网盘",
      sitePassword: "pw",
      siteLogo: "🗂️",
      streamMode: "proxy",
    });
    await expect(postSetup(payload)).resolves.toEqual({ ok: true });
    expect(fetch).toHaveBeenCalledWith("/api/setup", expect.objectContaining({ method: "POST" }));
    expect(lastBody()).toEqual({
      tenant: "consumers",
      clientId: "cid",
      clientSecret: "secret",
      redirectUri: "https://x/api/auth/callback",
      siteTitle: "我的网盘",
      sitePassword: "pw",
      siteLogo: "🗂️",
      streamMode: "proxy",
    });
  });

  it("surfaces the backend's own reason for refusing", async () => {
    respondWith({
      status: 403,
      body: JSON.stringify({ error: { code: "unauthorized", message: "请先登录后再修改初始化设置" } }),
    });
    const error = await postSetup(setupPayloadFromForm({
      tenant: { choice: "organizations", custom: "" },
      clientId: "cid",
      clientSecret: "",
      redirectUri: "https://x/api/auth/callback",
      siteTitle: "t",
      sitePassword: "",
      siteLogo: "",
      streamMode: "redirect",
    })).catch((reason: unknown) => reason);
    expect((error as Error).message).toBe("请先登录后再修改初始化设置");
  });
});

describe("postLogin", () => {
  stubFetch();

  it("posts the password to /api/login", async () => {
    respondWith({ status: 200, body: JSON.stringify({ ok: true }) });
    await expect(postLogin("hunter2")).resolves.toEqual({ ok: true });
    expect(fetch).toHaveBeenCalledWith("/api/login", expect.objectContaining({ method: "POST" }));
    expect(lastBody()).toEqual({ password: "hunter2" });
  });

  it("keeps a wrong password distinguishable by its code", async () => {
    respondWith({
      status: 401,
      body: JSON.stringify({ error: { code: "unauthorized", message: "口令错误" } }),
    });
    const error = await postLogin("nope").catch((reason: unknown) => reason);
    expect((error as { code: string }).code).toBe("unauthorized");
    expect((error as Error).message).toBe("口令错误");
  });

  it("reports the backend's message when the site has no password at all", async () => {
    // A 400, not a 401: nothing to check the typed password against.
    respondWith({
      status: 400,
      body: JSON.stringify({ error: { code: "bad_request", message: "站点未设置口令" } }),
    });
    const error = await postLogin("nope").catch((reason: unknown) => reason);
    expect((error as { code: string }).code).toBe("bad_request");
    expect((error as Error).message).toBe("站点未设置口令");
  });
});
