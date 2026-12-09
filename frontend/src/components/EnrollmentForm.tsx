import { createMemo, createSignal, Show, type JSX } from "solid-js";

import { isSixDigits, normalizeCode } from "../lib/totpCode";
import type { Enrollment } from "../types";
import styles from "./EnrollmentForm.module.scss";

export interface EnrollmentFormProps {
  /** The pending enrollment: the QR to scan, and when it stops working. */
  enrollment: Enrollment;
  /** A confirm is in flight, so the button and the input are disabled. */
  busy: boolean;
  /** The page's failure message, in Chinese; `""` when there is none. */
  error: string;
  /** Verifies the code and commits the enrollment. The page owns the request and its failures. */
  onConfirm: (code: string) => Promise<void>;
  /**
   * Abandons the enrollment and goes back to the form.
   *
   * Optional because not every flow *can* be abandoned: there is a cancel endpoint for the wizard's own
   * record (`DELETE /api/setup`) and none for a reset, so a flow without one must not be given a button
   * that does nothing.
   */
  onCancel?: () => Promise<void>;
}

/**
 * 绑定管理员认证器 — the QR and the six-digit confirmation, shared by all four enrollment flows.
 *
 * The setup wizard, the legacy-password migration, the local recovery and the OTP reset all end here:
 * stage a secret, show its QR, prove the authenticator with a code, commit. One component rather than
 * four, because the interaction is identical and the differences (what gets committed, who may start it)
 * belong to the backend.
 *
 * **The secret never reaches the DOM.** `Enrollment` carries exactly two fields — the QR as a data URL
 * and the expiry — because the backend renders the QR from the `otpauth://` URI and then drops the URI
 * (spec §5.3). There is deliberately no "copy this into your app" affordance: it would be a second,
 * copyable rendering of the second factor, and a `data-*` attribute holding it would be readable by any
 * script on the page. The `<img>` is the only place the code generator appears.
 */
export function EnrollmentForm(props: EnrollmentFormProps): JSX.Element {
  const [code, setCode] = createSignal("");

  /** What the submit button should say, so a listener knows the request is still running. */
  const canSubmit = createMemo(() => isSixDigits(code()) && !props.busy);

  async function submit(event: Event): Promise<void> {
    event.preventDefault();
    if (!canSubmit()) {
      return;
    }
    await props.onConfirm(code());
    // The field is cleared on the way out: a confirm that failed spent this code's step, so leaving it
    // in place would invite a retry that can only answer `otp_replayed`.
    setCode("");
  }

  async function cancel(): Promise<void> {
    if (props.onCancel === undefined || props.busy) {
      return;
    }
    await props.onCancel();
  }

  return (
    <section class={styles.panel}>
      <h2 class={styles.title}>绑定管理员认证器</h2>
      <p class={styles.hint}>
        用认证器 App（Microsoft Authenticator、1Password、Google Authenticator 等）扫描下面的二维码，
        然后输入它显示的 6 位动态码。二维码约 15 分钟内有效，过期后需要重新开始。
      </p>

      <div class={styles.qrBox}>
        {/* The one place the code generator appears. A data URL, so it needs no network round trip. */}
        <img class={styles.qr} src={props.enrollment.qrDataUrl} alt="管理员认证器绑定二维码" />
      </div>

      <form class={styles.form} onSubmit={submit}>
        <label class={styles.label} for="enrollment-code">
          6 位动态码
        </label>
        <input
          id="enrollment-code"
          class={styles.input}
          type="text"
          value={code()}
          onInput={(event) => setCode(normalizeCode(event.currentTarget.value))}
          // Three spellings of "six digits", for three different inputs: a phone's number pad, the
          // browsers that still filter on `pattern` for a numeric keyboard, and the hard cap in the DOM.
          inputmode="numeric"
          pattern="[0-9]{6}"
          maxLength={6}
          autocomplete="one-time-code"
          autofocus
        />

        <Show when={props.error !== ""}>
          <div class={styles.error} role="alert">
            {props.error}
          </div>
        </Show>

        <div class={styles.actions}>
          <button class={styles.submit} type="submit" disabled={!canSubmit()}>
            {props.busy ? "确认中…" : "确认并完成绑定"}
          </button>
          {/*
           * Only where the caller gave one. The wizard's record can be cancelled and the reset's cannot,
           * so a shared component cannot assume either.
           */}
          <Show when={props.onCancel}>
            <button class={styles.cancel} type="button" disabled={props.busy} onClick={() => void cancel()}>
              取消
            </button>
          </Show>
        </div>
      </form>
    </section>
  );
}
