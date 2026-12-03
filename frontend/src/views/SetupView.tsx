import { createMemo, createSignal, For, Show, type JSX } from "solid-js";
import { A } from "@solidjs/router";

import {
  AUTH_START_PATH,
  setupFormFromPrefill,
  setupPayloadFromForm,
  setupSubmitBlockers,
  postSetup,
  type SetupForm,
  type SetupSubmitBlocker,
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
 * Microsoft sign-in, which is the only way past `authorized: false`.
 */
export function SetupView(props: SetupViewProps): JSX.Element {
  const [form, setForm] = createSignal<SetupForm>(
    setupFormFromPrefill(props.config.prefill, location.origin),
  );
  const [saving, setSaving] = createSignal(false);
  const [error, setError] = createSignal("");
  const [saved, setSaved] = createSignal(false);
  /**
   * One tick per destructive default, and both start unticked.
   *
   * A record rather than two booleans so `submit` can refuse on "any blocker left unticked" — a form
   * that grew a third destructive field would fail closed instead of silently shipping it unguarded.
   */
  const [confirmed, setConfirmed] = createSignal<Record<SetupSubmitBlocker, boolean>>({
    clearsClientSecret: false,
    clearsSitePassword: false,
  });

  /** How the wizard names each clear, in the tick and in the refusal message. */
  const BLOCKER_COPY: Record<SetupSubmitBlocker, { what: string; fix: string }> = {
    clearsClientSecret: {
      what: "已保存的 client_secret",
      fix: "请勾选密钥下方的确认框，或先填入新密钥。",
    },
    clearsSitePassword: {
      what: "已保存的站点口令（之后任何人都能访问本站点）",
      fix: "请勾选口令下方的确认框，或先填入新口令。",
    },
  };

  /**
   * Which stored secrets saving right now would overwrite with nothing.
   *
   * `POST /api/setup` writes both verbatim (unlike `PUT /api/settings`, which keeps a stored value
   * when the submitted one is empty), and both fields are always blank on load because neither is
   * ever echoed back. So the harmless-looking "edit the title, save" path is the destructive one,
   * and it needs a tick rather than the user's guess. The decision itself is `setupSubmitBlockers`;
   * `siteAuthRequired` is the flag that makes the password case detectable at all.
   */
  const blockers = createMemo(() =>
    setupSubmitBlockers(form(), props.config.prefill, props.config.siteAuthRequired),
  );

  /** True when saving would clear the stored `client_secret` and that has not been ticked. */
  const clearsSecret = createMemo(() => blockers().includes("clearsClientSecret"));

  /** True when saving would clear the stored site password. */
  const clearsPassword = createMemo(() => blockers().includes("clearsSitePassword"));

  /** Patch one field; the form is small enough that a spread beats a per-field setter. */
  function patch<K extends keyof SetupForm>(key: K, value: SetupForm[K]): void {
    setForm((current) => ({ ...current, [key]: value }));
    // Editing one of the two secret fields changes what a submit would do, so the confirmation given
    // for the previous state must not authorise the next one — including clearing the field back to
    // blank. The title and the logo cannot clear anything, so they leave the ticks alone.
    if (key === "clientSecret") {
      setConfirmed((current) => ({ ...current, clearsClientSecret: false }));
    }
    if (key === "sitePassword") {
      setConfirmed((current) => ({ ...current, clearsSitePassword: false }));
    }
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
    // The destructive defaults, refused until each is confirmed. Not a `window.confirm`: the message
    // belongs in the same box as the backend's own copy, and the decision stays a tested function.
    const unconfirmed = blockers().filter((blocker) => !confirmed()[blocker]);
    if (unconfirmed.length > 0) {
      setError(
        `留空保存会清除 ${unconfirmed.map((blocker) => BLOCKER_COPY[blocker].what).join("、")}：` +
          unconfirmed.map((blocker) => BLOCKER_COPY[blocker].fix).join(""),
      );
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
              placeholder={props.config.prefill.hasClientSecret ? "留空将清除已保存的密钥" : ""}
            />
            <Show
              when={props.config.prefill.hasClientSecret}
              fallback={<p class={styles.hint}>密钥不会回显，保存后只会显示“已保存”。</p>}
            >
              <p class={styles.hint}>密钥不会回显；留空将清除已保存的那个，填入新值则替换。</p>
              <Show when={clearsSecret()}>
                <label class={styles.confirm}>
                  <input
                    type="checkbox"
                    checked={confirmed().clearsClientSecret}
                    onChange={(event) =>
                      setConfirmed((current) => ({ ...current, clearsClientSecret: event.currentTarget.checked }))
                    }
                  />
                  <span>我确认：本次保存将清除已保存的 client_secret</span>
                </label>
              </Show>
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
              placeholder="留空将清除已保存的口令"
            />
            <p class={styles.hint}>
              口令不会回显；留空将清除已保存的口令，即任何人都能访问本站点，填入新值则替换。公网部署强烈建议设置。
            </p>
            {/*
             * The same tick the secret gets, for the same reason: the field is always blank on load, and
             * `POST /api/setup` writes `site_password` verbatim, so an untouched form clears the password
             * and the instance goes world-readable. `props.config.siteAuthRequired` is the flag that makes
             * it knowable (`!site_password.is_empty()` in `src/web/api.rs`), so the wizard does not rely on
             * the hint above having been read.
             */}
            <Show when={clearsPassword()}>
              <label class={styles.confirm}>
                <input
                  type="checkbox"
                  checked={confirmed().clearsSitePassword}
                  onChange={(event) =>
                    setConfirmed((current) => ({ ...current, clearsSitePassword: event.currentTarget.checked }))
                  }
                />
                <span>我确认：本次保存将清除已保存的站点口令，任何人都能访问本站点</span>
              </label>
            </Show>
          </div>

          <Show when={error() !== ""}>
            <div class={styles.error} role="alert">
              {error()}
            </div>
          </Show>

          {/*
           * The door the guard's own escape hatch opens onto. `/api/setup` answers 403 to anyone
           * without a session once a client id exists, so a visitor who reaches this form on an
           * instance that already has a site password — the state a `PUT /api/settings` on a virgin
           * install leaves behind — would otherwise have no way to log in except typing `/login` by
           * hand. The wording states the rule rather than this browser's session state, which the
           * wizard is not given, so it stays true after a login.
           */}
          <Show when={props.config.siteAuthRequired && !props.config.authorized}>
            <p class={styles.notice}>
              站点已设置口令，未登录时保存会被拒绝。
              <A class={styles.link} href="/login">
                前往登录
              </A>
            </p>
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
