import { Show, type JSX } from "solid-js";
import { A } from "@solidjs/router";

import { AUTH_START_PATH } from "../api/setup";
import styles from "./AuthorizeView.module.scss";

export interface AuthorizeViewProps {
  /** The site title from `/api/config`, so the page names the drive it connects. */
  siteTitle: string;
  /**
   * Whether this browser holds an admin session.
   *
   * `/api/auth/start` requires one (spec §5.4), so a public visitor on an unauthorised instance cannot
   * connect anything — and on a *public* instance an unauthorised state is visible to everybody, which
   * makes this the page a stranger is most likely to reach.
   */
  adminAuthenticated: boolean;
}

/**
 * 授权引导页 — the settings are saved, but no OneDrive refresh token exists yet.
 *
 * Two audiences, and the split is the whole page:
 *
 * - **The admin.** The sign-in is a browser round trip to Microsoft, so the button hands the page over to
 *   `/api/auth/start` and the backend's 302 takes it from there. The callback lands on `/`, where the guard
 *   now sees `authorized` and renders the browser. The other reason an admin reaches this page is that the
 *   credentials they typed do not work — a mistyped secret fails at the first token refresh, not at the
 *   form — so the copy names `/admin` as the place to fix it.
 * - **A public visitor.** They cannot authorize: `/api/auth/start` is admin-only, and a button that can
 *   only answer 401 is worse than no button. What they get is the fact — the admin has not connected
 *   OneDrive yet — and the way to become the person who can.
 */
export function AuthorizeView(props: AuthorizeViewProps): JSX.Element {
  function authorize(): void {
    location.href = AUTH_START_PATH;
  }

  return (
    <main class={styles.page}>
      <div class={styles.card}>
        <h1 class={styles.title}>还差最后一步</h1>
        <p class={styles.text}>
          {props.siteTitle === "" ? "我的网盘" : props.siteTitle}
          的设置已保存，但还没有连接 OneDrive。
        </p>

        <Show
          when={props.adminAuthenticated}
          fallback={
            <>
              <p class={styles.text}>
                管理员尚未连接 OneDrive，所以暂时没有文件可以浏览。连接需要管理员本人用微软账号授权。
              </p>
              <div class={styles.actions}>
                <A class={styles.primary} href="/admin">
                  前往管理员登录
                </A>
              </div>
            </>
          }
        >
          {/*
           * The other reason an admin reaches this page: the credentials they saved are wrong. A mistyped
           * secret fails at the first token refresh, not at the form, so naming /admin here is what keeps
           * that state recoverable — the settings are on that page now (spec §6.2), not in a navbar panel.
           */}
          <p class={styles.text}>
            用微软账号授权后即可查看文件。授权一直失败？多半是 client_id、client_secret 或回调地址填错了，
            到管理页修改后重新授权。
          </p>
          <div class={styles.actions}>
            <button class={styles.primary} type="button" onClick={authorize}>
              登录 Microsoft
            </button>
            <A class={styles.link} href="/admin">
              前往管理页
            </A>
          </div>
        </Show>
      </div>
    </main>
  );
}
