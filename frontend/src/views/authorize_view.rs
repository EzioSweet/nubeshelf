//! 授权引导页 — the settings are saved, but no OneDrive refresh token exists yet.
//!
//! A port of the old Solid `AuthorizeView.tsx`. Two audiences, and the split
//! is the whole page:
//!
//! - **The admin.** The sign-in is a browser round trip to Microsoft, so the
//!   control hands the page over to `/api/auth/start` and the backend's 302
//!   takes it from there. The other reason an admin reaches this page is
//!   that the credentials they typed do not work — a mistyped secret fails
//!   at the first token refresh, not at the form — so the copy names
//!   `/admin` as the place to fix it.
//! - **A public visitor.** They cannot authorize: `/api/auth/start` is
//!   admin-only, and a button that can only answer 401 is worse than no
//!   button. What they get is the fact — the admin has not connected
//!   OneDrive yet — and the way to become the person who can.

use stylist::Style;
use stylist::css;
use yew::prelude::*;
use yew_router::prelude::*;

use crate::api::AUTH_START_PATH;
use crate::route::Route;

#[derive(Properties, PartialEq)]
pub struct AuthorizeViewProps {
    /// The site title from `/api/config`, so the page names the drive it connects.
    pub site_title: String,
    /// Whether this browser holds an admin session. `/api/auth/start`
    /// requires one, so a public visitor on an unauthorised instance cannot
    /// connect anything.
    pub admin_authenticated: bool,
}

fn authorize_view_style() -> Style {
    Style::new(css!(
        r##"
        display: flex;
        flex: 1;
        justify-content: center;
        padding: var(--space-6) var(--space-4);

        & .card {
            display: flex;
            flex-direction: column;
            gap: var(--space-4);
            width: 100%;
            max-width: 460px;
            padding: var(--space-5);
            border-radius: var(--radius-lg);
            background: var(--bg);
            box-shadow: var(--shadow);
            align-self: center;
        }

        & .title {
            margin: 0;
            font-size: 1.15rem;
            font-weight: 500;
            text-wrap: balance;
        }

        & .text {
            margin: 0;
            color: var(--muted);
            font-size: 0.9rem;
            line-height: 1.6;
        }

        & .actions {
            display: flex;
            flex-wrap: wrap;
            gap: var(--space-3);
            align-items: center;
        }

        & .primary {
            padding: var(--space-2) var(--space-5);
            border: 0;
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-raised-sm);
            color: var(--accent);
            font-family: inherit;
            font-size: 0.95rem;
            font-weight: 500;
            text-decoration: none;
            cursor: pointer;
            transition: box-shadow 200ms ease-out, color 200ms ease-out;
        }

        & .primary:hover {
            box-shadow: var(--neu-raised-xs);
            color: var(--accent-hover);
        }

        & .primary:active {
            box-shadow: var(--neu-recessed-sm);
        }

        & .primary:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 2px;
        }

        & .link {
            color: var(--accent);
            font-size: 0.9rem;
            text-decoration: none;
        }

        & .link:hover {
            text-decoration: underline;
        }

        & .link:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 2px;
        }
    "##
    ))
    .expect("built-in component stylesheet must parse")
}

#[function_component(AuthorizeView)]
pub fn authorize_view(props: &AuthorizeViewProps) -> Html {
    let style = authorize_view_style();
    let title = if props.site_title.is_empty() {
        "我的网盘"
    } else {
        props.site_title.as_str()
    };

    let body = if props.admin_authenticated {
        html! {
            <>
                <p class="text">
                    {
                        "用微软账号授权后即可查看文件。授权一直失败？多半是 client_id、client_secret 或回调地址填错了，到管理页修改后重新授权。"
                    }
                </p>
                <div class="actions">
                    // An anchor, not a button with a scripted navigation: the
                    // backend answers with its own 302, and a plain href gets
                    // there with no JS at all (the old `location.href`).
                    <a class="primary" href={AUTH_START_PATH}>{ "登录 Microsoft" }</a>
                    <Link<Route> to={Route::Admin} classes="link">{ "前往管理页" }</Link<Route>>
                </div>
            </>
        }
    } else {
        html! {
            <>
                <p class="text">
                    {
                        "管理员尚未连接 OneDrive，所以暂时没有文件可以浏览。连接需要管理员本人用微软账号授权。"
                    }
                </p>
                <div class="actions">
                    <Link<Route> to={Route::Admin} classes="primary">{ "前往管理员登录" }</Link<Route>>
                </div>
            </>
        }
    };

    html! {
        <main id="main-content" class={style.get_class_name().to_string()}>
            <div class="card">
                <h1 class="title">{ "还差最后一步" }</h1>
                <p class="text">
                    { format!("{title} 的设置已保存，但还没有连接 OneDrive。") }
                </p>
                { body }
            </div>
        </main>
    }
}
