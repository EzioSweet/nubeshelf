import { createSignal, onMount, Show, type JSX } from "solid-js";
import { A } from "@solidjs/router";

import { ApiError } from "../api/client";
import {
  confirmAdminEnrollment,
  getAdminEnrollment,
  keepsQrOnFailure,
  migrateLegacy,
  postAdminLogin,
  recoverAdmin,
} from "../api/admin";
import { EnrollmentForm } from "../components/EnrollmentForm";
import { isSixDigits, normalizeCode } from "../lib/totpCode";
import type { Config, Enrollment } from "../types";
import styles from "./AdminView.module.scss";

export interface AdminLoginProps {
  /** Which door this caller needs. See `AdminView`; `/admin/recover` forces `recover`. */
  mode: "migrate" | "recover" | "login";
  /** `/api/config.migrationRequired` — whether the old site password is still the only credential. */
  migrationRequired: boolean;
  /** The `/api/config` payload, so the page can name the site it guards. */
  config: Config;
  /** Re-reads `/api/config` + `/api/me` after a successful login or enrollment. */
  refreshConfig: () => Promise<void>;
}

/**
 * The message a failed admin call should show.
 *
 * Branching on `code`, never on the message: the codes are the backend's contract and its prose may be
 * reworded. The one distinction that earns its own arm is `otp_replayed` — the code was *correct* and its
 * 30-second step was already spent (spec §5.6), so telling the user it is wrong sends a confident person
 * back to retype a number that is right. `rate_limited` likewise is not a credential problem at all.
 *
 * Everything else — `unauthorized`, `bad_request`, `recovery_required`, `enrollment_expired`,
 * `enrollment_in_progress` — carries a Chinese message from the backend that is already more specific
 * than anything this page could add, so it is shown as-is.
 */
function describe(reason: unknown, fallback: string): string {
  if (reason instanceof ApiError) {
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

/**
 * 管理员登录 — the three ways a person becomes the admin, as one page.
 *
 * There is one credential the product checks on its own: a six-digit TOTP code (spec §5.4). The other two
 * doors exist because that credential can be *unavailable*:
 *
 * - **迁移** — a legacy install whose only credential is the old site password. `POST /api/admin/migrate`
 *   proves ownership with it and stages a TOTP enrollment, so the password is the last thing it is used
 *   for. Offered only while `migrationRequired`.
 * - **恢复** — an instance configured with no legacy password whose authenticator is lost. The only route
 *   in is a one-time token printed by `one-go admin recovery` on the host (spec §5.7), redeemed with
 *   `POST /api/admin/recover`.
 * - **登录** — the ordinary case: six digits, a seven-day session.
 *
 * The two proofs end in the same place — an `Enrollment` — so they share the `EnrollmentForm` and the
 * confirm call. Which flow staged the record is the backend's business; this page only has to start the
 * right one.
 */
export function AdminLogin(props: AdminLoginProps): JSX.Element {
  const [code, setCode] = createSignal("");
  const [password, setPassword] = createSignal("");
  const [token, setToken] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  /** The enrollment a migration or recovery staged, and the page's turn to show a QR. */
  const [enrollment, setEnrollment] = createSignal<Enrollment | null>(null);

  /** Runs one credential-bearing action, with the busy flag, the error slot and the refetch shared. */
  async function attempt(action: () => Promise<void>, fallback: string): Promise<void> {
    if (busy()) {
      return;
    }
    setBusy(true);
    setError("");
    try {
      await action();
    } catch (reason: unknown) {
      setError(describe(reason, fallback));
    } finally {
      setBusy(false);
    }
  }

  /**
   * Picks up an enrollment this browser already staged.
   *
   * Migration and recovery both put a QR on screen and a 15-minute record behind it, and both are reached
   * by someone who may well leave the page and come back — a phone call, a lost tab, a reload. The record
   * is theirs (the `onego_enroll` cookie), so `GET /api/admin/enrollment` gives the QR back and this page
   * resumes where it was. Every other answer is the ordinary "nothing staged", which is exactly what the
   * three start screens are for: `401 unauthorized` means no cookie or no record, and `401
   * enrollment_expired` means there was one and it timed out. Neither is worth a message here — the owner
   * has not told us what they were doing yet, and the forms below are still on screen.
   */
  async function recoverPending(): Promise<void> {
    try {
      setEnrollment(await getAdminEnrollment());
      // A late answer must not overwrite a state the owner has since left: the start screens set `error`
      // and the QR view does not. Landing the QR while `error` is set is still right — the QR is the
      // thing they need — so only the error slot is cleared, and only together with the enrollment.
      setError("");
    } catch {
      // Nothing staged for this browser. The screens below are the correct state.
    }
  }

  onMount(() => {
    void recoverPending();
  });

  async function login(event: Event): Promise<void> {
    event.preventDefault();
    // Six digits, checked here so a five-digit typo does not spend one of five allowed attempts. The rule
    // is `lib/totpCode`'s, not a copy of it: `normalizeCode` already converted the full-width digits a
    // Chinese IME produces (`１２３４５６`), and this is the same predicate the wizard's form gates on.
    if (!isSixDigits(code())) {
      setError("请输入 6 位动态码。");
      return;
    }
    await attempt(async () => {
      await postAdminLogin(code());
      // The cookie is set; the parent's guard needs the fresh session state before it decides whether
      // this instance is now the browser or still needs the Microsoft sign-in.
      await props.refreshConfig();
    }, "登录失败，请重试");
  }

  async function migrate(event: Event): Promise<void> {
    event.preventDefault();
    if (password() === "") {
      setError("请输入原来的旧口令。");
      return;
    }
    await attempt(async () => {
      setEnrollment(await migrateLegacy(password()));
      // The password is spent; keeping it in a signal would leave it in memory for no reason.
      setPassword("");
    }, "迁移失败，请重试");
  }

  async function recover(event: Event): Promise<void> {
    event.preventDefault();
    if (token() === "") {
      setError("请粘贴本机命令输出的一次性恢复令牌。");
      return;
    }
    await attempt(async () => {
      setEnrollment(await recoverAdmin(token()));
      setToken("");
    }, "恢复失败，请重试");
  }

  /**
   * Confirms the staged enrollment, then re-reads the config.
   *
   * A failed confirm keeps the QR on screen: the code was wrong, not the enrollment — except for an
   * expired one, which no confirm can rescue, and whose message says so. `keepsQrOnFailure` owns that
   * rule, so this page and 管理员设置 cannot drift; here the stakes are at their highest, because a
   * recovery's proof is a one-time token and a QR thrown away is one the owner may not be able to stage
   * again at all.
   */
  async function confirm(enrollmentCode: string): Promise<void> {
    setBusy(true);
    setError("");
    try {
      await confirmAdminEnrollment(enrollmentCode);
      setEnrollment(null);
      await props.refreshConfig();
    } catch (reason: unknown) {
      setError(describe(reason, "确认失败，请重试"));
      // A record that is gone cannot be confirmed again, so the page goes back to a start screen rather
      // than leaving the owner in front of a QR whose confirm can only fail.
      if (reason instanceof ApiError && !keepsQrOnFailure(reason.code)) {
        setEnrollment(null);
      }
    } finally {
      setBusy(false);
    }
  }

  /** Abandons the staged enrollment and goes back to the matching start screen. */
  function cancel(): Promise<void> {
    // A migration or recovery record has no cancel endpoint — only the wizard's own `DELETE /api/setup`
    // exists — so the local record simply stops being shown and expires on its own. The next start is
    // answered 409 until then, which is the honest state: something *is* still pending.
    setEnrollment(null);
    setError("");
    return Promise.resolve();
  }

  return (
    <div class={styles.card}>
      <h1 class={styles.title}>{props.config.siteTitle === "" ? "我的网盘" : props.config.siteTitle}</h1>

      <Show
        when={enrollment() === null}
        fallback={
          <Show when={enrollment()}>
            {(pending) => (
              <EnrollmentForm
                enrollment={pending()}
                busy={busy()}
                error={error()}
                onConfirm={confirm}
                onCancel={cancel}
              />
            )}
          </Show>
        }
      >
        {/*
         * The migration door comes first when it is the only one: an instance that still has a legacy
         * password has no authenticator to type a code from, so offering the TOTP field above the
         * migration form would be offering the one credential that cannot exist yet.
         */}
        <Show when={props.mode === "migrate" && props.migrationRequired}>
          <form class={styles.form} onSubmit={migrate}>
            <p class={styles.hint}>
              这个实例还在用旧版的访问口令。输入原口令即可完成迁移：系统会引导你绑定管理员认证器，
              之后口令不再使用。
            </p>
            <label class={styles.label} for="legacy-password">
              原口令
            </label>
            <input
              id="legacy-password"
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
              {busy() ? "验证中…" : "验证并开始绑定"}
            </button>
            <p class={styles.notice}>
              口令忘记或未设置？只能在本机运行 <code class={styles.code}>one-go admin recovery</code>
              ，用打印出来的令牌重置认证器。
              <A class={styles.link} href="/admin/recover">
                使用恢复令牌
              </A>
            </p>
          </form>
        </Show>

        <Show when={props.mode === "recover"}>
          <form class={styles.form} onSubmit={recover}>
            <p class={styles.hint}>
              在本机停止服务后运行 <code class={styles.code}>one-go admin recovery</code>
              ，把输出的一次性令牌粘贴到下面。令牌 15 分钟内有效，且只能使用一次。
            </p>
            <label class={styles.label} for="recovery-token">
              一次性恢复令牌
            </label>
            <input
              id="recovery-token"
              class={styles.input}
              type="text"
              value={token()}
              onInput={(event) => setToken(event.currentTarget.value)}
              autocomplete="off"
              spellcheck={false}
              autofocus
            />
            <Show when={error() !== ""}>
              <div class={styles.error} role="alert">
                {error()}
              </div>
            </Show>
            <button class={styles.submit} type="submit" disabled={busy()}>
              {busy() ? "验证中…" : "兑换令牌并开始绑定"}
            </button>
            <p class={styles.notice}>
              恢复完成后当前认证器被替换，其它设备上的管理员会话立即失效。
              <A class={styles.link} href="/admin">
                返回管理员登录
              </A>
            </p>
          </form>
        </Show>

        <Show when={props.mode === "login"}>
          {/*
           * A virgin instance reaches this page — the guard never bounces `/admin` — and `POST /api/login`
           * answers 400 there because no authenticator exists to check a code against. `/setup` is the
           * only screen that can fix that, and it is exactly the state `setupRequired` describes, so the
           * way out is stated before the owner tries a code that cannot work.
           */}
          <Show when={props.config.setupRequired}>
            <p class={styles.notice}>
              这个实例还没有初始化，没有可以验证的动态码。
              <A class={styles.link} href="/setup">
                前往初始化
              </A>
            </p>
          </Show>
          <form class={styles.form} onSubmit={login}>
            <p class={styles.hint}>输入认证器 App 上显示的 6 位动态码。</p>
            <label class={styles.label} for="admin-code">
              动态码
            </label>
            <input
              id="admin-code"
              class={styles.input}
              type="text"
              value={code()}
              onInput={(event) => setCode(normalizeCode(event.currentTarget.value))}
              inputmode="numeric"
              pattern="[0-9]{6}"
              maxLength={6}
              autocomplete="one-time-code"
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
            <p class={styles.notice}>
              认证器丢失？
              <A class={styles.link} href="/admin/recover">
                用本机恢复令牌
              </A>
            </p>
          </form>
        </Show>
      </Show>
    </div>
  );
}
