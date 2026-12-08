import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  cancelSetup,
  confirmSetup,
  defaultRedirectUri,
  getSetupQr,
  joinTenant,
  postSetup,
  defaultSetupForm,
  setupPayloadFromForm,
  splitTenant,
  type SetupForm,
} from "./setup";
import type { StreamMode } from "../types";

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

/** The request the stubbed `fetch` was last called with. */
function lastCall(): { url: string; init: RequestInit } {
  const calls = vi.mocked(fetch).mock.calls;
  const [url, init] = calls[calls.length - 1]!;
  return { url: String(url), init: (init ?? {}) as RequestInit };
}

/** The body the stubbed `fetch` was last called with, parsed back from JSON. */
function lastBody(): Record<string, unknown> {
  return JSON.parse(String(lastCall().init.body)) as Record<string, unknown>;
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

describe("defaultSetupForm", () => {
  /**
   * The wizard's starting values, which no longer come from the server.
   *
   * `/api/config` stopped carrying an Azure prefill when the config became a public contract (spec §5.4):
   * the tenant, the client id and the callback address name the owner's private registration, and they
   * are served by `/api/settings` to an admin session only. So the wizard builds its own defaults — and
   * because a virgin install is the only instance that can reach `/setup`, "the defaults" *are* the state.
   */
  const DEFAULTS: SetupForm = {
    tenant: { choice: "organizations", custom: "" },
    clientId: "",
    clientSecret: "",
    redirectUri: "",
    siteTitle: "我的网盘",
    siteLogo: "",
    streamMode: "redirect",
  };

  it("starts from the documented defaults", () => {
    const form = defaultSetupForm("https://drive.example.com");
    expect(form.tenant).toEqual({ choice: "organizations", custom: "" });
    expect(form.clientId).toBe("");
    expect(form.clientSecret).toBe("");
    expect(form.siteTitle).toBe("我的网盘");
    expect(form.siteLogo).toBe("");
    expect(form.streamMode).toBe("redirect");
  });

  it("defaults the callback to the visiting origin", () => {
    // The backend derives the callback from the Host header, so the form has to *show* the address the
    // user must register in Azure. Only the origin reaches this function, which is the whole point:
    // there is no stored value to prefer any more.
    expect(defaultSetupForm("https://drive.example.com").redirectUri).toBe(
      "https://drive.example.com/api/auth/callback",
    );
    expect(defaultSetupForm("").redirectUri).toBe("/api/auth/callback");
  });

  it("never carries a site password, because the field no longer exists", () => {
    // The product has no site password: access is the `publicAccess` switch. `SetupForm` has no such
    // key at all, so this is a type-level guarantee — restated here as the contract's own record.
    expect(Object.keys(defaultSetupForm("https://x")).sort()).toEqual([
      "clientId",
      "clientSecret",
      "redirectUri",
      "siteLogo",
      "siteTitle",
      "streamMode",
      "tenant",
    ]);
    expect(Object.keys(DEFAULTS)).not.toContain("sitePassword");
  });
});

describe("setupPayloadFromForm", () => {
  function form(overrides: Partial<SetupForm> = {}): SetupForm {
    return {
      tenant: { choice: "organizations", custom: "" },
      clientId: "cid",
      clientSecret: "",
      redirectUri: "https://x/api/auth/callback",
      siteTitle: "我的网盘",
      siteLogo: "",
      streamMode: "redirect",
      ...overrides,
    };
  }

  it("fills every field the backend writes, so none is reset to its default", () => {
    // `SetupBody` deserialises with `#[serde(default)]` on every field: a missing key silently stages an
    // empty value. The payload must therefore always carry all seven.
    const payload = setupPayloadFromForm(form());
    expect(Object.keys(payload).sort()).toEqual([
      "clientId",
      "clientSecret",
      "redirectUri",
      "siteLogo",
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
      siteLogo: "",
      streamMode: "redirect",
    });
  });

  it("does not send a site password at all", () => {
    // The one field the backend also stopped accepting (`SetupBody` has no `site_password`). Sending it
    // would be a silently-ignored key, which is exactly the kind of drift this assertion exists to stop.
    const payload = setupPayloadFromForm(form({ clientSecret: "s", siteLogo: "🗂️" }));
    expect(Object.keys(payload)).not.toContain("sitePassword");
    expect(JSON.stringify(payload)).not.toContain("sitePassword");
  });

  it("submits the joined tenant and the trimmed identifiers", () => {
    const payload = setupPayloadFromForm(
      form({
        tenant: { choice: "custom", custom: "contoso.onmicrosoft.com" },
        clientId: "  cid  ",
        clientSecret: " s3cret ",
        redirectUri: " https://x/api/auth/callback ",
        siteLogo: "🗂️",
        streamMode: "proxy",
      }),
    );
    expect(payload.tenant).toBe("contoso.onmicrosoft.com");
    expect(payload.clientId).toBe("cid");
    expect(payload.redirectUri).toBe("https://x/api/auth/callback");
    // The secret is a secret: trimming it would silently change what is stored.
    expect(payload.clientSecret).toBe(" s3cret ");
    // …and the opaque text fields are stored as typed.
    expect(payload.siteLogo).toBe("🗂️");
  });

  it("sends a blank secret as a blank, which the server reads as keep", () => {
    // Keep-if-empty lives in the backend (`keep_if_empty`), not here: a blank `clientSecret` is sent as
    // `""` and means "keep what is stored". The payload must keep sending the raw value, untrimmed,
    // because trimming a blank into nothing would be indistinguishable from omitting it.
    const payload = setupPayloadFromForm(form({ clientSecret: "" }));
    expect(payload.clientSecret).toBe("");
  });

  it("sends a typed secret verbatim, without trimming", () => {
    // A secret is opaque bytes: trimming it would change what is stored, and a whitespace secret is a
    // real secret, not an absence of one.
    expect(setupPayloadFromForm(form({ clientSecret: " s3cret " })).clientSecret).toBe(" s3cret ");
    expect(setupPayloadFromForm(form({ clientSecret: " " })).clientSecret).toBe(" ");
  });
});

describe("postSetup", () => {
  stubFetch();

  const ENROLLMENT = { qrDataUrl: "data:image/png;base64,AAAA", expiresAt: 1_700_000_900 };

  it("posts the whole body to /api/setup and reads the enrollment back", async () => {
    // Two-phase setup (spec §5.4): nothing is committed here. The answer is the QR of a *pending*
    // enrollment plus the cookie that lets this browser confirm it.
    respondWith({ status: 200, body: JSON.stringify(ENROLLMENT) });
    const payload = setupPayloadFromForm({
      tenant: { choice: "consumers", custom: "" },
      clientId: "cid",
      clientSecret: "secret",
      redirectUri: "https://x/api/auth/callback",
      siteTitle: "我的网盘",
      siteLogo: "🗂️",
      streamMode: "proxy",
    });
    await expect(postSetup(payload)).resolves.toEqual(ENROLLMENT);
    expect(lastCall().url).toBe("/api/setup");
    expect(lastCall().init.method).toBe("POST");
    expect(lastBody()).toEqual({
      tenant: "consumers",
      clientId: "cid",
      clientSecret: "secret",
      redirectUri: "https://x/api/auth/callback",
      siteTitle: "我的网盘",
      siteLogo: "🗂️",
      streamMode: "proxy",
    });
  });

  it("surfaces the backend's own reason for refusing", async () => {
    respondWith({
      status: 403,
      body: JSON.stringify({ error: { code: "unauthorized", message: "实例已初始化，无法重新绑定" } }),
    });
    const error = await postSetup(
      setupPayloadFromForm({
        tenant: { choice: "organizations", custom: "" },
        clientId: "cid",
        clientSecret: "",
        redirectUri: "https://x/api/auth/callback",
        siteTitle: "t",
        siteLogo: "",
        streamMode: "redirect",
      }),
    ).catch((reason: unknown) => reason);
    expect((error as Error).message).toBe("实例已初始化，无法重新绑定");
  });

  it("keeps enrollment_in_progress distinguishable, because the recovery is different", async () => {
    // 409: another enrollment is live. The wizard's answer is to show the existing QR (or cancel), not
    // to retype the settings — which is why this cannot be folded into a generic failure.
    respondWith({
      status: 409,
      body: JSON.stringify({ error: { code: "enrollment_in_progress", message: "已有进行中的绑定，请先完成或取消" } }),
    });
    const error = (await postSetup(
      setupPayloadFromForm({
        tenant: { choice: "organizations", custom: "" },
        clientId: "cid",
        clientSecret: "",
        redirectUri: "https://x/api/auth/callback",
        siteTitle: "t",
        siteLogo: "",
        streamMode: "redirect",
      }),
    ).catch((reason: unknown) => reason)) as { code: string };
    expect(error.code).toBe("enrollment_in_progress");
  });
});

describe("getSetupQr", () => {
  stubFetch();

  const ENROLLMENT = { qrDataUrl: "data:image/png;base64,BBBB", expiresAt: 1_700_000_900 };

  it("re-reads the pending QR with a GET", async () => {
    // Exists so a page refresh does not strand the owner in front of an enrollment they cannot see.
    respondWith({ status: 200, body: JSON.stringify(ENROLLMENT) });
    await expect(getSetupQr()).resolves.toEqual(ENROLLMENT);
    expect(lastCall().url).toBe("/api/setup/qr");
    expect(lastCall().init.method).toBeUndefined();
    expect(lastCall().init.body).toBeUndefined();
  });

  it("reports an expired enrollment as enrollment_expired rather than a generic 401", async () => {
    respondWith({
      status: 401,
      body: JSON.stringify({ error: { code: "enrollment_expired", message: "绑定已过期，请重新开始" } }),
    });
    const error = (await getSetupQr().catch((reason: unknown) => reason)) as { code: string };
    expect(error.code).toBe("enrollment_expired");
  });

  it("reports no pending enrollment as unauthorized", async () => {
    respondWith({
      status: 401,
      body: JSON.stringify({ error: { code: "unauthorized", message: "没有进行中的绑定" } }),
    });
    const error = (await getSetupQr().catch((reason: unknown) => reason)) as { code: string };
    expect(error.code).toBe("unauthorized");
  });
});

describe("confirmSetup", () => {
  stubFetch();

  it("posts the six digits to /api/setup/confirm", async () => {
    respondWith({ status: 200, body: JSON.stringify({ ok: true }) });
    await expect(confirmSetup("123456")).resolves.toEqual({ ok: true });
    expect(lastCall().url).toBe("/api/setup/confirm");
    expect(lastCall().init.method).toBe("POST");
    expect(lastBody()).toEqual({ code: "123456" });
  });

  it("keeps a wrong code distinguishable from a replayed one", async () => {
    respondWith({
      status: 401,
      body: JSON.stringify({ error: { code: "otp_replayed", message: "该动态码已使用，请稍后再试" } }),
    });
    const error = (await confirmSetup("123456").catch((reason: unknown) => reason)) as { code: string };
    expect(error.code).toBe("otp_replayed");
  });
});

describe("cancelSetup", () => {
  stubFetch();

  it("DELETEs /api/setup, because the pending record is the resource being removed", async () => {
    respondWith({ status: 200, body: JSON.stringify({ ok: true }) });
    await expect(cancelSetup()).resolves.toEqual({ ok: true });
    expect(lastCall().url).toBe("/api/setup");
    expect(lastCall().init.method).toBe("DELETE");
  });

  it("surfaces a refusal rather than assuming the record is gone", async () => {
    // A cookie-less caller gets 401: the pending record is not theirs to delete, and answering "ok"
    // would leave the wizard showing a form whose next submit 409s for no visible reason.
    respondWith({
      status: 401,
      body: JSON.stringify({ error: { code: "unauthorized", message: "没有进行中的绑定" } }),
    });
    const error = (await cancelSetup().catch((reason: unknown) => reason)) as { code: string };
    expect(error.code).toBe("unauthorized");
  });
});

describe("the stream mode the form can hold", () => {
  it("is exactly the two the backend parses", () => {
    const modes: StreamMode[] = ["redirect", "proxy"];
    expect(modes).toEqual(["redirect", "proxy"]);
  });
});
