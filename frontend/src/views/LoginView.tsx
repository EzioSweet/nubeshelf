import { createSignal, Show, type JSX } from "solid-js";
import { useNavigate } from "@solidjs/router";

import { ApiError } from "../api/client";
import { postLogin } from "../api/setup";
import styles from "./LoginView.module.scss";

export interface LoginViewProps {
  /** The site title from `/api/config`, so the page names the drive it unlocks. */
  siteTitle: string;
  /** Re-reads `/api/config` + `/api/me` in the parent, so the guard sees the new session. */
  refreshConfig: () => Promise<void>;
}

/**
 * 站点口令页 — the gate a password-protected instance puts in front of everything.
 *
 * The message shown on a failure is the backend's own: `口令错误` for a wrong password (401) and
 * `站点未设置口令` when the instance has no password to check against (400) — a case that can happen
 * through a bookmark, and which must answer rather than hang. Nothing is guessed here, so the copy
 * stays in one place.
 */
export function LoginView(props: LoginViewProps): JSX.Element {
  const navigate = useNavigate();
  const [password, setPassword] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");

  async function submit(event: Event): Promise<void> {
    event.preventDefault();
    if (busy()) {
      return;
    }
    setBusy(true);
    setError("");
    try {
      await postLogin(password());
      // The cookie is set; the parent's guard needs the fresh session state before it decides where
      // `/` leads (the browser, or the Microsoft sign-in the owner still has to complete).
      await props.refreshConfig();
      navigate("/", { replace: true });
    } catch (reason: unknown) {
      setError(reason instanceof ApiError ? reason.message : "登录失败，请重试");
    } finally {
      setBusy(false);
    }
  }

  return (
    <main class={styles.page}>
      <div class={styles.card}>
        <h1 class={styles.title}>{props.siteTitle === "" ? "我的网盘" : props.siteTitle}</h1>
        <p class={styles.subtitle}>该站点已设置访问口令，请先登录。</p>

        <form class={styles.form} onSubmit={submit}>
          <label class={styles.label} for="password">
            站点口令
          </label>
          <input
            id="password"
            class={styles.input}
            type="password"
            value={password()}
            onInput={(event) => setPassword(event.currentTarget.value)}
            autocomplete="current-password"
            autofocus
          />

          <Show when={error() !== ""}>
            <div class={styles.error} role="alert">
              {error()}
            </div>
          </Show>

          <button class={styles.submit} type="submit" disabled={busy()}>
            {busy() ? "登录中…" : "登录"}
          </button>
        </form>
      </div>
    </main>
  );
}
