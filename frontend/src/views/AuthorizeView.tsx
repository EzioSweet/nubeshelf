import { type JSX } from "solid-js";
import { A } from "@solidjs/router";

import { AUTH_START_PATH } from "../api/setup";
import styles from "./AuthorizeView.module.scss";

export interface AuthorizeViewProps {
  /** The site title from `/api/config`, so the page names the drive it connects. */
  siteTitle: string;
}

/**
 * 授权引导页 — settings are saved, but no OneDrive refresh token exists yet.
 *
 * Nothing here can be done client-side: the sign-in is a browser round trip to Microsoft, so the
 * button hands the page over to `/api/auth/start` and the backend's 302 takes it from there. The
 * callback lands on `/`, where the guard now sees `authorized` and renders the browser.
 *
 * "返回设置" is the way out when the Azure registration itself is wrong (a bad client id or a
 * callback that Microsoft will not accept): the guard leaves `/setup` alone for this landing, so the
 * link actually arrives.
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
          的设置已保存，但还没有连接 OneDrive。用微软账号授权后即可查看文件。
        </p>
        <div class={styles.actions}>
          <button class={styles.primary} type="button" onClick={authorize}>
            登录 Microsoft
          </button>
          <A class={styles.link} href="/setup">
            返回设置
          </A>
        </div>
      </div>
    </main>
  );
}
