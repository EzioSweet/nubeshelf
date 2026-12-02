import { createSignal, onMount, Show, type JSX } from "solid-js";

import { displayName } from "../lib/path";
import styles from "./LockModal.module.scss";

export interface LockModalProps {
  /** The ancestor directory that carries the `.password` — the one the password is checked against. */
  lockedAt: string;
  /** The directory the visitor actually asked for; differs from `lockedAt` when they went deeper. */
  target: string;
  /**
   * Submits the password. Resolves once the directory is unlocked (the store reloads the original
   * path); rejects with the backend's `ApiError`, whose message is what the form then shows.
   */
  onUnlock: (password: string) => Promise<void>;
  /**
   * Leaves the locked subtree — the view sends the visitor somewhere they can actually read.
   * Omitted when there is nowhere to go, i.e. the lock sits on the drive root itself.
   */
  onClose?: () => void;
}

/**
 * 目录口令浮层 (spec §7.3).
 *
 * Opened whenever a listing comes back `locked` — which includes a deep link, a refresh, or a
 * back/forward landing inside a locked subtree, since the server answers those with a 200 whose
 * `lockedAt` names the ancestor. The modal therefore always knows two paths and says which is which:
 * the folder that wants the password, and the one the visitor was trying to reach. Naming only the
 * second would leave someone guessing which password a `/相册/2024/春节` page is asking for.
 *
 * The password itself is never kept: it goes straight to `POST /api/unlock` and the answer is a
 * cookie the server signs, so there is nothing here worth clearing on unmount beyond the field.
 */
export function LockModal(props: LockModalProps): JSX.Element {
  const [password, setPassword] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  let field: HTMLInputElement | undefined;

  // Focus on mount rather than with the `autofocus` attribute: the browser honours that only during
  // the initial parse, and this panel is mounted by a click or a failed listing long after.
  onMount(() => {
    field?.focus();
  });

  const deeper = () => props.target !== props.lockedAt;

  async function submit(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    if (busy()) {
      return;
    }
    setBusy(true);
    setError("");
    try {
      await props.onUnlock(password());
      // Success closes the modal by itself: the store clears `lockedAt` before this resolves.
      setPassword("");
    } catch (reason: unknown) {
      setError(reason instanceof Error ? reason.message : "解锁失败，请重试");
      // A wrong password is the common case, so the field keeps the focus for the next try.
      setPassword("");
    } finally {
      setBusy(false);
    }
  }

  return (
    <div class={styles.scrim} onClick={() => props.onClose?.()}>
      {/* The scrim closes; the panel must not, or typing a password would dismiss the dialog. */}
      <div
        class={styles.panel}
        role="dialog"
        aria-modal="true"
        aria-labelledby="lockTitle"
        onClick={(event) => event.stopPropagation()}
      >
        <h2 class={styles.title} id="lockTitle">
          此文件夹已加锁
        </h2>
        <p class={styles.folder}>
          <span class={styles.folderLabel}>需要口令的文件夹</span>
          <span class={styles.folderName}>{displayName(props.lockedAt)}</span>
          <span class={styles.folderPath}>{props.lockedAt}</span>
        </p>
        <Show when={deeper()}>
          <p class={styles.hint}>你要打开的 {props.target} 在它的子目录里，解锁这一层就够了。</p>
        </Show>

        <form class={styles.form} onSubmit={submit}>
          <label class={styles.label} for="lockPassword">
            文件夹口令
          </label>
          <input
            ref={field}
            id="lockPassword"
            class={styles.input}
            type="password"
            value={password()}
            onInput={(event) => {
              setPassword(event.currentTarget.value);
              // The old reason is gone the moment they start a new attempt.
              if (error() !== "") {
                setError("");
              }
            }}
            autocomplete="off"
          />

          <Show when={error() !== ""}>
            <div class={styles.error} role="alert">
              {error()}
            </div>
          </Show>

          <div class={styles.actions}>
            <button class={styles.submit} type="submit" disabled={busy() || password() === ""}>
              {busy() ? "解锁中…" : "解锁"}
            </button>
            <Show when={props.onClose}>
              <button class={styles.cancel} type="button" onClick={() => props.onClose?.()}>
                返回上级
              </button>
            </Show>
          </div>
        </form>
      </div>
    </div>
  );
}
