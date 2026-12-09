import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  confirmAdminEnrollment,
  getAdminEnrollment,
  keepsQrOnFailure,
  migrateLegacy,
  postAdminLogin,
  recoverAdmin,
  startOtpReset,
} from "./admin";

/**
 * Every admin endpoint: URL, method, body, and that the backend's own refusal reaches the caller.
 *
 * The shape assertions matter more here than anywhere else in the SPA: these five calls are the only
 * way into a private instance, and a wrong body key is a 400 that reads like a wrong credential. They
 * are also the half of the contract `src/web/api.rs` cannot check for us — the backend accepts unknown
 * fields silently (`#[serde(default)]`), so a renamed key would deploy and fail only at run time.
 *
 * No DOM and no component: this file drives `fetch` through a stub, exactly as `api/client.test.ts` and
 * `api/setup.test.ts` do.
 */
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

/** The two fields an enrollment is allowed to carry — and nothing else (spec §5.4, §5.3). */
const ENROLLMENT = { qrDataUrl: "data:image/png;base64,AAAA", expiresAt: 1_700_000_900 };

describe("migrateLegacy", () => {
  stubFetch();

  it("posts the legacy password to /api/admin/migrate and reads the enrollment back", async () => {
    respondWith({ status: 200, body: JSON.stringify(ENROLLMENT) });
    await expect(migrateLegacy("hunter2")).resolves.toEqual(ENROLLMENT);
    expect(lastCall().url).toBe("/api/admin/migrate");
    expect(lastCall().init.method).toBe("POST");
    // `password`, not `sitePassword` or `code`: the backend's `MigrateBody` has exactly this one field.
    expect(lastBody()).toEqual({ password: "hunter2" });
  });

  it("sends the password verbatim, without trimming it", async () => {
    // A password is opaque bytes; trimming it would submit a different credential than the one typed.
    respondWith({ status: 200, body: JSON.stringify(ENROLLMENT) });
    await migrateLegacy(" pw ");
    expect(lastBody()).toEqual({ password: " pw " });
  });

  it("keeps a wrong password distinguishable by its code", async () => {
    respondWith({
      status: 401,
      body: JSON.stringify({ error: { code: "unauthorized", message: "旧口令错误" } }),
    });
    const error = (await migrateLegacy("nope").catch((reason: unknown) => reason)) as {
      code: string;
      message: string;
    };
    expect(error.code).toBe("unauthorized");
    expect(error.message).toBe("旧口令错误");
  });

  it("surfaces recovery_required when there is no legacy password to prove ownership with", async () => {
    // 403 `recovery_required` is the answer that names `one-go admin recovery`. The UI must be able to
    // read it apart from a plain refusal, because the recovery steps are completely different.
    respondWith({
      status: 403,
      body: JSON.stringify({
        error: {
          code: "recovery_required",
          message: "该实例没有旧口令，请在本机运行 one-go admin recovery 获取一次性恢复令牌",
        },
      }),
    });
    const error = (await migrateLegacy("").catch((reason: unknown) => reason)) as { code: string };
    expect(error.code).toBe("recovery_required");
  });
});

describe("recoverAdmin", () => {
  stubFetch();

  it("posts the one-time token to /api/admin/recover", async () => {
    respondWith({ status: 200, body: JSON.stringify(ENROLLMENT) });
    await expect(recoverAdmin("token-123")).resolves.toEqual(ENROLLMENT);
    expect(lastCall().url).toBe("/api/admin/recover");
    expect(lastCall().init.method).toBe("POST");
    expect(lastBody()).toEqual({ token: "token-123" });
  });

  it("reports a spent or expired token as unauthorized, with the backend's own message", async () => {
    respondWith({
      status: 401,
      body: JSON.stringify({ error: { code: "unauthorized", message: "恢复令牌无效或已过期" } }),
    });
    const error = (await recoverAdmin("stale").catch((reason: unknown) => reason)) as {
      code: string;
      message: string;
    };
    expect(error.code).toBe("unauthorized");
    expect(error.message).toBe("恢复令牌无效或已过期");
  });
});

describe("getAdminEnrollment", () => {
  stubFetch();

  it("reads the QR with a GET and no body", async () => {
    respondWith({ status: 200, body: JSON.stringify(ENROLLMENT) });
    await expect(getAdminEnrollment()).resolves.toEqual(ENROLLMENT);
    expect(lastCall().url).toBe("/api/admin/enrollment");
    expect(lastCall().init.method).toBeUndefined();
    expect(lastCall().init.body).toBeUndefined();
  });

  it("keeps enrollment_expired apart from unauthorized", async () => {
    // Both are 401, and the recovery differs: "start again" versus "you are not allowed here". A page
    // that could not tell them apart would tell a legitimate owner the wrong thing.
    respondWith({
      status: 401,
      body: JSON.stringify({ error: { code: "enrollment_expired", message: "绑定已过期，请重新开始" } }),
    });
    const error = (await getAdminEnrollment().catch((reason: unknown) => reason)) as { code: string };
    expect(error.code).toBe("enrollment_expired");
  });
});

describe("confirmAdminEnrollment", () => {
  stubFetch();

  it("posts the six digits to /api/admin/enrollment/confirm", async () => {
    respondWith({ status: 200, body: JSON.stringify({ ok: true }) });
    await expect(confirmAdminEnrollment("123456")).resolves.toEqual({ ok: true });
    expect(lastCall().url).toBe("/api/admin/enrollment/confirm");
    expect(lastCall().init.method).toBe("POST");
    expect(lastBody()).toEqual({ code: "123456" });
  });

  it("surfaces otp_replayed so the page can say 换一个新码 rather than 口令错误", async () => {
    respondWith({
      status: 401,
      body: JSON.stringify({ error: { code: "otp_replayed", message: "该动态码已使用，请稍后再试" } }),
    });
    const error = (await confirmAdminEnrollment("123456").catch((reason: unknown) => reason)) as {
      code: string;
      message: string;
    };
    expect(error.code).toBe("otp_replayed");
    expect(error.message).toBe("该动态码已使用，请稍后再试");
  });
});

describe("startOtpReset", () => {
  stubFetch();

  it("posts the current authenticator's code to /api/admin/otp/start", async () => {
    respondWith({ status: 200, body: JSON.stringify(ENROLLMENT) });
    await expect(startOtpReset("654321")).resolves.toEqual(ENROLLMENT);
    expect(lastCall().url).toBe("/api/admin/otp/start");
    expect(lastCall().init.method).toBe("POST");
    // `currentCode`: the code from the *existing* authenticator, which authorises the replacement.
    expect(lastBody()).toEqual({ currentCode: "654321" });
  });

  it("surfaces rate_limited, which is not a wrong code and must not read like one", async () => {
    respondWith({
      status: 429,
      body: JSON.stringify({ error: { code: "rate_limited", message: "尝试次数过多，请稍后再试" } }),
    });
    const error = (await startOtpReset("654321").catch((reason: unknown) => reason)) as {
      code: string;
      status: number;
    };
    expect(error.code).toBe("rate_limited");
    expect(error.status).toBe(429);
  });
});

describe("postAdminLogin", () => {
  stubFetch();

  it("posts the six-digit code to /api/login", async () => {
    respondWith({ status: 200, body: JSON.stringify({ ok: true }) });
    await expect(postAdminLogin("123456")).resolves.toEqual({ ok: true });
    expect(lastCall().url).toBe("/api/login");
    expect(lastCall().init.method).toBe("POST");
    // `code`, not `password`: there is no site password any more (spec §5.4).
    expect(lastBody()).toEqual({ code: "123456" });
  });

  it("keeps a wrong code distinguishable by its code", async () => {
    respondWith({
      status: 401,
      body: JSON.stringify({ error: { code: "unauthorized", message: "动态码错误" } }),
    });
    const error = (await postAdminLogin("000000").catch((reason: unknown) => reason)) as {
      code: string;
    };
    expect(error.code).toBe("unauthorized");
  });

  it("reports the backend's message when the instance has no authenticator yet", async () => {
    // A 400, not a 401: nothing to check the typed code against, and the answer is the wizard.
    respondWith({
      status: 400,
      body: JSON.stringify({ error: { code: "bad_request", message: "实例尚未初始化，请先完成初始化" } }),
    });
    const error = (await postAdminLogin("123456").catch((reason: unknown) => reason)) as {
      code: string;
      message: string;
    };
    expect(error.code).toBe("bad_request");
    expect(error.message).toBe("实例尚未初始化，请先完成初始化");
  });
});

describe("keepsQrOnFailure", () => {
  /**
   * The one decision a confirm failure makes: does the QR stay on screen?
   *
   * Getting it wrong in the `true` direction costs a failed retry and a `409` explanation. Getting it
   * wrong in the `false` direction costs the *enrollment*: the QR is the only on-screen copy of the new
   * secret, and neither `AdminSettings` (deliberately) nor a migration/recovery screen can ask the backend
   * to show it again without the pending record. So every code keeps it except the one that says the
   * record is already unrecoverable.
   */
  const cases: Array<[string, boolean, string]> = [
    ["unauthorized", true, "a wrong code on a live record, and also what a missing record answers"],
    ["otp_replayed", true, "the code was correct and its 30-second step was already spent"],
    ["enrollment_expired", false, "the record is gone, and no confirm can rescue it"],
    ["bad_request", true, "a code this page has no opinion about"],
    ["rate_limited", true, "the credential was not even looked at, so the record is untouched"],
    ["", true, "no code at all must still not destroy the only copy of the secret"],
    ["enrollment_expired_and_then_some", true, "only the exact code counts, not a lookalike"],
  ];

  for (const [code, keeps, why] of cases) {
    it(`${code === "" ? "(empty)" : code} → ${keeps ? "keep" : "drop"} — ${why}`, () => {
      expect(keepsQrOnFailure(code)).toBe(keeps);
    });
  }

  it("accepts the ambiguity in `unauthorized` and errs on the forgiving side", () => {
    /**
     * The backend answers a bare `401 unauthorized` for two different situations: a *wrong* code on a live
     * record (`ApiError::unauthorized("动态码错误")`, `src/web/api.rs`) and no live record at all. Nothing
     * on the wire separates them, so this predicate cannot either.
     *
     * The trade is not symmetric. Keeping the QR on a dead record costs one more failed confirm. Dropping
     * it on a live record costs the enrollment: the admin is left with 动态码错误, no QR, and a `409` on
     * every retry until the ~15-minute record expires. This test is the record of that choice, so a later
     * "simplification" back to an inline comparison has to argue with it.
     */
    expect(keepsQrOnFailure("unauthorized")).toBe(true);
  });
});
