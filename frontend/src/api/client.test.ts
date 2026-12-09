import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ApiError, apiUrl, getConfig, getMe, request, type ApiErrorCode } from "./client";

/** Every suite in this file drives `fetch` through a stub. */
function stubFetch() {
  beforeEach(() => {
    vi.stubGlobal("fetch", vi.fn());
  });
  afterEach(() => {
    vi.unstubAllGlobals();
  });
}

/** Queue one canned response on the stubbed `fetch`. */
function respondWith(init: { status: number; body?: string | null; contentType?: string }) {
  const { status, body = "", contentType = "application/json" } = init;
  // A 204 may not carry a body at all, so the null has to reach the Response constructor.
  vi.mocked(fetch).mockResolvedValue(
    new Response(status === 204 ? null : body, {
      status,
      headers: { "content-type": contentType },
    }),
  );
}

describe("apiUrl", () => {
  it("is a same-origin path when there are no params", () => {
    expect(apiUrl("/api/config")).toBe("/api/config");
    expect(apiUrl("/api/list")).toBe("/api/list");
  });

  it("encodes a path that contains #, %, +, spaces and Chinese", () => {
    // URLSearchParams encodes a space as "+", which actix's query decoder turns back into " ".
    expect(apiUrl("/api/stream", { path: "/相册/100% #1.mp4" })).toBe(
      "/api/stream?path=%2F%E7%9B%B8%E5%86%8C%2F100%25+%231.mp4",
    );
    expect(apiUrl("/api/stream", { path: "a+b c#d%e" })).toBe(
      "/api/stream?path=a%2Bb+c%23d%25e",
    );
  });

  it("round-trips through the URL query parser", () => {
    const url = new URL(apiUrl("/api/stream", { path: "/相册/100% #1+2.mp4" }), "http://x");
    expect(url.searchParams.get("path")).toBe("/相册/100% #1+2.mp4");
  });

  it("keeps the path part free of any query of its own", () => {
    expect(apiUrl("/api/raw", { path: "/a.txt", download: "1" })).toBe(
      "/api/raw?path=%2Fa.txt&download=1",
    );
  });

  it("skips params that are undefined, null or empty", () => {
    expect(apiUrl("/api/list", { path: "/a", download: undefined })).toBe("/api/list?path=%2Fa");
    expect(apiUrl("/api/list", { path: "/a", download: null })).toBe("/api/list?path=%2Fa");
    expect(apiUrl("/api/list", { path: "/a", download: "" })).toBe("/api/list?path=%2Fa");
    expect(apiUrl("/api/list", { download: "" })).toBe("/api/list");
  });

  it("accepts numbers and booleans as param values", () => {
    expect(apiUrl("/api/progress", { positionMs: 1500, done: true })).toBe(
      "/api/progress?positionMs=1500&done=true",
    );
  });
});

describe("ApiError", () => {
  it("carries code, message and status, and is an Error", () => {
    const error = new ApiError("unauthorized", "请先登录", 401);
    expect(error).toBeInstanceOf(Error);
    expect(error).toBeInstanceOf(ApiError);
    expect(error.code).toBe("unauthorized");
    expect(error.message).toBe("请先登录");
    expect(error.status).toBe(401);
    expect(error.name).toBe("ApiError");
  });
});

describe("ApiErrorCode", () => {
  stubFetch();

  it("narrows every code the backend can emit", () => {
    // Compile-time proof that `ApiErrorCode` is the *closed* set from `src/web/api.rs`: an
    // exhaustive switch needs no `default` branch to return `string`. A wider type (`string`) or a
    // drifted member makes `tsc --noEmit` fail here, which is the point — the UI branches on these
    // literals and a typo must not type-check.
    const action = (code: ApiErrorCode): string => {
      switch (code) {
        case "unauthorized":
          return "login";
        case "locked":
          return "unlock";
        case "not_found":
          return "not-found";
        case "upstream":
          return "retry";
        case "internal":
          return "internal";
        case "too_large":
          return "too-large";
        case "bad_request":
          return "bad-request";
        case "reauthorize":
          return "reauthorize";
        case "unconfigured":
          return "connect-drive";
        case "forbidden":
          return "forbidden";
        case "conflict":
          return "conflict";
        // The five enrollment codes are the ones the admin flows branch on, and each asks for a
        // different thing from the user: start again, wait, wait for the next code, back off, or run
        // the local command. Collapsing any of them into "wrong code" is the bug they exist to prevent.
        case "otp_replayed":
          return "next-code";
        case "rate_limited":
          return "back-off";
        case "enrollment_expired":
          return "restart";
        case "enrollment_in_progress":
          return "wait";
        case "recovery_required":
          return "run-recovery";
      }
    };

    const codes: ApiErrorCode[] = [
      "unauthorized",
      "locked",
      "not_found",
      "upstream",
      "internal",
      "too_large",
      "bad_request",
      "reauthorize",
      "unconfigured",
      "forbidden",
      "conflict",
      "otp_replayed",
      "rate_limited",
      "enrollment_expired",
      "enrollment_in_progress",
      "recovery_required",
    ];
    expect(codes.map(action)).toEqual([
      "login",
      "unlock",
      "not-found",
      "retry",
      "internal",
      "too-large",
      "bad-request",
      "reauthorize",
      "connect-drive",
      "forbidden",
      "conflict",
      "next-code",
      "back-off",
      "restart",
      "wait",
      "run-recovery",
    ]);
  });

  it("accepts a known code read back from a response without a cast", async () => {
    respondWith({
      status: 403,
      body: JSON.stringify({ error: { code: "locked", message: "该目录已加锁" } }),
    });
    const error = (await request("/api/list").catch((reason: unknown) => reason)) as ApiError;
    const known: ApiErrorCode = "locked";
    expect(error.code).toBe(known);
  });

  it("still carries a code the backend has not invented yet, verbatim", async () => {
    // The `| (string & {})` arm keeps the passthrough behaviour: an unlisted code must survive
    // untouched rather than collapse to the status-derived fallback.
    respondWith({
      status: 500,
      body: JSON.stringify({ error: { code: "drive_scope_revoked", message: "授权范围已撤销" } }),
    });
    const error = (await request("/api/list").catch((reason: unknown) => reason)) as ApiError;
    expect(error.code).toBe("drive_scope_revoked");
    expect(error.code).not.toBe("internal");
  });
});

describe("request", () => {
  stubFetch();

  it("parses a successful JSON body", async () => {
    respondWith({ status: 200, body: JSON.stringify({ ok: true }) });
    await expect(request<{ ok: boolean }>("/api/ping")).resolves.toEqual({ ok: true });
    expect(fetch).toHaveBeenCalledWith("/api/ping", expect.objectContaining({ credentials: "same-origin" }));
  });

  it("sends the JSON content type for a body-carrying request", async () => {
    respondWith({ status: 200, body: "null" });
    await request("/api/login", { method: "POST", body: JSON.stringify({ password: "x" }) });
    const [, init] = vi.mocked(fetch).mock.calls[0]!;
    expect(new Headers(init!.headers).get("content-type")).toBe("application/json");
  });

  it("maps the backend error envelope onto an ApiError", async () => {
    respondWith({
      status: 401,
      body: JSON.stringify({ error: { code: "unauthorized", message: "请先登录" } }),
    });
    const error = await request("/api/me").catch((reason: unknown) => reason);
    expect(error).toBeInstanceOf(ApiError);
    expect((error as ApiError).code).toBe("unauthorized");
    expect((error as ApiError).message).toBe("请先登录");
    expect((error as ApiError).status).toBe(401);
  });

  it("keeps a 401 distinguishable from a 403 by its code alone", async () => {
    respondWith({
      status: 403,
      body: JSON.stringify({ error: { code: "locked", message: "该目录已加锁" } }),
    });
    const forbidden = await request("/api/list").catch((reason: unknown) => reason);
    expect((forbidden as ApiError).status).toBe(403);
    expect((forbidden as ApiError).code).toBe("locked");
    expect((forbidden as ApiError).code).not.toBe("unauthorized");
  });

  it("falls back to a status message when the body is not the error envelope", async () => {
    respondWith({ status: 502, body: "<html><body>Bad Gateway</body></html>", contentType: "text/html" });
    const error = await request("/api/list").catch((reason: unknown) => reason);
    expect(error).toBeInstanceOf(ApiError);
    expect((error as ApiError).status).toBe(502);
    // A 502 that is not the backend's own envelope still reads as an upstream failure.
    expect((error as ApiError).code).toBe("upstream");
    expect((error as ApiError).message).toBeTruthy();
    expect((error as ApiError).message).not.toContain("<html>");
  });

  it("prefers the envelope's code over the status map, so a coded 503 is not read as upstream", async () => {
    // The safety of giving "no OneDrive token" a 503 rests entirely on this: `CODE_BY_STATUS` reads a
    // *codeless* 503 (a reverse proxy's page) as `upstream`, while the backend's own 503 names
    // `unconfigured` in the envelope and that must win.
    respondWith({
      status: 503,
      body: JSON.stringify({ error: { code: "unconfigured", message: "OneDrive 尚未授权" } }),
    });
    const error = await request("/api/list").catch((reason: unknown) => reason);
    expect((error as ApiError).status).toBe(503);
    expect((error as ApiError).code).toBe("unconfigured");
  });

  it("falls back to a status-shaped code for a status the backend never sends", async () => {
    respondWith({ status: 418, body: "" });
    const error = await request("/api/list").catch((reason: unknown) => reason);
    expect((error as ApiError).code).toBe("bad_request");
    expect((error as ApiError).status).toBe(418);
  });

  it("falls back on an empty error body", async () => {
    respondWith({ status: 500, body: "" });
    const error = await request("/api/list").catch((reason: unknown) => reason);
    expect(error).toBeInstanceOf(ApiError);
    expect((error as ApiError).code).toBe("internal");
    expect((error as ApiError).status).toBe(500);
    expect((error as ApiError).message).toBeTruthy();
  });

  it("falls back when the body is valid JSON of the wrong shape", async () => {
    respondWith({ status: 404, body: JSON.stringify({ detail: "nope" }) });
    const error = await request("/api/list").catch((reason: unknown) => reason);
    expect(error).toBeInstanceOf(ApiError);
    expect((error as ApiError).code).toBe("not_found");
    expect((error as ApiError).status).toBe(404);
  });

  it("surfaces a code the backend invented verbatim", async () => {
    respondWith({
      status: 500,
      body: JSON.stringify({ error: { code: "reauthorize", message: "OneDrive 授权已失效" } }),
    });
    const error = await request("/api/list").catch((reason: unknown) => reason);
    expect((error as ApiError).code).toBe("reauthorize");
    expect((error as ApiError).message).toBe("OneDrive 授权已失效");
  });

  it("parses a 204 with no body as null", async () => {
    respondWith({ status: 204 });
    await expect(request("/api/progress")).resolves.toBeNull();
  });

  it("reports a network failure as an ApiError", async () => {
    vi.mocked(fetch).mockRejectedValue(new TypeError("Failed to fetch"));
    const error = await request("/api/list").catch((reason: unknown) => reason);
    expect(error).toBeInstanceOf(ApiError);
    expect((error as ApiError).code).toBe("upstream");
    expect((error as ApiError).status).toBe(0);
  });
});

describe("getMe", () => {
  stubFetch();

  it("reads the wire shape of GET /api/me", async () => {
    // Public like /api/config: an anonymous visitor gets 200 with the flags false, never a 401, which
    // is what lets the landing guard call it before anyone has credentials.
    vi.mocked(fetch).mockResolvedValue(
      new Response(JSON.stringify({ adminAuthenticated: false, canRead: true }), {
        status: 200,
        headers: { "content-type": "application/json" },
      }),
    );
    const me = await getMe();
    expect(me).toEqual({ adminAuthenticated: false, canRead: true });
    expect(fetch).toHaveBeenCalledWith("/api/me", expect.anything());
  });

  it("carries the two facts the guard needs, and nothing else", async () => {
    // `canRead = publicAccess || adminAuthenticated` (spec §5.4). There is no `siteAuthRequired` any
    // more, so a private instance's anonymous visitor is `{false, false}` — the pair the guard reads as
    // "send them to /admin".
    vi.mocked(fetch).mockResolvedValue(
      new Response(JSON.stringify({ adminAuthenticated: false, canRead: false }), {
        status: 200,
        headers: { "content-type": "application/json" },
      }),
    );
    const me = await getMe();
    expect(me).toEqual({ adminAuthenticated: false, canRead: false });
    expect(Object.keys(me).sort()).toEqual(["adminAuthenticated", "canRead"]);
  });
});

describe("getConfig", () => {
  stubFetch();

  it("reads the wire shape of GET /api/config", async () => {
    // Seven fields, and no Azure prefill: the registration is admin-only material now (spec §5.4), so
    // `/api/config` is safe to serve to anyone and the guard can call it before login.
    const payload = {
      siteTitle: "我的网盘",
      siteLogo: "🗂️",
      publicAccess: true,
      adminConfigured: true,
      setupRequired: false,
      migrationRequired: false,
      authorized: true,
    };
    vi.mocked(fetch).mockResolvedValue(
      new Response(JSON.stringify(payload), { status: 200, headers: { "content-type": "application/json" } }),
    );
    const cfg = await getConfig();
    expect(cfg).toEqual(payload);
    expect(fetch).toHaveBeenCalledWith("/api/config", expect.anything());
  });

  it("has exactly the seven contract fields, so no stale one survives a rename", async () => {
    // A `Config` field the backend stopped sending reads `undefined`, and a branch on it then silently
    // takes the wrong arm forever — there is no error, only a control that never appears. Pinning the
    // key set is the only place that can catch a field either side forgets.
    vi.mocked(fetch).mockResolvedValue(
      new Response(
        JSON.stringify({
          siteTitle: "",
          siteLogo: "",
          publicAccess: false,
          adminConfigured: false,
          setupRequired: true,
          migrationRequired: false,
          authorized: false,
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      ),
    );
    const cfg = await getConfig();
    expect(Object.keys(cfg).sort()).toEqual([
      "adminConfigured",
      "authorized",
      "migrationRequired",
      "publicAccess",
      "setupRequired",
      "siteLogo",
      "siteTitle",
    ]);
  });
});
