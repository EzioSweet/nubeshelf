//! The app shell: global theme, site store, the landing guard, and the route
//! switch.
//!
//! The Yew counterpart of the old Solid `App.tsx` shell. The guard is
//! `route::resolve_landing` (which screen this instance owes the visitor) plus
//! `route::landing_redirect` (whether the current URL is already that screen),
//! re-evaluated on the first load, on every route change, and after every
//! `refresh_config`. Nothing below the top bar renders until the guard has run
//! once — in particular the browser placeholder is not mounted before the
//! decision, so no listing call can fire for a path the instance cannot serve.
//!
//! `BrowserView` is the real drive browser; `AdminView`, `SetupView` and
//! `AuthorizeView` are still one-line placeholders in `switch_route` until
//! their own tasks land.

use yew::prelude::*;
use yew_router::prelude::*;

use crate::api::post_logout;
use crate::route::{landing_redirect, resolve_landing, Route};
use crate::state::{use_site_store, SiteStore};
use crate::styles::GlobalTheme;
use crate::views::browser_view::BrowserView;

/// The route a guard target string names. `landing_redirect` only ever
/// answers with a gate route or `/`, so anything else is the root.
fn route_for_target(target: &str) -> Route {
    match target {
        "/setup" => Route::Setup,
        "/admin" => Route::Admin,
        "/authorize" => Route::Authorize,
        _ => Route::Root,
    }
}

/// `/login` is not a screen any more: it is a replace-redirect to `/admin`
/// for the bookmarks that still say so. (`yew_router::Redirect` pushes a new
/// entry; the old Solid `<Navigate href="/admin">` replaced, and so does this.)
#[function_component(LoginRedirect)]
fn login_redirect() -> Html {
    let navigator = use_navigator();
    use_effect_with((), move |_| {
        if let Some(navigator) = navigator {
            navigator.replace(&Route::Admin);
        }
        || {}
    });
    Html::default()
}

/// One placeholder per route, replaced by the real views in later tasks.
/// The browser is real since the drive-browser task: `Root` and the
/// catch-all both mount it (with an empty splat at the root).
fn switch_route(route: Route) -> Html {
    match route {
        Route::Root => html! { <BrowserView path={String::new()} /> },
        Route::Setup => html! { <main>{"SetupView（迁移中）"}</main> },
        Route::Admin => html! { <main>{"AdminView（迁移中）"}</main> },
        Route::AdminRecover => html! { <main>{"AdminView recover（迁移中）"}</main> },
        Route::Login => html! { <LoginRedirect /> },
        Route::Authorize => html! { <main>{"AuthorizeView（迁移中）"}</main> },
        Route::Browser { path } => html! { <BrowserView path={path} /> },
    }
}

/// The router root: holds the site state (via context), applies the landing
/// guard, and renders the matched route under the top bar.
#[function_component(Shell)]
fn shell() -> Html {
    let store = use_context::<SiteStore>().expect("SiteStore must be provided by App");
    let state = store.state();
    let navigator = use_navigator();
    let location = use_location();

    let pathname = location
        .as_ref()
        .map(|location| location.path().to_string())
        .unwrap_or_default();
    let redirect: Option<Route> = state.config.as_ref().and_then(|config| {
        let landing = resolve_landing(config, state.admin_authenticated);
        landing_redirect(landing, &pathname).map(|target| route_for_target(&target))
    });

    // Follow the guard's answer exactly once per (target, navigator): a
    // replace, so a bounced visit leaves no dead entry to land back on.
    use_effect_with(
        (redirect.clone(), navigator.clone()),
        move |(target, navigator)| {
            if let (Some(route), Some(navigator)) = (target, navigator) {
                navigator.replace(route);
            }
            || {}
        },
    );

    // 退出登录 — ends the admin session and returns to the public state. Even
    // a failed call still refreshes and navigates: the session is the
    // visitor's to abandon, and a proxy 502 must not strand them inside an
    // authenticated shell (the old `finally`).
    let logout = {
        let store = store.clone();
        Callback::from(move |_| {
            let store = store.clone();
            let navigator = navigator.clone();
            yew::platform::spawn_local(async move {
                let _ = post_logout().await;
                store.refresh_config().await;
                if let Some(navigator) = navigator {
                    navigator.replace(&Route::Root);
                }
            });
        })
    };

    let title = state
        .config
        .as_ref()
        .map(|config| {
            if config.site_title.is_empty() {
                "one-go".to_string()
            } else {
                config.site_title.clone()
            }
        })
        .unwrap_or_else(|| "one-go".to_string());

    let body = if !state.load_error.is_empty() {
        html! { <p class="notice">{ &state.load_error }</p> }
    } else if state.config.is_none() {
        html! { <p class="notice">{"加载中…"}</p> }
    } else if redirect.is_some() {
        // The effect above is already navigating; mount nothing meanwhile, so
        // a route the guard rejects is never painted (or fetched) for a frame.
        Html::default()
    } else {
        html! { <Switch<Route> render={Callback::from(switch_route)} /> }
    };

    html! {
        <div class="shell">
            <header class="topbar">
                <span class="brand">{ title }</span>
                <Link<Route> to={Route::Admin} classes="nav">{"管理"}</Link<Route>>
                if state.admin_authenticated {
                    <button class="nav" type="button" title="退出管理员登录" onclick={logout}>
                        {"退出登录"}
                    </button>
                }
            </header>
            { body }
        </div>
    }
}

#[function_component(App)]
pub fn app() -> Html {
    let store = use_site_store();

    // The first load: config + me concurrently, once. Later loads are driven
    // by views calling `refresh_config` on the store in context.
    let first_store = store.clone();
    use_effect_with((), move |_| {
        yew::platform::spawn_local(first_store.refresh_config());
        || {}
    });

    html! {
        <>
            <GlobalTheme />
            <ContextProvider<SiteStore> context={store}>
                <BrowserRouter>
                    <Shell />
                </BrowserRouter>
            </ContextProvider<SiteStore>>
        </>
    }
}
