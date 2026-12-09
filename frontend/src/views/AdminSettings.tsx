import { createMemo, createSignal, For, onMount, Show, type Accessor, type JSX } from "solid-js";
import { A } from "@solidjs/router";

import { confirmAdminEnrollment, keepsQrOnFailure, startOtpReset } from "../api/admin";
import { ApiError } from "../api/client";
import {
  buildSettingsPayload,
  credentialChanges,
  getSettings,
  putSettings,
  settingsFormFromView,
  type CredentialField,
  type SettingsForm,
  type SettingsView,
} from "../api/settings";
import { AUTH_START_PATH, defaultRedirectUri, joinTenant, splitTenant } from "../api/setup";
import type { TenantChoice, TenantField } from "../api/setup";
import { EnrollmentForm } from "../components/EnrollmentForm";
import { isSixDigits, normalizeCode } from "../lib/totpCode";
import type { Enrollment, StreamMode } from "../types";
import styles from "./AdminSettings.module.scss";

/** The mode select; the same two values the wizard offers, and the only two the backend parses. */
const STREAM_MODES: Array<{ value: StreamMode; label: string }> = [
  { value: "redirect", label: "redirect（微软直链，服务器零带宽）" },
  { value: "proxy", label: "proxy（经本服务器转发）" },
];

/** The tenant select, with the same three choices the wizard offers — reused rules, not a new vocabulary. */
const TENANT_CHOICES: Array<{ value: TenantChoice; label: string }> = [
  { value: "organizations", label: "organizations（工作/学校账户）" },
  { value: "consumers", label: "consumers（个人版 OneDrive）" },
  { value: "custom", label: "自定义（直接填租户 ID）" },
];

/** How the re-authorization warning names each credential, in the order `credentialChanges` returns them. */
const CREDENTIAL_LABELS: Record<CredentialField, string> = {
  tenant: "tenant",
  clientId: "client_id",
  clientSecret: "client_secret",
  redirectUri: "回调地址",
};

export interface AdminSettingsProps {
  /** `/api/config.authorized` — whether a refresh token exists, i.e. whether the drive is connected. */
  authorized: boolean;
  /** Re-reads `/api/config` + `/api/me` in the shell, so the top bar and the guard see the new state. */
  refreshConfig: () => Promise<void>;
}

/**
 * What is stored, the form showing it, and the tenant split the select needs — as ONE value.
 *
 * One signal rather than three because Solid writes are synchronous: with separate `view` / `form`
 * signals, the render triggered by the first write sees the second still null, the form reads a null
 * value, and the page throws mid-update — leaving 加载中… on screen forever with the request already
 * answered 200. A save that lands halfway is the same bug in another costume. Bundling them makes a
 * half-filled form unrepresentable.
 */
interface Loaded {
  view: SettingsView;
  form: SettingsForm;
  tenant: TenantField;
}

/**
 * 管理员设置 — the whole settings surface, as the page at `/admin` (spec §6.2).
 *
 * It is the direct successor of the deleted `components/SettingsPanel.tsx`, with the 浮层 replaced by a
 * page: there is no `open` / `onClose` / `PanelShell`, and `GET /api/settings` is read when the page
 * mounts rather than when a panel is toggled. A page is where an extensionless "open" condition cannot
 * be got wrong — the component's existence *is* the condition.
 *
 * Four sections, in the order an owner works through them:
 *
 * 1. **站点** — the title, the logo, the playback mode, and the OneDrive connection row with 重新授权.
 * 2. **公开访问** — the switch that decides whether a stranger may read the drive at all. Its copy states
 *    the two consequences a reader cannot guess: a directory lock still applies when the site is public,
 *    and favourites / recents / progress are admin-only in *both* positions (spec §5.4).
 * 3. **Azure 应用凭据** — the registration, with the re-authorization warning a credential change forces.
 * 4. **管理员安全** — 重置认证器: prove the current authenticator with a code, scan the new QR, confirm.
 *
 * ### The two things a visitor could otherwise get wrong
 *
 * **A blank text field means keep.** `PUT /api/settings` filters empty values through `keep_if_empty`, so
 * an empty `clientSecret` keeps the stored one — it is not a deletion. Both secret fields are blank on
 * every load (the secret is never sent down), which is exactly why blank has to mean keep.
 *
 * **Four of these fields are credentials, and changing one logs the drive out.** A stored refresh token
 * belongs to the Azure registration it was granted under, so the backend deletes it whenever the tenant,
 * client id, secret or callback actually differs after the write (spec §6.3). Saving a new site title must
 * not silently bounce the owner back to the Microsoft sign-in, so `credentialChanges` decides whether the
 * save needs an explicit tick first — and it is empty in the ordinary case, because a prefilled field that
 * still holds its stored value is neither a change nor a write. The public switch is deliberately not one
 * of the four: the backend writes it without touching the token.
 *
 * ### Why every save ends in `refreshConfig()`
 *
 * The top bar's title, the router's guard and the browser's 401 copy all read `/api/config`, which only
 * the shell owns. A save that only PUT the settings would leave the screen describing the previous state:
 * the old title in the bar, and — for the switch — a router that still believes the site is public (or
 * still closed) until the next full load. So the refresh is part of *saving*, not a nicety: after the
 * switch flips, the next anonymous read must already answer from the new value.
 */
export function AdminSettings(props: AdminSettingsProps): JSX.Element {
  const [loaded, setLoaded] = createSignal<Loaded | null>(null);
  const [saving, setSaving] = createSignal(false);
  const [error, setError] = createSignal("");
  const [saved, setSaved] = createSignal(false);
  /** The tick that authorises a save that would drop the refresh token. */
  const [confirmReauth, setConfirmReauth] = createSignal(false);
  /**
   * Set once a save on this page is known to have dropped the refresh token, so the banner can name the one
   * action that fixes it while the form stays on screen.
   *
   * It is a *display* flag, nothing more: it is never cleared, because the only way back to authorised is
   * `/api/auth/start`, a full page navigation that remounts everything anyway. So "true until reload" is
   * never a lie.
   */
  const [reauthRequired, setReauthRequired] = createSignal(false);

  /** 重置认证器: the current authenticator's code, and the replacement it staged. */
  const [resetCode, setResetCode] = createSignal("");
  const [resetEnrollment, setResetEnrollment] = createSignal<Enrollment | null>(null);
  const [resetBusy, setResetBusy] = createSignal(false);
  const [resetError, setResetError] = createSignal("");
  const [resetDone, setResetDone] = createSignal(false);

  /** The connection row's answer: what the shell knows, sharpened by a save this page just made. */
  const connected = createMemo(() => props.authorized && !reauthRequired());

  /**
   * The settings are read when the page mounts — once, and again only after a save that changed them.
   *
   * Unlike the cached favourites this is a form about to be edited: a field filled from a response five
   * minutes old is a field that will overwrite whatever changed since. A page is reached deliberately, so
   * one request per visit is the right cost.
   */
  onMount(() => {
    void load();
  });

  async function load(): Promise<void> {
    setError("");
    try {
      const next = await getSettings();
      setLoaded({ view: next, form: settingsFormFromView(next), tenant: splitTenant(next.tenant) });
      setSaved(false);
      setConfirmReauth(false);
    } catch (reason: unknown) {
      setError(reason instanceof ApiError ? reason.message : "读取设置失败");
    }
  }

  /** Patch one field of the form; the form is small enough that a spread beats a per-field setter. */
  function patch<K extends keyof SettingsForm>(key: K, value: SettingsForm[K]): void {
    setLoaded((current) => (current === null ? current : { ...current, form: { ...current.form, [key]: value } }));
    setSaved(false);
    // Editing a credential changes what a save would do, so the tick given for the previous state must not
    // authorise the next one — including clearing the field back to blank. The switch is not a credential,
    // so flipping it must not withdraw a tick the credentials still need.
    if (key !== "siteTitle" && key !== "siteLogo" && key !== "publicAccess" && key !== "streamMode") {
      setConfirmReauth(false);
    }
  }

  /** The tenant select writes its split state and folds it into the string the payload builder reads. */
  function patchTenant(next: TenantField): void {
    setLoaded((current) =>
      current === null ? current : { ...current, tenant: next, form: { ...current.form, tenant: joinTenant(next) } },
    );
    setSaved(false);
    setConfirmReauth(false);
  }

  /**
   * Which credentials a save right now would change, and therefore which would drop the refresh token.
   *
   * Empty for the ordinary case — the four fields were prefilled and only the title was edited — which is
   * what makes the warning mean "you are about to log the drive out" rather than "you opened the page".
   */
  const changed = createMemo(() => {
    const current = loaded();
    if (current === null) {
      return [] as CredentialField[];
    }
    return credentialChanges(current.form, current.view);
  });

  /** The callback Microsoft is sent when nothing is stored — shown as the field's hint, never submitted. */
  const derivedRedirectUri = createMemo(() => defaultRedirectUri(location.origin));

  async function submit(event: Event): Promise<void> {
    event.preventDefault();
    const current = loaded();
    if (current === null || saving()) {
      return;
    }
    // Not a `window.confirm`: the message belongs in the same box as the backend's own copy, and the
    // decision stays a tested function (`credentialChanges`).
    if (changed().length > 0 && !confirmReauth()) {
      setError("本次保存会修改 Azure 凭据并清除已保存的授权，需要重新登录 Microsoft。请勾选下方确认框。");
      return;
    }
    setSaving(true);
    setError("");
    // Computed before the write: after it, `credentialChanges` would compare the new form against the new
    // view and report "nothing changed" — the very fact this branch needs is only knowable beforehand.
    const wouldDropToken = changed().length > 0;
    try {
      const next = await putSettings(buildSettingsPayload(current.form, current.view));
      // The response is the new view, so the form re-prefills from it: the secret field goes blank again,
      // and saving the same form twice is a no-op rather than a second credential change.
      setLoaded({ view: next, form: settingsFormFromView(next), tenant: splitTenant(next.tenant) });
      setConfirmReauth(false);
      setSaved(true);
      if (wouldDropToken) {
        setReauthRequired(true);
      }
      // Always, including after a credential change: the top bar reads its title from `/api/config`, the
      // guard reads `publicAccess` from it, and only the shell owns that signal. This is what makes the
      // switch take effect for the *next* anonymous read rather than on the next full page load.
      await props.refreshConfig();
    } catch (reason: unknown) {
      // A rejected body changes nothing on the server — the backend validates before it writes — so the
      // form is left exactly as it was typed and the owner can fix the field the message names.
      setSaved(false);
      setError(reason instanceof ApiError ? reason.message : "保存失败，请重试");
    } finally {
      setSaving(false);
    }
  }

  /** Hands the page over to the Microsoft sign-in; the backend answers with a 302 of its own. */
  function toAuthorize(): void {
    location.href = AUTH_START_PATH;
  }

  /**
   * 开始重置 — prove the current authenticator, then stage a replacement QR.
   *
   * The current code is what makes this safe: replacing the second factor is the one action a stolen
   * session must not be able to take alone (spec §5.4), so `startOtpReset` sends it as `currentCode` and
   * the backend meters it like a login.
   */
  async function startReset(event: Event): Promise<void> {
    event.preventDefault();
    if (resetBusy()) {
      return;
    }
    // Six digits, checked here so a typo does not spend one of the five allowed attempts.
    if (!isSixDigits(resetCode())) {
      setResetError("请输入当前认证器上的 6 位动态码。");
      return;
    }
    setResetBusy(true);
    setResetError("");
    try {
      setResetEnrollment(await startOtpReset(resetCode()));
      // The current code is spent; keeping it in a signal would leave it in memory for no reason.
      setResetCode("");
      setResetDone(false);
    } catch (reason: unknown) {
      setResetError(describeReset(reason, "无法开始重置，请重试"));
    } finally {
      setResetBusy(false);
    }
  }

  /**
   * Confirms the new authenticator, then re-reads the config.
   *
   * The commit bumps the session version, so every other browser's cookie dies at that moment — which is
   * why the notice says so rather than leaving the admin to discover it on their phone. A failed confirm
   * keeps the QR on screen (the code was wrong, not the enrollment) except for an expired record, which no
   * confirm can rescue — and which is the *only* code that may clear it, because this page cannot show that
   * QR again. `keepsQrOnFailure` owns that rule and `admin.test.ts` pins it, so a mistyped digit costs a
   * retry rather than the enrollment.
   */
  async function confirmReset(code: string): Promise<void> {
    setResetBusy(true);
    setResetError("");
    try {
      await confirmAdminEnrollment(code);
      setResetEnrollment(null);
      setResetDone(true);
      await props.refreshConfig();
    } catch (reason: unknown) {
      setResetError(describeReset(reason, "确认失败，请重试"));
      if (reason instanceof ApiError && !keepsQrOnFailure(reason.code)) {
        setResetEnrollment(null);
      }
    } finally {
      setResetBusy(false);
    }
  }

  /**
   * 返回上一步 — puts the start form back on screen. It does **not** cancel the staged reset.
   *
   * There is no endpoint that releases a `Reset` record: `DELETE /api/setup` exists only for the wizard's
   * own enrollment. So the record lives out its 15 minutes whatever this page shows, and a start attempted
   * before then answers `409 enrollment_in_progress` — which `describeReset` explains in words, and which
   * the notice below the button states *before* the admin discovers it. Nothing here says the reset was
   * cancelled, because nothing here can cancel it.
   */
  function returnToResetStart(): void {
    setResetEnrollment(null);
    setResetError("");
  }

  return (
    <main class={styles.page}>
      <div class={styles.card}>
        <h1 class={styles.title}>管理员设置</h1>
        {/*
         * The drive is not connected yet, and no setting can fix that: it is a browser round trip to
         * Microsoft by the only person who may take it. Saying so here is what stops an admin from hunting
         * for the cause in the Azure fields below.
         */}
        <Show when={!props.authorized}>
          <p class={styles.notice}>
            还没有连接 OneDrive，设置保存后需要授权一次才能浏览文件。
            <A class={styles.link} href="/authorize">
              前往授权
            </A>
          </p>
        </Show>

        {/*
         * Two exclusive states, one at a time. There is no separate `loading` flag: `loaded() === null`
         * already means "no form to show yet", and the only two reasons for that are a request in flight
         * (say 加载中…) and a request that failed (say why). A third signal could only disagree with it.
         */}
        <Show
          when={loaded()}
          fallback={
            <Show
              when={error() === ""}
              fallback={
                <div class={styles.error} role="alert">
                  {error()}
                </div>
              }
            >
              <p class={styles.loading}>加载中…</p>
            </Show>
          }
        >
          {(current) => settingsForm(current)}
        </Show>
      </div>
    </main>
  );

  /**
   * The form, as a closure over the page's signals.
   *
   * `current` is the accessor `Show` hands over, so the branch that renders this has already established a
   * value and there is no cast anywhere in the file. Passing the accessor rather than its value is what
   * keeps the form reactive to a save's re-prefill.
   *
   * The settings are one `<form>` and 管理员安全 is a *sibling* of it, both inside a plain `<div>`. That
   * split is load-bearing: `EnrollmentForm` renders a `<form>` of its own, and a nested form is invalid
   * HTML — the parser drops the inner opening tag, so 确认并完成绑定 would submit the *settings* form
   * instead of confirming the code. Two sibling forms in one card is what keeps each submit bound to its
   * own handler.
   */
  function settingsForm(current: Accessor<Loaded>): JSX.Element {
    return (
      <div class={styles.form}>
        <form class={styles.form} onSubmit={submit}>
          <div class={styles.status}>
            <span class={connected() ? styles.ok : styles.off}>{connected() ? "● 已连接" : "● 未连接"}</span>
            <span class={styles.statusText}>
              {connected() ? "已取得微软授权。" : "尚未取得微软授权，文件列表不可用。"}
            </span>
            <button class={styles.reauth} type="button" onClick={toAuthorize}>
              重新授权
            </button>
          </div>

          <section class={styles.section}>
            <h2 class={styles.sectionTitle}>站点</h2>
            <div class={styles.grid}>
              <Field id="siteTitle" label="站点标题">
                <input
                  id="siteTitle"
                  class={styles.input}
                  type="text"
                  value={current().form.siteTitle}
                  onInput={(event) => patch("siteTitle", event.currentTarget.value)}
                />
              </Field>

              <Field id="siteLogo" label="站点 Logo" hint="一个 emoji，或图片地址。">
                <input
                  id="siteLogo"
                  class={styles.input}
                  type="text"
                  value={current().form.siteLogo}
                  onInput={(event) => patch("siteLogo", event.currentTarget.value)}
                  placeholder="🗂️"
                />
              </Field>

              <Field
                id="streamMode"
                label="播放模式"
                hint="只影响音视频播放与普通下载；直链约一小时过期，长视频建议 proxy。"
              >
                <select
                  id="streamMode"
                  class={styles.input}
                  value={current().form.streamMode}
                  onChange={(event) => patch("streamMode", event.currentTarget.value)}
                >
                  <For each={STREAM_MODES}>{(mode) => <option value={mode.value}>{mode.label}</option>}</For>
                </select>
              </Field>
            </div>
          </section>

          {/*
           * 公开访问 — the switch, and the two consequences that are not obvious from a checkbox.
           *
           * Both positions are spelled out because a checkbox can only show one of them at a time: an admin
           * reads the whole block before deciding, not just the line the current state happens to select.
           */}
          <section class={styles.section}>
            <h2 class={styles.sectionTitle}>公开访问</h2>
            <label class={styles.switchRow} for="publicAccess">
              <input
                id="publicAccess"
                class={styles.switch}
                type="checkbox"
                checked={current().form.publicAccess}
                onChange={(event) => patch("publicAccess", event.currentTarget.checked)}
              />
              <span class={styles.switchLabel}>
                {current().form.publicAccess ? "公开访问已开启" : "公开访问已关闭"}
              </span>
            </label>
            <ul class={styles.rules}>
              <li>
                <strong>开启</strong>：任何人可浏览、预览、播放和下载；目录锁仍然有效，加了锁的目录还是要口令。
              </li>
              <li>
                <strong>关闭</strong>：浏览、预览、播放和下载都需要管理员登录；收藏、最近访问和播放进度始终只有管理员可见，
                与这个开关无关。
              </li>
            </ul>
          </section>

          <section class={styles.section}>
            <h2 class={styles.sectionTitle}>Azure 应用凭据</h2>
            <p class={styles.hint}>
              全部留空表示保持不变。改动 tenant / client_id / client_secret / 回调地址会使已保存的授权失效，保存后需要
              重新登录 Microsoft。
            </p>

            <div class={styles.grid}>
              <Field id="tenant" label="tenant">
                <select
                  id="tenant"
                  class={styles.input}
                  value={current().tenant.choice}
                  onChange={(event) =>
                    patchTenant({ ...current().tenant, choice: event.currentTarget.value as TenantChoice })
                  }
                >
                  <For each={TENANT_CHOICES}>{(choice) => <option value={choice.value}>{choice.label}</option>}</For>
                </select>
                <Show when={current().tenant.choice === "custom"}>
                  <input
                    class={`${styles.input} ${styles.mono}`}
                    type="text"
                    placeholder="contoso.onmicrosoft.com"
                    value={current().tenant.custom}
                    onInput={(event) => patchTenant({ ...current().tenant, custom: event.currentTarget.value })}
                    autocomplete="off"
                    aria-label="租户 ID"
                  />
                </Show>
              </Field>

              <Field id="clientId" label="client_id">
                <input
                  id="clientId"
                  class={`${styles.input} ${styles.mono}`}
                  type="text"
                  value={current().form.clientId}
                  onInput={(event) => patch("clientId", event.currentTarget.value)}
                  autocomplete="off"
                  spellcheck={false}
                />
              </Field>

              <Field
                id="clientSecret"
                label="client_secret"
                hint={
                  current().view.hasClientSecret
                    ? "密钥不会回显；留空表示保持已保存的那个，填入新值则替换。"
                    : "尚未保存密钥；留空表示保持不变。"
                }
              >
                <input
                  id="clientSecret"
                  class={`${styles.input} ${styles.mono}`}
                  type="password"
                  value={current().form.clientSecret}
                  onInput={(event) => patch("clientSecret", event.currentTarget.value)}
                  autocomplete="off"
                  placeholder={current().view.hasClientSecret ? "留空保持不变" : ""}
                />
              </Field>

              <Field
                id="redirectUri"
                label="回调地址"
                hint={`留空表示按访问域名推断为 ${derivedRedirectUri()}。该地址必须已在 Azure 应用注册里登记。`}
              >
                <input
                  id="redirectUri"
                  class={`${styles.input} ${styles.mono}`}
                  type="text"
                  value={current().form.redirectUri}
                  onInput={(event) => patch("redirectUri", event.currentTarget.value)}
                  autocomplete="off"
                  spellcheck={false}
                  placeholder={derivedRedirectUri()}
                />
              </Field>
            </div>
          </section>

          <Show when={changed().length > 0}>
            <label class={styles.confirm}>
              <input
                type="checkbox"
                checked={confirmReauth()}
                onChange={(event) => setConfirmReauth(event.currentTarget.checked)}
              />
              <span>
                我确认：本次保存将修改 {changed().map((field) => CREDENTIAL_LABELS[field]).join("、")}
                ，已保存的微软授权会被清除，之后需要重新登录。
              </span>
            </label>
          </Show>

          <Show when={reauthRequired()}>
            <div class={styles.reauthNotice} role="alert">
              <p class={styles.reauthTitle}>凭据已变更，必须重新授权</p>
              <p>
                已保存的微软授权随旧凭据一起失效了。点上方 重新授权 用新应用注册重新登录微软；页面会重新加载，站点标题等改动会同时生效。
              </p>
            </div>
          </Show>

          <Show when={error() !== ""}>
            <div class={styles.error} role="alert">
              {error()}
            </div>
          </Show>

          <Show when={saved() && !reauthRequired()}>
            <div class={styles.saved} role="status">
              已保存。
            </div>
          </Show>

          <div class={styles.actions}>
            <button class={styles.submit} type="submit" disabled={saving()}>
              {saving() ? "保存中…" : "保存设置"}
            </button>
          </div>
        </form>

        {/*
         * 管理员安全 — replacing the second factor.
         *
         * A sibling of the settings form, not a child of it: `EnrollmentForm` brings its own `<form>`, and
         * nesting one form in another is invalid HTML (see `settingsForm`'s comment). This section holds a
         * form of its own, so each submit lands on its own handler.
         *
         * Two steps, and the first one is the whole safeguard: the current authenticator must approve its
         * own replacement. The QR comes from the shared `EnrollmentForm`, because the interaction is the
         * one the wizard, migration and recovery already use — and it is given no `onCancel`, since a reset
         * record has no cancel endpoint. 返回上一步 below only returns the screen.
         */}
        <section class={styles.danger}>
          <h2 class={styles.sectionTitle}>重置认证器</h2>
          <p class={styles.hint}>
            换手机或认证器丢失时，用当前认证器授权一次替换：先输入它现在显示的 6 位动态码，再扫描新的二维码并确认。
            确认新码后当前认证器立即作废，其它设备上的管理员会话也同时失效。
          </p>

          <Show
            when={resetEnrollment()}
            fallback={
              <Show when={resetDone()} fallback={
                <form class={styles.resetForm} onSubmit={startReset}>
                  <Field id="resetCurrentCode" label="当前动态码" hint="当前认证器 App 上显示的 6 位数字。">
                    <input
                      id="resetCurrentCode"
                      class={`${styles.input} ${styles.mono}`}
                      type="text"
                      value={resetCode()}
                      onInput={(event) => setResetCode(normalizeCode(event.currentTarget.value))}
                      inputmode="numeric"
                      pattern="[0-9]{6}"
                      maxLength={6}
                      autocomplete="one-time-code"
                    />
                  </Field>
                  <Show when={resetError() !== ""}>
                    <div class={styles.error} role="alert">
                      {resetError()}
                    </div>
                  </Show>
                  <button class={styles.secondary} type="submit" disabled={resetBusy()}>
                    {resetBusy() ? "验证中…" : "开始重置"}
                  </button>
                </form>
              }>
                <div class={styles.saved} role="status">
                  <p class={styles.savedTitle}>新的认证器已生效</p>
                  <p class={styles.savedText}>
                    当前认证器已被替换，其它设备上的管理员会话已失效，需要用新认证器重新登录。
                  </p>
                </div>
              </Show>
            }
          >
            {(pending) => (
              <>
                <EnrollmentForm
                  enrollment={pending()}
                  busy={resetBusy()}
                  error={resetError()}
                  onConfirm={confirmReset}
                />
                <div class={styles.backRow}>
                  <button class={styles.secondary} type="button" onClick={returnToResetStart} disabled={resetBusy()}>
                    返回上一步
                  </button>
                  {/*
                   * The honest half: this button moves the *screen*, nothing else. The record is still
                   * pending server-side for its full 15 minutes, so a new 开始重置 before then answers 409 —
                   * and saying that here is what keeps the way back from reading as a cancellation.
                   */}
                  <p class={styles.hint}>
                    返回只是把这个区域切回输入框：待完成的重置记录仍然保留（约 15 分钟），这期间重新开始会被拒绝。
                    想继续，扫描上面那张二维码并确认 6 位新动态码即可。
                  </p>
                </div>
              </>
            )}
          </Show>
        </section>
      </div>
    );
  }
}

/** One labelled field: a label, the control, and the hint that says what leaving it blank would mean. */
function Field(props: { id: string; label: string; hint?: string; children?: JSX.Element }): JSX.Element {
  return (
    <div class={styles.field}>
      <label class={styles.label} for={props.id}>
        {props.label}
      </label>
      {props.children}
      <Show when={props.hint !== undefined && props.hint !== ""}>
        <p class={styles.hint}>{props.hint}</p>
      </Show>
    </div>
  );
}

/**
 * The message a failed reset call should show.
 *
 * Branching on `code`, never on the message: the codes are the backend's contract and its prose may be
 * reworded. Three earn their own words here:
 *
 * - `enrollment_in_progress` (409) — a reset is already staged and it is not this click's to replace,
 *   because replacing it would strand the browser holding the first QR. There is no way to cancel it and
 *   no way to show it again from here, so the message says how long it lasts and what to do: a bare
 *   "409" would read as a failure of the request rather than as "something is still pending".
 * - `otp_replayed` — the code was *correct* and its 30-second step was already spent (spec §5.6), so
 *   telling the admin it is wrong sends them back to retype a number that is right.
 * - `rate_limited` — the credential was not even looked at, so the advice is to wait, not to retype.
 *
 * Everything else carries a Chinese message from the backend that is already more specific than anything
 * this page could add, so it is shown as-is.
 */
function describeReset(reason: unknown, fallback: string): string {
  if (reason instanceof ApiError) {
    if (reason.code === "enrollment_in_progress") {
      return "已有一个待完成的重置记录（约 15 分钟内有效），这段时间内不能重新开始。扫描刚才那张二维码并确认新动态码即可完成；二维码已经关掉的话，等它过期后再来。";
    }
    if (reason.code === "otp_replayed") {
      return "这个动态码刚刚已经用过，等认证器显示下一个再试。";
    }
    if (reason.code === "rate_limited") {
      return reason.message === "" ? "尝试次数过多，请稍后再试。" : reason.message;
    }
    return reason.message === "" ? fallback : reason.message;
  }
  return fallback;
}
