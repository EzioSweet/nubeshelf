//! 目录口令浮层 — the directory password prompt.
//!
//! A port of the old Solid `LockModal.tsx`. Opened whenever a listing comes
//! back `locked` — which includes a deep link, a refresh, or a back/forward
//! landing inside a locked subtree, since the server answers those with a
//! 200 whose `lockedAt` names the ancestor. The modal therefore always knows
//! two paths and says which is which: the folder that wants the password,
//! and the one the visitor was trying to reach. Naming only the second would
//! leave someone guessing which password a `/相册/2024/春节` page is asking for.
//!
//! The password itself is never kept past the submit: it goes straight to
//! the parent's unlock callback and the answer is a cookie the server signs.
//!
//! Ownership of the attempt: the modal owns the *field* (and the error it is
//! currently showing), the parent owns the *request* — it receives
//! `(locked_at, password)` on submit, drives the busy flag, and hands a
//! failure back through the `error` prop, which is what keeps this dialog
//! open with the backend's message showing. Success closes the modal by the
//! parent clearing its lock state, not by anything here.

use stylist::Style;
use stylist::css;
use wasm_bindgen::JsCast;
use yew::prelude::*;

use crate::lib::path::display_name;

#[derive(Properties, PartialEq)]
pub struct LockModalProps {
    /// The protected ancestor directory — the admin-configured folder this password unlocks.
    pub locked_at: String,
    /// The directory the visitor actually asked for; differs from `locked_at` when they went deeper.
    pub target: String,
    /// Submits the password with the folder it belongs to. The emission is
    /// `(locked_at, password)` verbatim — the original `locked_at` prop and
    /// exactly what was typed, never trimmed.
    pub on_submit: Callback<(String, String)>,
    /// Leaves the locked subtree. `None` when there is nowhere to go, i.e.
    /// the lock sits on the drive root itself.
    #[prop_or_default]
    pub on_close: Option<Callback<()>>,
    /// An unlock attempt is in flight.
    #[prop_or_default]
    pub busy: bool,
    /// Why the last attempt failed, `""` when it did not.
    #[prop_or_default]
    pub error: String,
}

fn lock_modal_style() -> Style {
    Style::new(css!(
        r##"
        position: fixed;
        inset: 0;
        display: flex;
        align-items: center;
        justify-content: center;
        /* Full-bleed scrim: keep the panel clear of the notch/home-indicator
           bands on each side (the top bar's max() pattern, for all edges). */
        padding: var(--space-4);
        padding-top: max(var(--space-4), env(safe-area-inset-top));
        padding-bottom: max(var(--space-4), env(safe-area-inset-bottom));
        padding-left: max(var(--space-4), env(safe-area-inset-left));
        padding-right: max(var(--space-4), env(safe-area-inset-right));
        background: var(--overlay);
        /* Above the topbar and anything the view scrolls under it. */
        z-index: 20;

        & .panel {
            width: 100%;
            max-width: 26rem;
            max-height: 100%;
            overflow-y: auto;
            overscroll-behavior: contain;
            padding: var(--space-5);
            border-radius: var(--radius-lg);
            background: var(--bg);
            box-shadow: var(--shadow-lg);
        }

        & .title {
            margin: 0 0 var(--space-2);
            font-size: 1.1rem;
            font-weight: 500;
            text-wrap: balance;
        }

        /* The locked folder, stated as data rather than buried in a sentence: name big, path small. */
        & .folder {
            display: flex;
            flex-direction: column;
            gap: 2px;
            margin: 0 0 var(--space-4);
            padding: var(--space-3);
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
        }

        & .folder-label {
            color: var(--text-faint);
            font-size: 0.75rem;
        }

        & .folder-name {
            color: var(--text);
            font-size: 1rem;
            font-weight: 500;
            word-break: break-all;
        }

        & .folder-path {
            color: var(--muted);
            font-family: var(--font-mono);
            font-size: 0.75rem;
            word-break: break-all;
        }

        & .hint {
            margin: 0 0 var(--space-4);
            color: var(--muted);
            font-size: 0.85rem;
        }

        & .form {
            display: flex;
            flex-direction: column;
            gap: var(--space-3);
        }

        & .label {
            font-size: 0.9rem;
            font-weight: 500;
        }

        & .input {
            padding: var(--space-2) var(--space-3);
            border: 0;
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-recessed);
            color: var(--text);
            font-family: inherit;
            font-size: 0.95rem;
            transition: box-shadow 200ms ease-out;
        }

        & .input:focus {
            box-shadow: var(--neu-recessed-focus);
            outline: none;
        }

        & .error {
            padding: var(--space-3);
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-recessed-sm);
            color: var(--danger);
            font-size: 0.9rem;
        }

        & .actions {
            display: flex;
            gap: var(--space-2);
        }

        & .submit,
        & .cancel {
            padding: var(--space-2) var(--space-4);
            border: 0;
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-raised-sm);
            font-family: inherit;
            font-size: 0.95rem;
            cursor: pointer;
            transition: box-shadow 200ms ease-out, color 200ms ease-out;
        }

        & .submit {
            color: var(--accent);
            font-weight: 500;
        }

        & .submit:hover:not(:disabled) {
            box-shadow: var(--neu-raised-xs);
            color: var(--accent-hover);
        }

        & .submit:active:not(:disabled) {
            box-shadow: var(--neu-recessed-sm);
        }

        & .submit:disabled {
            box-shadow: var(--neu-recessed-sm);
            color: var(--text-faint);
            cursor: not-allowed;
        }

        & .cancel {
            color: var(--muted);
        }

        & .cancel:hover {
            box-shadow: var(--neu-raised-xs);
            color: var(--text);
        }

        & .cancel:active {
            box-shadow: var(--neu-recessed-sm);
        }

        & .submit:focus-visible,
        & .cancel:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 2px;
        }

    "##
    ))
    .expect("built-in component stylesheet must parse")
}

#[function_component(LockModal)]
pub fn lock_modal(props: &LockModalProps) -> Html {
    let style = lock_modal_style();
    let password = use_state_eq(String::new);
    // The error on screen is local state seeded from the prop: the moment the
    // visitor starts typing a new attempt, the old reason goes away (the old
    // modal cleared its own signal on input, for the same reason).
    let shown_error = use_state_eq(String::new);
    let input_ref = use_node_ref();

    // Focus on mount rather than with the `autofocus` attribute: the browser
    // honours that only during the initial parse, and this panel is mounted
    // by a click or a failed listing long after.
    {
        let input_ref = input_ref.clone();
        use_effect_with((), move |_| {
            if let Some(el) = input_ref.cast::<web_sys::HtmlInputElement>() {
                let _ = el.focus();
            }
            || {}
        });
    }
    // A failure handed back by the parent lands here: show it, and clear the
    // field — a wrong password is the common case, and the next try starts
    // from empty with the focus where it already is.
    {
        let shown_error = shown_error.clone();
        let password = password.clone();
        use_effect_with(props.error.clone(), move |error| {
            shown_error.set(error.clone());
            if !error.is_empty() {
                password.set(String::new());
            }
            || {}
        });
    }

    let on_input = {
        let password = password.clone();
        let shown_error = shown_error.clone();
        Callback::from(move |event: InputEvent| {
            if let Some(input) = event
                .target()
                .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok())
            {
                password.set(input.value());
            }
            if !shown_error.is_empty() {
                shown_error.set(String::new());
            }
        })
    };

    let on_submit = {
        let password = password.clone();
        let locked_at = props.locked_at.clone();
        let emit = props.on_submit.clone();
        let busy = props.busy;
        Callback::from(move |event: SubmitEvent| {
            event.prevent_default();
            if busy || password.is_empty() {
                return;
            }
            emit.emit((locked_at.clone(), (*password).clone()));
        })
    };

    let on_scrim_click = props
        .on_close
        .clone()
        .map(|close| Callback::from(move |_| close.emit(())));
    let on_cancel = props
        .on_close
        .clone()
        .map(|close| Callback::from(move |_| close.emit(())));
    // The scrim closes; the panel must not, or typing a password would dismiss the dialog.
    let stop = Callback::from(|event: MouseEvent| event.stop_propagation());

    let error_block = if shown_error.is_empty() {
        Html::default()
    } else {
        html! { <div class="error" role="alert">{ (*shown_error).clone() }</div> }
    };

    let cancel_button = match &on_cancel {
        Some(on_cancel) => {
            html! {
                <button class="cancel" type="button" onclick={on_cancel.clone()}>
                    { "返回上级" }
                </button>
            }
        }
        None => Html::default(),
    };

    let hint = if props.target != props.locked_at {
        html! {
            <p class="hint">
                { format!("你要打开的 {} 在它的子目录里，解锁这一层就够了。", props.target) }
            </p>
        }
    } else {
        Html::default()
    };

    html! {
        <div
            class={style.get_class_name().to_string()}
            onclick={on_scrim_click}
        >
            <div
                class="panel"
                role="dialog"
                aria-modal="true"
                aria-labelledby="lockTitle"
                onclick={stop}
            >
                <h2 class="title" id="lockTitle">{ "此文件夹已加锁" }</h2>
                <p class="folder">
                    <span class="folder-label">{ "需要口令的文件夹" }</span>
                    <span class="folder-name">{ display_name(&props.locked_at) }</span>
                    <span class="folder-path">{ props.locked_at.clone() }</span>
                </p>
                { hint }

                <form class="form" onsubmit={on_submit}>
                    <label class="label" for="lockPassword">{ "口令" }</label>
                    <input
                        ref={input_ref}
                        id="lockPassword"
                        name="folder_password"
                        class="input"
                        type="password"
                        value={(*password).clone()}
                        oninput={on_input}
                        autocomplete="off"
                        spellcheck="false"
                    />

                    { error_block }

                    <div class="actions">
                        <button
                            class="submit"
                            type="submit"
                            disabled={props.busy || password.is_empty()}
                        >
                            { if props.busy { "解锁中…" } else { "解锁" } }
                        </button>
                        { cancel_button }
                    </div>
                </form>
            </div>
        </div>
    }
}
