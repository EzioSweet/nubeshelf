import { createSignal, For, Show, type JSX } from "solid-js";

import {
  AUTH_START_PATH,
  setupFormFromPrefill,
  setupPayloadFromForm,
  postSetup,
  type SetupForm,
  type TenantChoice,
} from "../api/setup";
import { ApiError } from "../api/client";
import type { Config, StreamMode } from "../types";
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
  /** The `/api/config` payload the App fetched; its `prefill` seeds the form. */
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
 * Azure credentials, the site title and the optional site password, submitted as one
 * `POST /api/setup`. The payload always carries every field: the backend writes the whole settings
 * struct and defaults anything missing, so a partial body would silently blank a setting (see
 * `setupPayloadFromForm`).
 *
 * Once saved, the wizard does not celebrate: if the drive is still unauthorised it offers the
 * Microsoft sign-in, which is the only way past `setupRequired`.
 */
export function SetupView(props: SetupViewProps): JSX.Element {
  const [form, setForm] = createSignal<SetupForm>(
    setupFormFromPrefill(props.config.prefill, location.origin),
  );
  const [saving, setSaving] = createSignal(false);
  const [error, setError] = createSignal("");
  const [saved, setSaved] = createSignal(false);

  /** Patch one field; the form is small enough that a spread beats a per-field setter. */
  function patch<K extends keyof SetupForm>(key: K, value: SetupForm[K]): void {
    setForm((current) => ({ ...current, [key]: value }));
  }

  function patchTenant<K extends keyof SetupForm["tenant"]>(key: K, value: SetupForm["tenant"][K]): void {
    setForm((current) => ({ ...current, tenant: { ...current.tenant, [key]: value } }));
  }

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
      await postSetup(setupPayloadFromForm(form()));
      setSaved(true);
      // The parent owns the config signal and the landing guard; saving must re-read it, both so the
      // wizard learns whether the drive is authorised and so a finished setup moves the visitor on.
      await props.refreshConfig();
    } catch (reason: unknown) {
      setSaved(false);
      setError(reason instanceof ApiError ? reason.message : "保存失败，请重试");
    } finally {
      setSaving(false);
    }
  }

  return (
    <main class={styles.page}>
      <div class={styles.card}>
        <h1 class={styles.title}>初始化 —— 连接到你的 OneDrive</h1>
        <p class={styles.subtitle}>填写 Azure 应用注册的凭据，保存后用微软账号授权。</p>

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
              autocomplete="off"
              placeholder={props.config.prefill.hasClientSecret ? "已保存，留空则保持不变" : ""}
            />
            <Show when={props.config.prefill.hasClientSecret}>
              <p class={styles.hint}>密钥不会回显；留空表示沿用已保存的那个。</p>
            </Show>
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

          <div class={styles.field}>
            <label class={styles.label} for="sitePassword">
              站点口令
              <span class={styles.optional}>（可选）</span>
            </label>
            <input
              id="sitePassword"
              class={styles.input}
              type="password"
              value={form().sitePassword}
              onInput={(event) => patch("sitePassword", event.currentTarget.value)}
              autocomplete="new-password"
              placeholder="留空则不设口令"
            />
            <p class={styles.hint}>
              设了口令，访问网盘任何页面都要先登录；公网部署强烈建议设置。留空则不设口令，本向导在初始化完成后即关闭，但站点任何人都可访问。
            </p>
          </div>

          <Show when={error() !== ""}>
            <div class={styles.error} role="alert">
              {error()}
            </div>
          </Show>

          <div class={styles.actions}>
            <button class={styles.submit} type="submit" disabled={saving()}>
              {saving() ? "保存中…" : "保存"}
            </button>
          </div>
        </form>

        <Show when={saved() && !props.config.authorized}>
          <div class={styles.saved}>
            <p class={styles.savedTitle}>设置已保存</p>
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
