import { createSignal, For, onMount, Show, type JSX } from "solid-js";
import { A } from "@solidjs/router";

import {
  AUTH_START_PATH,
  cancelSetup,
  confirmSetup,
  defaultSetupForm,
  getSetupQr,
  postSetup,
  setupPayloadFromForm,
  type SetupForm,
  type TenantChoice,
} from "../api/setup";
import { ApiError } from "../api/client";
import { EnrollmentForm } from "../components/EnrollmentForm";
import type { Config, Enrollment, StreamMode } from "../types";
import styles from "./SetupView.module.scss";

/** The select's options; anything else is a tenant id and goes through `custom`. */
const TENANT_CHOICES: Array<{ value: TenantChoice; label: string }> = [
  { value: "organizations", label: "organizations（工作/学校账户）" },
  { value: "consumers", label: "consumers（个人版 OneDrive）" },
  { value: "custom", label: "自定义（直接填租户 ID）" },
];

const STREAM_MODES: Array<{ value: StreamMode; label: string }> = [
  { value: "redirect", label: "redirect（微软直链，服务器零带宽）" },
  { value: "proxy", label: "proxy（经本服务器转发）" },
];

export interface SetupViewProps {
  /** The `/api/config` payload the App fetched. Only `authorized` is read: there is no prefill any more. */
  config: Config;
  /** Re-reads `/api/config` (and the session) in the parent, so the guard sees the new state. */
  refreshConfig: () => Promise<void>;
}

/** Hands the page over to the Microsoft sign-in; the backend answers with a 302 of its own. */
function toAuthorize(): void {
  location.href = AUTH_START_PATH;
}

/**
 * 首次设置向导 — the only screen an uninitialised instance shows.
 *
 * **Two phases** (spec §5.4, §6.3). `POST /api/setup` stages the Azure and site settings beside a fresh TOTP
 * secret and returns that secret's QR; nothing is committed until a six-digit code from the QR checks out
 * via `POST /api/setup/confirm`. That ordering is the fix for the first-run exposure window: between opening
 * the wizard and binding an authenticator the instance used to be fully configured and reachable with the
 * owner's own Azure credentials, and a wizard abandoned halfway left it half-configured with no way back.
 *
 * The form's starting values are built locally (`defaultSetupForm`), not prefilled from the server:
 * `/api/config` no longer carries an Azure prefill, and `/setup` is only reachable on an instance that has
 * never been configured, so the defaults *are* the state.
 *
 * There is no site password field. Access is the `publicAccess` switch the admin owns from `/admin`, and
 * `SetupBody` has no key for a password — a wizard that still posted one would be setting nothing at all.
 *
 * The QR is the only copy of the code, so a page refresh calls `getSetupQr()` and puts it back rather than
 * stranding the owner in front of a form whose next submit would 409. 重新填写 is the other escape, and it
 * goes through `DELETE /api/setup` — the only endpoint that can release the pending slot.
 */
export function SetupView(props: SetupViewProps): JSX.Element {
  const [form, setForm] = createSignal<SetupForm>(defaultSetupForm(location.origin));
  const [saving, setSaving] = createSignal(false);
  const [error, setError] = createSignal("");
  /** The staged enrollment: non-null means "show the QR instead of the form". */
  const [enrollment, setEnrollment] = createSignal<Enrollment | null>(null);
  /** Set once the code has been accepted; the drive still has to be authorised next. */
  const [confirmed, setConfirmed] = createSignal(false);

  /** Patch one field; the form is small enough that a spread beats a per-field setter. */
  function patch<K extends keyof SetupForm>(key: K, value: SetupForm[K]): void {
    setForm((current) => ({ ...current, [key]: value }));
  }

  function patchTenant<K extends keyof SetupForm["tenant"]>(key: K, value: SetupForm["tenant"][K]): void {
    setForm((current) => ({ ...current, tenant: { ...current.tenant, [key]: value } }));
  }

  /**
   * Picks up an enrollment this browser already started.
   *
   * A refresh, a second tab, or a come-back-later all land here with a live `onego_setup` cookie and no QR
   * on screen. `401 unauthorized` means there is nothing pending — the ordinary first visit — and
   * `401 enrollment_expired` means there *was* one and it timed out; both leave the form in place, and the
   * expired case says so rather than letting the owner retype everything in silence.
   */
  async function recoverPending(): Promise<void> {
    try {
      setEnrollment(await getSetupQr());
    } catch (reason: unknown) {
      if (reason instanceof ApiError && reason.code === "enrollment_expired") {
        setError("上一次绑定已过期，请重新填写设置。");
      }
    }
  }

  onMount(() => {
    void recoverPending();
  });

  async function submit(event: Event): Promise<void> {
    event.preventDefault();
    if (saving()) {
      return;
    }
    // The one check the form makes itself, and only because the backend makes it: an empty client id
    // cannot work. It is checked here rather than with a `required` attribute so the message is the
    // backend's own Chinese copy — a native validation tooltip comes out in the browser's language.
    if (form().clientId.trim() === "") {
      setError("Client ID 不能为空");
      return;
    }
    setSaving(true);
    setError("");
    try {
      setEnrollment(await postSetup(setupPayloadFromForm(form())));
      // The parent owns the config signal and the landing guard; re-reading it here keeps the shell in
      // step even though nothing has been committed yet.
      await props.refreshConfig();
    } catch (reason: unknown) {
      setError(describe(reason, "保存失败，请重试"));
      // A record already exists for this browser: show it instead of a 409 the owner cannot act on. The
      // "message says 重新填写" branch is what a cookie-less duplicate looks like, and there is nothing to
      // show then.
      if (reason instanceof ApiError && reason.code === "enrollment_in_progress") {
        await recoverPending();
      }
    } finally {
      setSaving(false);
    }
  }

  /**
   * Confirms the staged enrollment, then re-reads the config.
   *
   * A failed confirm keeps the QR on screen — the code was wrong, not the enrollment — except for an
   * expired one, which no confirm can rescue. The whole batch (settings, secret, session version, the
   * pending record's removal) commits at once, so success is also the moment this page stops being the
   * wizard: `refreshConfig` re-runs the guard, which moves the owner on to the Microsoft sign-in or the
   * browser.
   */
  async function confirm(code: string): Promise<void> {
    setSaving(true);
    setError("");
    try {
      await confirmSetup(code);
      setEnrollment(null);
      setConfirmed(true);
      await props.refreshConfig();
    } catch (reason: unknown) {
      setError(describe(reason, "确认失败，请重试"));
      if (reason instanceof ApiError && (reason.code === "enrollment_expired" || reason.code === "unauthorized")) {
        setEnrollment(null);
      }
    } finally {
      setSaving(false);
    }
  }

  /**
   * 重新填写 — drops the pending record so the settings can be staged again.
   *
   * `DELETE /api/setup` is the only endpoint that can release the slot. If it fails the pending record is
   * still there, so the QR stays on screen: hiding it would leave the owner with a form whose every submit
   * answers `409 enrollment_in_progress` for no visible reason.
   */
  async function startOver(): Promise<void> {
    if (saving()) {
      return;
    }
    setSaving(true);
    setError("");
    try {
      await cancelSetup();
      setEnrollment(null);
      setConfirmed(false);
    } catch (reason: unknown) {
      setError(describe(reason, "取消失败，请重试"));
    } finally {
      setSaving(false);
    }
  }

  return (
    <main class={styles.page}>
      <div class={styles.card}>
        <h1 class={styles.title}>初始化 —— 连接到你的 OneDrive</h1>
        <p class={styles.subtitle}>
          {enrollment() === null
            ? "填写 Azure 应用注册的凭据，保存后绑定管理员认证器。"
            : "最后一步：绑定管理员认证器。"}
        </p>

        <Show
          when={enrollment() === null}
          fallback={
            <Show when={enrollment()}>
              {(pending) => (
                <EnrollmentForm
                  enrollment={pending()}
                  busy={saving()}
                  error={error()}
                  onConfirm={confirm}
                  onCancel={startOver}
                />
              )}
            </Show>
          }
        >
          <form class={styles.form} onSubmit={submit}>
            <div class={styles.field}>
              <label class={styles.label} for="redirectUri">
                回调地址
              </label>
              <input
                id="redirectUri"
                class={`${styles.input} ${styles.mono}`}
                type="text"
                value={form().redirectUri}
                onInput={(event) => patch("redirectUri", event.currentTarget.value)}
                autocomplete="off"
                spellcheck={false}
              />
              <p class={styles.hint}>
                先到 Azure 应用注册登记，把下面这个地址原样填进"重定向 URI"，否则微软会拒绝授权。
              </p>
            </div>

            <div class={styles.row}>
              <div class={styles.field}>
                <label class={styles.label} for="tenant">
                  tenant
                </label>
                <select
                  id="tenant"
                  class={styles.select}
                  value={form().tenant.choice}
                  onChange={(event) => patchTenant("choice", event.currentTarget.value as TenantChoice)}
                >
                  <For each={TENANT_CHOICES}>
                    {(choice) => <option value={choice.value}>{choice.label}</option>}
                  </For>
                </select>
                <Show when={form().tenant.choice === "custom"}>
                  <input
                    class={`${styles.input} ${styles.mono}`}
                    type="text"
                    placeholder="contoso.onmicrosoft.com"
                    value={form().tenant.custom}
                    onInput={(event) => patchTenant("custom", event.currentTarget.value)}
                    autocomplete="off"
                    aria-label="租户 ID"
                  />
                </Show>
              </div>

              <div class={styles.field}>
                <label class={styles.label} for="streamMode">
                  播放模式
                </label>
                <select
                  id="streamMode"
                  class={styles.select}
                  value={form().streamMode}
                  onChange={(event) => patch("streamMode", event.currentTarget.value as StreamMode)}
                >
                  <For each={STREAM_MODES}>
                    {(mode) => <option value={mode.value}>{mode.label}</option>}
                  </For>
                </select>
              </div>
            </div>

            <div class={styles.field}>
              <label class={styles.label} for="clientId">
                client_id
              </label>
              <input
                id="clientId"
                class={`${styles.input} ${styles.mono}`}
                type="text"
                value={form().clientId}
                onInput={(event) => {
                  patch("clientId", event.currentTarget.value);
                  // Clear the "cannot be empty" message as soon as the reason for it is gone.
                  if (event.currentTarget.value.trim() !== "") {
                    setError("");
                  }
                }}
                autocomplete="off"
                spellcheck={false}
              />
            </div>

            <div class={styles.field}>
              <label class={styles.label} for="clientSecret">
                client_secret
              </label>
              <input
                id="clientSecret"
                class={`${styles.input} ${styles.mono}`}
                type="password"
                value={form().clientSecret}
                onInput={(event) => patch("clientSecret", event.currentTarget.value)}
                autocomplete="new-password"
                placeholder="Azure 应用注册里的密钥值"
              />
              <p class={styles.hint}>
                密钥不会回显，保存后只会显示"已保存"。留空表示保持已保存的那个。
              </p>
            </div>

            <div class={styles.row}>
              <div class={styles.field}>
                <label class={styles.label} for="siteTitle">
                  站点标题
                </label>
                <input
                  id="siteTitle"
                  class={styles.input}
                  type="text"
                  value={form().siteTitle}
                  onInput={(event) => patch("siteTitle", event.currentTarget.value)}
                />
              </div>

              <div class={styles.field}>
                <label class={styles.label} for="siteLogo">
                  站点 Logo
                  <span class={styles.optional}>（可选）</span>
                </label>
                <input
                  id="siteLogo"
                  class={styles.input}
                  type="text"
                  value={form().siteLogo}
                  onInput={(event) => patch("siteLogo", event.currentTarget.value)}
                  placeholder="一个 emoji，或图片地址"
                />
              </div>
            </div>

            {/*
             * What the visitor-facing switch will be, stated here because the wizard cannot ask: setup
             * stages `publicAccess = true` unconditionally (spec §5.4), so the owner should learn that from
             * the page they are on rather than from a stranger browsing their drive.
             */}
            <p class={styles.hint}>
              初始化后站点默认公开可读。绑定完成后到
              <A class={styles.linkInline} href="/admin">
                管理页
              </A>
              可以关闭公开访问，只允许管理员登录后浏览。
            </p>

            <Show when={error() !== ""}>
              <div class={styles.error} role="alert">
                {error()}
              </div>
            </Show>

            <div class={styles.actions}>
              <button class={styles.submit} type="submit" disabled={saving()}>
                {saving() ? "保存中…" : "保存并绑定认证器"}
              </button>
            </div>
          </form>
        </Show>

        {/*
         * Reached only when the guard has not moved the owner on: the enrollment committed, so the instance
         * is configured and the wizard is closed — but there is still no refresh token, and only a browser
         * round trip to Microsoft can produce one.
         */}
        <Show when={confirmed() && !props.config.authorized}>
          <div class={styles.saved}>
            <p class={styles.savedTitle}>设置已保存，管理员认证器已绑定</p>
            <p class={styles.savedText}>下一步：用微软账号授权，读取你的 OneDrive 文件。</p>
            <div>
              <button class={styles.authorize} type="button" onClick={toAuthorize}>
                登录 Microsoft
              </button>
            </div>
          </div>
        </Show>
      </div>
    </main>
  );
}

/**
 * The message a failed setup call should show.
 *
 * Branching on `code`, never on the message. Two codes earn their own words because the backend's are
 * about the *record* rather than the request, and the owner's next action is different in each case:
 * `otp_replayed` means the code was right and already spent, so retrying the same one can only fail again;
 * `enrollment_expired` means there is nothing left to confirm.
 */
function describe(reason: unknown, fallback: string): string {
  if (reason instanceof ApiError) {
    if (reason.code === "otp_replayed") {
      return "这个动态码刚刚已经用过，等认证器显示下一个再试。";
    }
    return reason.message === "" ? fallback : reason.message;
  }
  return fallback;
}
