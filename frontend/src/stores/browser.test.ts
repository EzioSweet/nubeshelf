import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { createBrowserStore, describeFailure, failureState, listState, type BrowserState } from "./browser";
import { ApiError } from "../api/client";
import type { Item, ListResponse } from "../types";

function item(name: string, overrides: Partial<Item> = {}): Item {
  return { id: name, name, kind: "file", size: null, modified: null, progress: null, ...overrides };
}

function response(overrides: Partial<ListResponse> = {}): ListResponse {
  return { path: "/", locked: false, lockedAt: null, truncated: false, items: [], ...overrides };
}

/** The state a store starts from, spelled out once so each case changes only what it asserts on. */
function state(overrides: Partial<BrowserState> = {}): BrowserState {
  return {
    path: "/",
    items: [],
    truncated: false,
    loading: false,
    error: "",
    failure: null,
    lockedAt: null,
    ...overrides,
  };
}

describe("listState", () => {
  it("maps an ordinary listing onto the store shape", () => {
    // The items come out sorted (folder first), which is what `listState`'s default sort does.
    const items = [item("相册", { kind: "folder" }), item("a.png")];
    expect(listState(response({ path: "/相册", items, truncated: true }), "/相册", "name", "asc")).toEqual(
      state({ path: "/相册", items, truncated: true }),
    );
  });

  it("clears the lock prompt as soon as an open directory comes back", () => {
    // A stale `lockedAt` would reopen the modal over a directory that is now readable.
    const next = listState(response({ path: "/a", items: [item("b.txt")] }), "/a");
    expect(next.lockedAt).toBeNull();
    expect(next.error).toBe("");
    expect(next.loading).toBe(false);
  });

  it("keeps the items empty and names the locked ancestor when the response is locked", () => {
    // The backend answers 200 with `locked` and no items; the modal needs `lockedAt`, nothing else.
    const next = listState(response({ path: "/a/b", locked: true, lockedAt: "/a" }), "/a/b");
    expect(next).toEqual(state({ path: "/a/b", lockedAt: "/a" }));
    expect(next.items).toEqual([]);
  });

  it("keeps the path the visitor navigated, not the server's normalised echo", () => {
    // `normalize_path` lowercases, so the echo of `/相册/Photos` is `/相册/photos` — showing that would
    // contradict the card just clicked. The requested path carries the real case.
    expect(listState(response({ path: "/相册/photos" }), "/相册/Photos").path).toBe("/相册/Photos");
  });

  it("spells the locked ancestor the way the visitor's path spells it", () => {
    // The server answers `lockedAt` normalised (`/myphotos`); the modal must name `MyPhotos`, the
    // folder the card showed. Otherwise the dialog points at a directory that is not on screen.
    const next = listState(response({ path: "/myphotos/2024", locked: true, lockedAt: "/myphotos" }), "/MyPhotos/2024");
    expect(next.lockedAt).toBe("/MyPhotos");
  });

  it("sorts the items it hands over, so a refresh cannot change the order on its own", () => {
    const next = listState(
      response({ items: [item("b.png"), item("视频", { kind: "folder" }), item("a.png")] }),
      "/",
      "name",
      "asc",
    );
    expect(next.items.map((entry) => entry.name)).toEqual(["视频", "a.png", "b.png"]);
  });
});

describe("describeFailure", () => {
  it("calls an expired site session a login problem", () => {
    // 401 from /api/list when a site password is set and the cookie died.
    const failure = describeFailure(new ApiError("unauthorized", "请先登录", 401));
    expect(failure.kind).toBe("login");
    expect(failure.message).toBe("请先登录");
  });

  it("calls a dead drive token a re-authorization problem, never a server bug", () => {
    const failure = describeFailure(new ApiError("reauthorize", "OneDrive 授权已失效，请重新授权", 500));
    expect(failure.kind).toBe("reauthorize");
    expect(failure.message).toContain("重新授权");
  });

  it("calls a network failure a generic one, and keeps the reason", () => {
    const failure = describeFailure(new ApiError("upstream", "网络请求失败：Failed to fetch", 0));
    expect(failure.kind).toBe("generic");
    expect(failure.message).toContain("网络");
  });

  it("falls back to copy when the server sent no message", () => {
    const failure = describeFailure(new ApiError("internal", "", 500));
    expect(failure.kind).toBe("generic");
    expect(failure.message).not.toBe("");
  });

  it("treats a non-ApiError as a generic failure", () => {
    expect(describeFailure(new TypeError("boom")).kind).toBe("generic");
    expect(describeFailure("nope").message).not.toBe("");
  });

  it("sends a missing OneDrive authorization to the administrator, not to a retry", () => {
    // 503 `unconfigured` is `graph_error`'s arm for `GraphError::NotConfigured`: the store holds no
    // OneDrive token, so nothing was even asked of Graph. No visitor gesture grants an OAuth token —
    // only the admin can — so this state is not retryable.
    const failure = describeFailure(new ApiError("unconfigured", "OneDrive 尚未授权", 503));
    expect(failure.kind).toBe("unconfigured");
    expect(failure.message).toBe("OneDrive 尚未授权");
  });

  it("keeps a real upstream failure retryable, so a throttled drive is not called unconfigured", () => {
    // `upstream` is the code for *every* 5xx, not just the missing-token arm: `graph_error`'s
    // `Upstream(detail)` covers Graph throttling and Graph 5xx (502), and `CODE_BY_STATUS` also derives
    // it for a proxy's non-JSON 502/503 page. Branching this on the status instead of the code told a
    // visitor whose drive was merely rate-limited that no OneDrive was connected, offered only /admin,
    // and tore down a `?preview=` a retry would have restored.
    for (const status of [502, 503]) {
      const failure = describeFailure(new ApiError("upstream", "上游请求失败：graph returned 429", status));
      expect(failure.kind).toBe("generic");
    }
  });

  it("keeps a transport failure retryable, though it shares the upstream code", () => {
    // `send` in api/client.ts raises `upstream` with status 0 when the request never reached a server.
    expect(describeFailure(new ApiError("upstream", "网络请求失败：Failed to fetch", 0)).kind).toBe("generic");
  });
});

describe("failureState", () => {
  it("keeps the attempted path so the breadcrumb still says where the user was going", () => {
    expect(failureState("/相册/2024", describeFailure(new ApiError("not_found", "资源不存在", 404)))).toEqual(
      state({ path: "/相册/2024", error: "资源不存在", failure: "generic" }),
    );
  });

  it("drops the items rather than leaving a stale listing on screen", () => {
    const next = failureState("/a", describeFailure(new ApiError("upstream", "上游请求失败", 502)));
    expect(next.items).toEqual([]);
    expect(next.truncated).toBe(false);
  });
});

describe("createBrowserStore", () => {
  beforeEach(() => {
    vi.stubGlobal("fetch", vi.fn());
  });
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  function respond(body: unknown, status = 200): void {
    vi.mocked(fetch).mockResolvedValue(
      new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } }),
    );
  }

  it("loads a directory into the store", async () => {
    respond(response({ path: "/相册", items: [item("a.png")] }));
    const store = createBrowserStore();
    await store.load("/相册");
    expect(store.state.path).toBe("/相册");
    expect(store.state.items.map((entry) => entry.name)).toEqual(["a.png"]);
    expect(store.state.loading).toBe(false);
    expect(store.state.error).toBe("");
  });

  it("is loading while the request is in flight", async () => {
    let release: ((value: Response) => void) | undefined;
    vi.mocked(fetch).mockReturnValue(
      new Promise<Response>((resolve) => {
        release = resolve;
      }),
    );
    const store = createBrowserStore();
    const pending = store.load("/相册");
    expect(store.state.loading).toBe(true);
    release?.(
      new Response(JSON.stringify(response({ path: "/相册" })), {
        status: 200,
        headers: { "content-type": "application/json" },
      }),
    );
    await pending;
    expect(store.state.loading).toBe(false);
  });

  it("sets lockedAt and clears items on a locked response", async () => {
    respond(response({ path: "/a/b", locked: true, lockedAt: "/a" }));
    const store = createBrowserStore();
    await store.load("/a/b");
    expect(store.state.lockedAt).toBe("/a");
    expect(store.state.items).toEqual([]);
    // A lock is not an error: nothing went wrong, the directory simply wants a password.
    expect(store.state.error).toBe("");
  });

  it("keeps the path the user asked for while the lock modal covers it", async () => {
    respond(response({ path: "/a/b", locked: true, lockedAt: "/a" }));
    const store = createBrowserStore();
    await store.load("/a/b");
    expect(store.state.path).toBe("/a/b");
  });

  it("records a 401 as a login failure", async () => {
    respond({ error: { code: "unauthorized", message: "请先登录" } }, 401);
    const store = createBrowserStore();
    await store.load("/相册");
    expect(store.state.error).toBe("请先登录");
    expect(store.state.failure).toBe("login");
  });

  it("records a dead drive token as a re-authorization failure", async () => {
    respond({ error: { code: "reauthorize", message: "OneDrive 授权已失效，请重新授权" } }, 500);
    const store = createBrowserStore();
    await store.load("/相册");
    expect(store.state.failure).toBe("reauthorize");
  });

  it("lets the newest request win when two are in flight", async () => {
    const queue: Array<(value: Response) => void> = [];
    // A fresh promise per call: two loads must not share one resolver, or the second never starts.
    vi.mocked(fetch).mockImplementation(() => {
      return new Promise<Response>((resolve) => {
        queue.push(resolve);
      });
    });
    const store = createBrowserStore();
    const first = store.load("/慢");
    const second = store.load("/快");
    // Answer them out of order: the late reply to the first request must not overwrite the second.
    queue[1]!(new Response(JSON.stringify(response({ path: "/快", items: [item("b.png")] })), { status: 200 }));
    await second;
    queue[0]!(new Response(JSON.stringify(response({ path: "/慢", items: [item("a.png")] })), { status: 200 }));
    await first;
    expect(store.state.path).toBe("/快");
    expect(store.state.loading).toBe(false);
  });

  it("re-sorts the cached items when the sort changes, without refetching", async () => {
    respond(response({ path: "/", items: [item("b.png"), item("a.png")] }));
    const store = createBrowserStore();
    await store.load("/");
    store.setSort("name", "desc");
    expect(store.state.items.map((entry) => entry.name)).toEqual(["b.png", "a.png"]);
    expect(fetch).toHaveBeenCalledTimes(1);
  });

  it("unlocks the ancestor and reloads the path that was asked for", async () => {
    respond(response({ path: "/a/b", locked: true, lockedAt: "/a" }));
    const store = createBrowserStore();
    await store.load("/a/b");
    expect(store.state.lockedAt).toBe("/a");

    respond({ path: "/a" });
    const unlockedPath = await store.unlock("/a", "hunter2");
    expect(unlockedPath).toBe("/a");
    // The unlock call, then the reload of the original path — and the lock prompt is gone.
    expect(store.state.lockedAt).toBeNull();
    expect(store.state.path).toBe("/a/b");
  });

  it("answers an unlock with the visitor's spelling of the directory", async () => {
    // The server resolves and echoes `/myphotos`; the folder on screen is `MyPhotos`.
    respond(response({ path: "/myphotos/2024", locked: true, lockedAt: "/myphotos" }));
    const store = createBrowserStore();
    await store.load("/MyPhotos/2024");

    respond({ path: "/myphotos" });
    expect(await store.unlock("/MyPhotos", "pw")).toBe("/MyPhotos");
  });

  it("leaves the lock in place when the password is wrong", async () => {
    respond(response({ path: "/a/b", locked: true, lockedAt: "/a" }));
    const store = createBrowserStore();
    await store.load("/a/b");

    respond({ error: { code: "unauthorized", message: "密码错误" } }, 403);
    await expect(store.unlock("/a", "nope")).rejects.toBeInstanceOf(ApiError);
    expect(store.state.lockedAt).toBe("/a");
    expect(store.state.error).toBe("");
  });
});
