import { createEffect, createMemo, createSignal, For, Match, Show, Switch, type JSX } from "solid-js";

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
import { ApiError } from "../api/client";
import { AUTH_START_PATH, defaultRedirectUri, joinTenant, splitTenant } from "../api/setup";
import type { TenantChoice, TenantField } from "../api/setup";
import type { StreamMode } from "../types";
import { PanelShell } from "./StatePanel";
import shell from "./StatePanel.module.scss";
import styles from "./SettingsPanel.module.scss";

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

export interface SettingsPanelProps {
  /** Whether this panel is the open one; the settings are fetched only while it is. */
  open: boolean;
  onClose: () => void;
  /** `/api/config.authorized` — whether a refresh token exists, i.e. whether the drive is connected. */
  authorized: boolean;
  /** Re-reads `/api/config` in the shell, so a new site title reaches the top bar. */
  refreshConfig: () => Promise<void>;
}

/**
 * What is stored, the form showing it, and the tenant split the select needs — as ONE value.
 *
 * One signal rather than three because Solid writes are synchronous: with separate `view` / `form`
 * signals, the render triggered by the first write sees the second still null, `Form` reads a null form,
 * and the panel throws mid-update — leaving 加载中… on screen forever with the request already answered
 * 200. A save that lands halfway is the same bug in another costume. Bundling them makes a half-filled
 * form unrepresentable, which is the only way the `Switch` below can trust `loaded() !== null`.
 */
interface Loaded {
  view: SettingsView;
  form: SettingsForm;
  tenant: TenantField;
}

/**
 * 设置浮层 (spec §6.3, §7.2) — the navbar's ⚙ entry opened as a floating form.
 *
 * It is the only way to change anything after the first run: there is no config file and no environment
 * variable, so everything the wizard wrote is edited here. `GET /api/settings` prefills the form and
 * `PUT /api/settings` saves it, through the rules in `api/settings.ts` — which is where the interesting
 * behaviour lives, and where it is tested (`settingsValidation.test.ts`).
 *
 * ### The two things a visitor could otherwise get wrong
 *
 * **A blank field means keep, and that includes the site password.** `PUT /api/settings` filters empty
 * values through `keep_if_empty`, so an empty `sitePassword` cannot remove a password — it leaves it
 * exactly where it was. The wizard behaves the opposite way (it writes every field verbatim, so there a
 * blank really does clear, and `SetupView` says 留空将清除 and asks for a tick). The copy here says
 * 留空表示保持不变 and states the consequence: to drop the password you delete the data directory and
 * re-initialize. There is deliberately no "clear password" affordance, because there is no such write.
 *
 * **Four of these fields are credentials, and changing one logs the drive out.** A stored refresh token
 * belongs to the Azure registration it was granted under, so the backend deletes `meta:refresh_token`
 * whenever tenant, client id, secret or callback actually differs after the write (spec §6.3). Saving a
 * new site title must not silently bounce the owner back to the Microsoft sign-in, so `credentialChanges`
 * decides whether the save needs an explicit tick first — and it is empty in the ordinary case, because
 * a prefilled field that still holds its stored value is neither a change nor a write: `credentialChanges`
 * does not name it and `buildSettingsPayload` does not send it.
 *
 * ### What is not here
 *
 * Neither secret is ever shown, because neither is ever sent: `hasClientSecret` is the only trace of the
 * Azure secret on the wire and the site password does not appear at all. Both fields therefore start blank
 * on every open, which is exactly why blank has to mean keep.
 */
export function SettingsPanel(props: SettingsPanelProps): JSX.Element {
  const [loaded, setLoaded] = createSignal<Loaded | null>(null);
  const [saving, setSaving] = createSignal(false);
  const [error, setError] = createSignal("");
  const [saved, setSaved] = createSignal(false);
  /** The tick that authorises a save that would drop the refresh token. */
  const [confirmReauth, setConfirmReauth] = createSignal(false);
  /**
   * Set once a save on this panel is known to have dropped the refresh token.
   *
   * What it drives: the 已连接 / 未连接 row and the re-authorize banner, and one deliberate omission.
   * A credential change deletes `meta:refresh_token`, so `/api/config` now reports
   * `authorized: false` while `setupRequired` stays false (it means *never configured* — see
   * `client_id_is_empty` in `src/web/api.rs`). Task 16's guard would therefore send a visitor who
   * reloads to the 授权引导页, which is the right answer for a page load but a bad one mid-save: it
   * unmounts this panel, and the owner loses the form they were looking at along with the 重新授权
   * button that fixes it. So after a credential change the panel keeps its own answer (`authorized:
   * false` here, and the banner), does not re-read the config, and leaves the guard alone until the
   * page actually reloads — which the 重新授权 click makes it do.
   *
   * It is deliberately never cleared, not even when the panel is reopened: `GET /api/settings` cannot
   * report `authorized` (that is a `/api/config` field), and the only way back to authorised is
   * `/api/auth/start`, which is a full page navigation that remounts everything anyway. So "true until
   * reload" is never a lie — the token really is gone for as long as this document lives.
   */
  const [reauthRequired, setReauthRequired] = createSignal(false);

  /** The connection row's answer: what the shell knows, unless this panel just broke it deliberately. */
  const connected = createMemo(() => props.authorized && !reauthRequired());

  /**
   * The settings are read when the panel opens, not on page load — and read again every time.
   *
   * Unlike the cached favourites, this is a form about to be edited: a field filled from a response five
   * minutes old is a field that will overwrite whatever changed since. The cost is one request per open on
   * a panel nobody opens on the way to a folder.
   */
  createEffect(() => {
    if (props.open) {
      void load();
    }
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
    setLoaded((current) =>
      current === null ? current : { ...current, form: { ...current.form, [key]: value } },
    );
    setSaved(false);
    // Editing a credential changes what a save would do, so the tick given for the previous state must not
    // authorise the next one — including clearing the field back to blank.
    if (key !== "siteTitle" && key !== "siteLogo" && key !== "sitePassword" && key !== "streamMode") {
      setConfirmReauth(false);
    }
  }

  /** The tenant select writes its split state and folds it into the string the payload builder reads. */
  function patchTenant(next: TenantField): void {
    setLoaded((current) =>
      current === null
        ? current
        : { ...current, tenant: next, form: { ...current.form, tenant: joinTenant(next) } },
    );
    setSaved(false);
    setConfirmReauth(false);
  }

  /**
   * Which credentials a save right now would change, and therefore which would drop the refresh token.
   *
   * Empty for the ordinary case — the four fields were prefilled and only the title was edited — which is
   * what makes the warning mean "you are about to log the drive out" rather than "you opened the panel".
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
    // Computed before the write: after it, `credentialChanges` would compare the new form against the
    // new view and report "nothing changed" — the very fact this branch needs is only knowable beforehand.
    const wouldDropToken = changed().length > 0;
    try {
      const next = await putSettings(buildSettingsPayload(current.form, current.view));
      // The response is the new view, so the form re-prefills from it: the secret field goes blank again,
      // and saving the same form twice is a no-op rather than a second credential change.
      setLoaded({ view: next, form: settingsFormFromView(next), tenant: splitTenant(next.tenant) });
      setConfirmReauth(false);
      setSaved(true);
      if (wouldDropToken) {
        // Deliberately NOT `refreshConfig()` — see `reauthRequired`. The panel states the new connection
        // state itself and points at the one action that fixes it.
        setReauthRequired(true);
      } else {
        // The top bar reads its title from `/api/config`, which only the shell owns; without this the new
        // title would appear after a refresh rather than now.
        await props.refreshConfig();
      }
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

  return (
    <Show when={props.open}>
      <PanelShell title="设置" onClose={() => props.onClose()} wide>
        <div class={shell.formBody}>
          {/*
           * Three exclusive states, one at a time — the same shape `StatePanel` uses. A refusal and a
           * half-filled form must never both be on screen.
           *
           * There is no separate `loading` flag: `loaded() === null` already means "no form to show yet",
           * and the only two reasons for that are a request in flight (say 加载中…) and a request that
           * failed (say why). A third signal could only disagree with the two it would duplicate.
           */}
          <Switch>
            <Match when={error() !== "" && loaded() === null}>
              <p class={shell.error}>{error()}</p>
            </Match>
            <Match when={loaded() === null}>
              <p class={shell.note}>加载中…</p>
            </Match>
            <Match when>
              <Form />
            </Match>
          </Switch>
        </div>
      </PanelShell>
    </Show>
  );

  /**
   * The form, as a closure over the panel's signals rather than a second component with a prop list.
   *
   * It is only ever rendered once `loaded()` holds a response, so the unwrap is a type-level formality:
   * the `Switch` above guarantees a value before this runs.
   */
  function Form(): JSX.Element {
    const state = loaded() as Loaded;
    const current = state.form;
    const stored = state.view;
    return (
      <form class={styles.form} onSubmit={submit}>
        <div class={styles.status}>
          <span class={connected() ? styles.ok : styles.off}>
            {connected() ? "● 已连接" : "● 未连接"}
          </span>
          <span class={styles.statusText}>
            {connected() ? "已取得微软授权。" : "尚未取得微软授权，文件列表不可用。"}
          </span>
          <button class={styles.reauth} type="button" onClick={toAuthorize}>
            重新授权
          </button>
        </div>

        <p class={styles.section}>站点</p>
        <div class={styles.grid}>
          <Field id="siteTitle" label="站点标题">
            <input
              id="siteTitle"
              class={styles.input}
              type="text"
              value={current.siteTitle}
              onInput={(event) => patch("siteTitle", event.currentTarget.value)}
            />
          </Field>

          <Field id="siteLogo" label="站点 Logo" hint="一个 emoji，或图片地址。">
            <input
              id="siteLogo"
              class={styles.input}
              type="text"
              value={current.siteLogo}
              onInput={(event) => patch("siteLogo", event.currentTarget.value)}
              placeholder="🗂️"
            />
          </Field>

          <Field
            id="sitePassword"
            label="站点口令"
            hint="留空表示保持不变。口令只能修改，不能清除：清空后保存不会取消口令。要取消口令，只能停止服务并删除数据目录，再重新初始化。"
          >
            <input
              id="sitePassword"
              class={styles.input}
              type="password"
              value={current.sitePassword}
              onInput={(event) => patch("sitePassword", event.currentTarget.value)}
              autocomplete="new-password"
              placeholder={stored.siteAuthRequired ? "已设置，留空保持不变" : "未设置，填入即启用"}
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
              value={current.streamMode}
              onChange={(event) => patch("streamMode", event.currentTarget.value)}
            >
              <For each={STREAM_MODES}>
                {(mode) => <option value={mode.value}>{mode.label}</option>}
              </For>
            </select>
          </Field>
        </div>

        <p class={styles.section}>Azure 应用凭据</p>
        <p class={styles.hint}>
          全部留空表示保持不变。改动 tenant / client_id / client_secret / 回调地址会使已保存的授权失效，保存后需要
          重新登录 Microsoft。
        </p>

        <div class={styles.grid}>
          <Field id="tenant" label="tenant">
            <select
              id="tenant"
              class={styles.input}
              value={state.tenant.choice}
              onChange={(event) =>
                patchTenant({ ...state.tenant, choice: event.currentTarget.value as TenantChoice })
              }
            >
              <For each={TENANT_CHOICES}>
                {(choice) => <option value={choice.value}>{choice.label}</option>}
              </For>
            </select>
            <Show when={state.tenant.choice === "custom"}>
              <input
                class={`${styles.input} ${styles.mono}`}
                type="text"
                placeholder="contoso.onmicrosoft.com"
                value={state.tenant.custom}
                onInput={(event) => patchTenant({ ...state.tenant, custom: event.currentTarget.value })}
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
              value={current.clientId}
              onInput={(event) => patch("clientId", event.currentTarget.value)}
              autocomplete="off"
              spellcheck={false}
            />
          </Field>

          <Field
            id="clientSecret"
            label="client_secret"
            hint={
              stored.hasClientSecret
                ? "密钥不会回显；留空表示保持已保存的那个，填入新值则替换。"
                : "尚未保存密钥；留空表示保持不变。"
            }
          >
            <input
              id="clientSecret"
              class={`${styles.input} ${styles.mono}`}
              type="password"
              value={current.clientSecret}
              onInput={(event) => patch("clientSecret", event.currentTarget.value)}
              autocomplete="off"
              placeholder={stored.hasClientSecret ? "留空保持不变" : ""}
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
              value={current.redirectUri}
              onInput={(event) => patch("redirectUri", event.currentTarget.value)}
              autocomplete="off"
              spellcheck={false}
              placeholder={derivedRedirectUri()}
            />
          </Field>
        </div>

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
          <div class={shell.error} role="alert">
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
            {saving() ? "保存中…" : "保存"}
          </button>
        </div>
      </form>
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
