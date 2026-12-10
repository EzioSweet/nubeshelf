//! 绑定管理员认证器 — the QR and the six-digit confirmation, shared by every
//! enrollment flow.
//!
//! A port of the old Solid `EnrollmentForm.tsx`. The setup wizard stages a
//! TOTP secret and shows its QR here; the admin page's OTP reset (Task 10)
//! reuses the same component against its own confirm endpoint, because the
//! interaction is identical and only the commit differs — which belongs to
//! the backend and to the caller that owns the request.
//!
//! **The secret never reaches the DOM.** [`Enrollment`] carries exactly two
//! fields — the QR as a data URL and the expiry — because the backend
//! renders the QR from the provisioning URI and then drops that URI. The
//! `<img>` source is the only place enrollment data appears (the expiry
//! instant itself is never rendered; the hint below states the lifetime in
//! words, as the old component did): there is deliberately no copy-this-in
//! affordance and no attribute carrying the data URL anywhere a script
//! could read it back as a second rendering of the second factor.
//!
//! Ownership: this form owns the *field* only. The caller owns the request —
//! it receives the normalized code through `on_confirm`, drives `busy`, and
//! hands failures back through `error`. The field is cleared the moment a
//! code is emitted: a confirm that failed spent this code's step, so leaving
//! it in place would invite a retry that can only answer `otp_replayed`.

use stylist::Style;
use stylist::css;
use wasm_bindgen::JsCast;
use yew::prelude::*;

use crate::lib::totp_code::{is_six_digits, normalize_code};
use crate::types::Enrollment;

#[derive(Properties, PartialEq)]
pub struct EnrollmentFormProps {
    /// The pending enrollment: the QR to scan, and when it stops working.
    pub enrollment: Enrollment,
    /// A confirm is in flight, so the button (and cancel) are disabled and a
    /// submit emits nothing.
    pub busy: bool,
    /// The page's failure message, in Chinese; `""` when there is none.
    pub error: String,
    /// Verifies the code and commits the enrollment. The caller owns the
    /// request and its failures.
    pub on_confirm: Callback<String>,
    /// Abandons the enrollment and goes back to the caller's start screen.
    ///
    /// Optional because not every flow *can* be abandoned: there is a cancel
    /// endpoint for the wizard's own record (`DELETE /api/setup`) and none
    /// for a reset, so a flow without one must not be given a button that
    /// does nothing.
    #[prop_or_default]
    pub on_cancel: Option<Callback<()>>,
}

fn enrollment_form_style() -> Style {
    Style::new(css!(
        r##"
        display: flex;
        flex-direction: column;
        gap: var(--space-3);
        padding: var(--space-5);
        border-radius: var(--radius-lg);
        background: var(--bg);
        box-shadow: var(--neu-raised);

        & .title {
            margin: 0;
            font-size: 1.1rem;
            font-weight: 500;
            text-wrap: balance;
        }

        & .hint {
            margin: 0;
            color: var(--muted);
            font-size: 0.85rem;
            line-height: 1.6;
        }

        /*
         * The QR, on the surface colour an authenticator app needs to read it.
         * White rather than a token, and this is the one place the app
         * hardcodes a colour: a QR is machine-read contrast, not decoration,
         * and a dark theme would invert it into something scanners refuse.
         * The padding keeps the module's quiet zone, which is part of the
         * spec of the code itself.
         */
        & .qr-box {
            display: flex;
            justify-content: center;
            padding: var(--space-4);
            border-radius: var(--radius);
            background: #ffffff;
            box-shadow: var(--neu-raised-sm);
        }

        & .qr {
            display: block;
            width: 12rem;
            max-width: 100%;
            height: auto;
            image-rendering: pixelated;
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
            box-sizing: border-box;
            width: 100%;
            padding: var(--space-2) var(--space-3);
            border: 0;
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-recessed);
            color: var(--text);
            font-family: var(--font-mono);
            font-size: 1.1rem;
            letter-spacing: 0.3em;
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
            align-items: center;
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

        & .cancel:hover:not(:disabled) {
            box-shadow: var(--neu-raised-xs);
            color: var(--text);
        }

        & .cancel:active:not(:disabled) {
            box-shadow: var(--neu-recessed-sm);
        }

        & .cancel:disabled {
            box-shadow: var(--neu-recessed-sm);
            color: var(--text-faint);
            cursor: not-allowed;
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

#[function_component(EnrollmentForm)]
pub fn enrollment_form(props: &EnrollmentFormProps) -> Html {
    let style = enrollment_form_style();
    let code = use_state_eq(String::new);
    let input_ref = use_node_ref();

    // Focus on mount rather than with the `autofocus` attribute: the browser
    // honours that only during the initial parse, and this panel is mounted
    // long after by a parent re-render (the old component's `autofocus`).
    // Fine pointers only, as on the login page: on touch the visitor must
    // first scan the QR with this very device's camera, and a keyboard
    // raised over it helps no one.
    {
        let input_ref = input_ref.clone();
        use_effect_with((), move |_| {
            let fine_pointer = web_sys::window()
                .and_then(|window| window.match_media("(pointer: fine)").ok().flatten())
                .map(|query| query.matches())
                .unwrap_or(false);
            if fine_pointer {
                if let Some(el) = input_ref.cast::<web_sys::HtmlInputElement>() {
                    let _ = el.focus();
                }
            }
            || {}
        });
    }

    // One expression gates both the `disabled` attribute and the submit
    // handler, so neither can be loosened on its own: exactly six digits
    // (already normalized) and no confirm in flight.
    let can_submit = is_six_digits(&code) && !props.busy;

    let on_input = {
        let code = code.clone();
        Callback::from(move |event: InputEvent| {
            if let Some(input) = event
                .target()
                .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok())
            {
                // Every edit routes through the one normalization rule: a
                // paste carrying spaces, punctuation or full-width digits
                // becomes the six ASCII digits the user can see.
                code.set(normalize_code(&input.value()));
            }
        })
    };

    let on_submit = {
        let code = code.clone();
        let emit = props.on_confirm.clone();
        let busy = props.busy;
        Callback::from(move |event: SubmitEvent| {
            event.prevent_default();
            let typed = (*code).clone();
            if busy || !is_six_digits(&typed) {
                return;
            }
            emit.emit(typed);
            // Cleared on the way out (see module docs): whatever the caller
            // answers, this step has been spent.
            code.set(String::new());
        })
    };

    let on_cancel = props.on_cancel.clone().map(|cancel| {
        let busy = props.busy;
        Callback::from(move |_| {
            if !busy {
                cancel.emit(());
            }
        })
    });
    let cancel_button = match &on_cancel {
        Some(on_cancel) => {
            html! {
                <button
                    class="cancel"
                    type="button"
                    disabled={props.busy}
                    onclick={on_cancel.clone()}
                >
                    { "取消" }
                </button>
            }
        }
        None => Html::default(),
    };

    let error_block = if props.error.is_empty() {
        Html::default()
    } else {
        html! { <div class="error" role="alert">{ props.error.clone() }</div> }
    };

    html! {
        <section class={style.get_class_name().to_string()}>
            <h2 class="title">{ "绑定管理员认证器" }</h2>
            <p class="hint">
                {
                    "用认证器 App（Microsoft Authenticator、1Password、Google Authenticator 等）扫描下面的二维码，然后输入它显示的 6 位动态码。二维码约 15 分钟内有效，过期后需要重新开始。"
                }
            </p>

            <div class="qr-box">
                // The one place enrollment data appears: the server-rendered
                // QR as an image data URL.
                <img
                    class="qr"
                    src={props.enrollment.qr_data_url.clone()}
                    alt="管理员认证器绑定二维码"
                    width="192"
                    height="192"
                />
            </div>

            <form class="form" onsubmit={on_submit}>
                <label class="label" for="enrollment-code">{ "6 位动态码" }</label>
                <input
                    ref={input_ref}
                    id="enrollment-code"
                    name="totp_code"
                    class="input"
                    type="text"
                    value={(*code).clone()}
                    oninput={on_input}
                    inputmode="numeric"
                    pattern="[0-9]{6}"
                    maxlength="6"
                    autocomplete="one-time-code"
                    spellcheck="false"
                />

                { error_block }

                <div class="actions">
                    <button class="submit" type="submit" disabled={!can_submit}>
                        { if props.busy { "确认中…" } else { "确认并完成绑定" } }
                    </button>
                    { cancel_button }
                </div>
            </form>
        </section>
    }
}
