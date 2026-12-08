/**
 * The only place the frontend talks HTTP.
 *
 * Everything is same-origin: the SPA is served by the same binary that answers these calls, so
 * there is no base URL to configure and no CORS. The dev server proxies `/api` to the backend.
 */

import type { Config, MeResponse } from "../types";

/** A query value; `undefined`, `null` and `""` mean "leave the parameter out". */
export type QueryValue = string | number | boolean | null | undefined;

/**
 * Builds a same-origin API URL with an encoded query.
 *
 * `URLSearchParams` percent-encodes `#`, `%`, `+` and non-ASCII, and writes a space as `+` — which
 * is what the backend's query decoder expects, so a name like `相册/100% #1.mp4` survives the trip.
 */
export function apiUrl(path: string, params?: Record<string, QueryValue>): string {
  if (!params) {
    return path;
  }
  const query = new URLSearchParams();
  for (const [key, value] of Object.entries(params)) {
    if (value === undefined || value === null || value === "") {
      continue;
    }
    query.set(key, String(value));
  }
  const search = query.toString();
  return search === "" ? path : `${path}?${search}`;
}

/**
 * The closed set of `code` values the backend emits — see the `ApiError::new` call sites in
 * `src/web/api.rs`. The UI branches on these literals, so the union is what makes a typo like
 * `"reathorize"` a compile error instead of a silent fallthrough to a generic message.
 *
 * The enrollment and authentication codes are the ones this task added, and each exists because the
 * recovery differs from every other refusal:
 *
 * - `enrollment_expired` (401) — the caller *did* hold a valid enrollment cookie and ran out of time,
 *   so the answer is "start again", not "you are not allowed here".
 * - `enrollment_in_progress` (409) — another enrollment is live and it is not this caller's to replace.
 * - `otp_replayed` (401) — the code is *correct* but its 30-second step is already spent, so telling the
 *   user it is wrong sends a confident person back to retype a number that is right.
 * - `rate_limited` (429) — the credential was not even looked at; the client must back off.
 * - `recovery_required` (403) — the instance has no credential left to prove ownership with, and the
 *   route out is the local `one-go admin recovery` command.
 * - `unconfigured` (503) — the instance holds no OneDrive authorization at all (`graph_error`'s
 *   `NotConfigured` arm). It is *not* `upstream`: that code is every 5xx, including the ones a retry
 *   fixes, so telling the two apart on the wire is what lets the browser offer 重试 for a throttle and
 *   name the administrator for a missing token.
 *
 * `forbidden` and `conflict` are the status-derived fallbacks for a refusal the backend sends with a
 * code this union does not enumerate; they are here so a `switch` over the set stays exhaustive.
 */
export type ApiErrorCode =
  | "unauthorized"
  | "locked"
  | "not_found"
  | "upstream"
  | "internal"
  | "too_large"
  | "bad_request"
  | "reauthorize"
  | "unconfigured"
  | "forbidden"
  | "conflict"
  | "otp_replayed"
  | "rate_limited"
  | "enrollment_expired"
  | "enrollment_in_progress"
  | "recovery_required";

/**
 * An API failure, carrying what the UI needs to react: the backend's `code`, its human-readable
 * `message`, and the HTTP `status`.
 *
 * `code` is the stable field — a 401 and a 403 both mean "not allowed" and share the code
 * `unauthorized`, while a locked directory is a 403 whose code is `locked`. Branch on `code`.
 *
 * `ApiErrorCode | (string & {})` narrows the known codes for autocomplete and exhaustiveness while
 * still accepting anything the server actually sent: the `string & {}` arm keeps an unlisted code as
 * a plain string rather than collapsing it, so a code added on the backend side of a version skew
 * still reaches the UI verbatim instead of being rewritten.
 */
export class ApiError extends Error {
  readonly code: ApiErrorCode | (string & {});
  readonly status: number;

  constructor(code: ApiErrorCode | (string & {}), message: string, status: number) {
    super(message);
    this.name = "ApiError";
    this.code = code;
    this.status = status;
  }
}

/** The codes the backend can emit, and the fallback for a status it never sends itself. */
const CODE_BY_STATUS: Record<number, ApiErrorCode> = {
  400: "bad_request",
  401: "unauthorized",
  403: "unauthorized",
  404: "not_found",
  413: "too_large",
  500: "internal",
  502: "upstream",
  // Deliberately the *codeless* reading of a 503: a reverse proxy's error page says nothing about
  // OneDrive, and "retry" is the right advice for it. The backend's own 503 carries the `unconfigured`
  // code in its envelope, and `toApiError` prefers the server's code over this map.
  503: "upstream",
};

function codeForStatus(status: number): ApiErrorCode {
  const known = CODE_BY_STATUS[status];
  if (known) {
    return known;
  }
  return status >= 400 && status < 500 ? "bad_request" : "internal";
}

function describe(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause);
}

/**
 * Reads an error response into an `ApiError`, whatever the body happens to contain.
 *
 * A proxy in front of the app can answer with an HTML error page, an empty body, or JSON of some
 * other shape; none of those may escape as a parse error, because every caller would then have to
 * guard against a failure that is not an `ApiError`.
 */
async function toApiError(response: Response): Promise<ApiError> {
  const status = response.status;
  let code: ApiErrorCode | (string & {}) = codeForStatus(status);
  let message = `请求失败（${status}）`;
  try {
    const body: unknown = await response.json();
    if (isErrorEnvelope(body)) {
      const error = body.error;
      if (typeof error.code === "string" && error.code !== "") {
        code = error.code;
      }
      if (typeof error.message === "string" && error.message !== "") {
        message = error.message;
      }
    }
  } catch {
    // Not JSON — keep the status-derived code and the generic message.
  }
  return new ApiError(code, message, status);
}

function isErrorEnvelope(body: unknown): body is { error: { code?: unknown; message?: unknown } } {
  return (
    typeof body === "object" &&
    body !== null &&
    typeof (body as { error?: unknown }).error === "object" &&
    (body as { error: unknown }).error !== null
  );
}

/**
 * The transport half of every call: fetch it, and turn *any* failure into an `ApiError`.
 *
 * This is the single place a request is issued, on purpose. A cookie policy, a timeout, a global
 * header, a retry — the things a transport grows over time — have exactly one home, so no endpoint can
 * be left behind with different behaviour. Both `request` (JSON) and `requestText` (a body that is not
 * JSON) read their answer through here, and a caller therefore never has to learn a second failure
 * shape: a transport failure is `upstream` with the same Chinese message, and a non-2xx answer is the
 * backend's own envelope whatever the body's final form turns out to be.
 *
 * The response returned here is `ok`; reading its body is the caller's business, because that is the
 * one part where the endpoints genuinely differ.
 */
async function send(path: string, init?: RequestInit): Promise<Response> {
  let response: Response;
  try {
    response = await fetch(path, { credentials: "same-origin", ...init });
  } catch (cause) {
    throw new ApiError("upstream", `网络请求失败：${describe(cause)}`, 0);
  }

  if (!response.ok) {
    throw await toApiError(response);
  }
  return response;
}

/**
 * Issues a request and parses the JSON body.
 *
 * Sends `credentials: "same-origin"` so the session cookie rides along on every call, and throws an
 * `ApiError` for any non-2xx answer (401 included) or a transport failure. A 204 — or any empty
 * body — resolves to `null`.
 */
export async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const headers = new Headers(init?.headers);
  if (init?.body !== undefined && !headers.has("content-type")) {
    headers.set("content-type", "application/json");
  }

  const response = await send(path, { ...init, headers });

  if (response.status === 204) {
    return null as T;
  }
  const text = await response.text();
  if (text === "") {
    return null as T;
  }
  try {
    return JSON.parse(text) as T;
  } catch (cause) {
    throw new ApiError("internal", `响应解析失败：${describe(cause)}`, response.status);
  }
}

/**
 * Issues a request and returns the body as **text**.
 *
 * The sibling of `request` for an endpoint whose answer is not JSON — today that is `/api/raw`, which
 * sends the file's bytes as `text/plain`. It shares `send` with `request` rather than copying it, so
 * the cookie policy and the error envelope are literally the same code: a 413 or a `locked` 403 cannot
 * drift into a second failure shape for one endpoint.
 */
export async function requestText(path: string, init?: RequestInit): Promise<string> {
  const response = await send(path, init);
  return response.text();
}

/** `GET /api/config`: the site's public shape, and the input to the landing decision. */
export function getConfig(): Promise<Config> {
  return request<Config>("/api/config");
}

/**
 * `GET /api/me`: whether this browser holds a valid session, and whether one is needed.
 *
 * Public like `/api/config` — it answers 200 with `authenticated: false` rather than 401, so the
 * landing guard can call it before anyone has credentials. The other half of the guard's input.
 */
export function getMe(): Promise<MeResponse> {
  return request<MeResponse>("/api/me");
}
