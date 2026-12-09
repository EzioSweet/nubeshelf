import { Show, type JSX } from "solid-js";

import { AdminLogin } from "./AdminLogin";
import { AdminSettings } from "./AdminSettings";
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
 * 2. **The admin** → `AdminSettings` (spec §6.2). It is a page of its own, with its own card, title and
 *    connection banner, so this component contributes only the branch: an unconnected drive is still
 *    the settings page's business, because the fix is a link it can offer beside the fields.
 *
 * Neither branch is a route the guard could send anyone *to*, which is why `/admin` and `/admin/recover`
 * are exempt from `landingRedirect` (see `router.ts`).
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
    <Show
      when={props.adminAuthenticated}
      fallback={
        <main class={styles.page}>
          <AdminLogin
            mode={loginMode()}
            migrationRequired={props.config.migrationRequired}
            config={props.config}
            refreshConfig={props.refreshConfig}
          />
        </main>
      }
    >
      {/*
       * The signed-in branch, and nothing else: `AdminSettings` owns the page, the card, the title and the
       * unconnected-drive notice, because all four are about the settings rather than about the branch.
       * The placeholder Task 7 left here is gone with the panel it would have replaced.
       */}
      <AdminSettings authorized={props.config.authorized} refreshConfig={props.refreshConfig} />
    </Show>
  );
}
