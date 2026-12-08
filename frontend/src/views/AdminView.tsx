import { Show, type JSX } from "solid-js";
import { A } from "@solidjs/router";

import { AdminLogin } from "./AdminLogin";
import type { Config } from "../types";
import styles from "./AdminView.module.scss";

export interface AdminViewProps {
  /** The `/api/config` payload the App fetched — what this page decides from. */
  config: Config;
  /** `/api/me.adminAuthenticated`: whether this browser already holds an admin session. */
  adminAuthenticated: boolean;
  /** Re-reads `/api/config` + `/api/me`, so the guard sees a fresh session after a login. */
  refreshConfig: () => Promise<void>;
  /** True on `/admin/recover`, which is the same page with the recovery door already open. */
  recover?: boolean;
}

/**
 * 管理员页 — the one address the admin's controls live behind (spec §6.1, §6.2).
 *
 * Three states, decided here rather than by the landing guard, and that is deliberate: `/admin` and
 * `/admin/recover` are exempt from `landingRedirect` (see `router.ts`) because none of the three states
 * is a place the guard could send anyone *to*.
 *
 * 1. **Not the admin** → `AdminLogin`. Which of its three doors is shown depends on what the instance
 *    still has: a legacy password to migrate with, a one-time token to redeem, or an authenticator to
 *    type a code from. `/admin/recover` forces the recovery door even when a code would work — it is the
 *    address the CLI's output points at, so it must open on the form that token belongs in.
 * 2. **The admin, not yet authorised** → the same page, pointing at the Microsoft sign-in. A private
 *    instance's admin who has not connected OneDrive has nothing to configure until they do.
 * 3. **The admin** → the settings. That UI is Task 8's: this task ships the contract, the routing and the
 *    login, and the placeholder below is the exact seam Task 8 replaces.
 */
export function AdminView(props: AdminViewProps): JSX.Element {
  /** Which door the login page opens on. `recover` wins, then the migration a legacy instance needs. */
  const loginMode = (): "migrate" | "recover" | "login" => {
    if (props.recover === true) {
      return "recover";
    }
    // Only a caller with no session needs a non-code door: an admin who is already logged in reaches the
    // settings below, and an instance with an authenticator has a code to type.
    if (props.config.migrationRequired && !props.adminAuthenticated) {
      return "migrate";
    }
    return "login";
  };

  return (
    <main class={styles.page}>
      <Show
        when={props.adminAuthenticated}
        fallback={
          <AdminLogin
            mode={loginMode()}
            migrationRequired={props.config.migrationRequired}
            config={props.config}
            refreshConfig={props.refreshConfig}
          />
        }
      >
        <div class={styles.card}>
          <h1 class={styles.title}>管理员设置</h1>
          {/*
           * The drive is not connected yet, and no setting can fix that: it is a browser round trip to
           * Microsoft by the only person who may take it. Saying so here is what stops an admin from
           * hunting for the cause in the settings that Task 8 is about to add.
           */}
          <Show when={!props.config.authorized}>
            <p class={styles.notice}>
              还没有连接 OneDrive，设置保存后需要授权一次才能浏览文件。
              <A class={styles.link} href="/authorize">
                前往授权
              </A>
            </p>
          </Show>
          {/*
           * Task 8 mounts `<AdminSettings>` here. This task ships the contract, the routing and the login;
           * building the settings UI now would collide with the page that owns it (and with the
           * `SettingsView`/`api/settings.ts` rewrite that goes with it).
           */}
          <p class={styles.placeholder}>设置加载中…</p>
        </div>
      </Show>
    </main>
  );
}
