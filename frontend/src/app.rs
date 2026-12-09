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
//! `BrowserView` is the real drive browser, `SetupView` / `AuthorizeView`
//! are real since the setup task, and `AdminView` is real since the admin
//! task (`/admin` mounts it plain; `/admin/recover` with the recovery
//! door forced open).

use yew::prelude::*;
use yew_router::prelude::*;

use crate::api::post_logout;
use crate::components::favorites_panel::FavoritesPanel;
use crate::components::recent_panel::RecentPanel;
use crate::components::state_panel::StateRow;
use crate::components::theme_toggle::ThemeToggle;
use crate::lib::format::logo_image;
use crate::route::{landing_redirect, resolve_landing, Landing, Route};
use crate::state::favorites::{use_favorites_store, FavoritesStore};
use crate::state::panel::{
    panel_label, panel_target, use_panel_store, PanelKind, PanelStore, PANELS,
};
use crate::state::{use_site_store, SiteStore};
use crate::styles::GlobalTheme;
use crate::types::Config;
use crate::views::admin_view::AdminView;
use crate::views::authorize_view::AuthorizeView;
use crate::views::browser_view::BrowserView;
use crate::views::setup_view::SetupView;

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

#[derive(Properties, PartialEq)]
pub struct BrandLogoProps {
    /// The `siteLogo` setting, verbatim: an emoji, a word, or an image address.
    pub value: String,
}

/// The top bar's logo (spec §2 goal 8: Logo 可配置).
///
/// The setting is free text — an emoji, a word, or an image address — so an
/// address (per [`logo_image`]) is drawn as an `<img>` and anything else as a
/// text node. A URL that fails to load falls back to the text rather than
/// leaving the browser's broken-image glyph in the bar. An empty setting
/// renders nothing; the site title beside it is the brand.
#[function_component(BrandLogo)]
pub fn brand_logo(props: &BrandLogoProps) -> Html {
    let broken = use_state_eq(|| false);
    let src = logo_image(&props.value);

    // A new address is a new attempt: the old failure must not stick to the
    // value typed after it.
    {
        let broken = broken.clone();
        use_effect_with(src.clone(), move |_| {
            broken.set(false);
            || {}
        });
    }

    match &src {
        Some(url) if !*broken => {
            let on_error = {
                let broken = broken.clone();
                Callback::from(move |_: yew::Event| broken.set(true))
            };
            html! { <img class="logoImg" src={url.clone()} alt="" onerror={on_error} /> }
        }
        _ if !props.value.is_empty() => {
            html! { <span class="logo">{ props.value.clone() }</span> }
        }
        _ => Html::default(),
    }
}

/// One arm per route. The browser is real since the drive-browser task:
/// `Root` and the catch-all both mount it (with an empty splat at the
/// root). `SetupView` and `AuthorizeView` are real since the setup task and
/// read the loaded config plus the site store the shell captured when it
/// built this render callback; `AdminView` is real since the admin task,
/// mounted here once per admin route — plain at `/admin`, with
/// `recover` at `/admin/recover`.
fn switch_route(route: Route, config: Config, site: SiteStore, admin_authenticated: bool) -> Html {
    match route {
        Route::Root => html! { <BrowserView path={String::new()} /> },
        Route::Setup => html! { <SetupView {config} {site} /> },
        Route::Admin => html! {
            <AdminView
                {config}
                {admin_authenticated}
                {site}
                recover={false}
            />
        },
        Route::AdminRecover => html! {
            <AdminView
                {config}
                {admin_authenticated}
                {site}
                recover={true}
            />
        },
        Route::Login => html! { <LoginRedirect /> },
        Route::Authorize => html! {
            <AuthorizeView
                site_title={config.site_title.clone()}
                {admin_authenticated}
            />
        },
        Route::Browser { path } => html! { <BrowserView path={path} /> },
    }
}

/// The router root: holds the site state (via context), applies the landing
/// guard, and renders the matched route under the top bar.
#[function_component(Shell)]
fn shell() -> Html {
    let store = use_context::<SiteStore>().expect("SiteStore must be provided by App");
    let panels = use_context::<PanelStore>()
        .expect("面板状态未提供：Shell 必须渲染在 App 的 PanelStore Context 内。");
    let state = store.state();
    let navigator = use_navigator();
    let location = use_location();

    let pathname = location
        .as_ref()
        .map(|location| location.path().to_string())
        .unwrap_or_default();
    let landing: Option<Landing> = state
        .config
        .as_ref()
        .map(|config| resolve_landing(config, state.admin_authenticated));
    let redirect: Option<Route> = state.config.as_ref().and_then(|config| {
        let landing = resolve_landing(config, state.admin_authenticated);
        landing_redirect(landing, &pathname).map(|target| route_for_target(&target))
    });

    // The two list panels exist only for the admin on the browser landing:
    // their endpoints answer 401 to anyone else (spec §5.4), and a gate
    // route is accepted by the guard but is not the browser. An entry shown
    // to a public visitor would be a button whose every click is a 401.
    let on_browser =
        state.admin_authenticated && redirect.is_none() && landing == Some(Landing::Browser);

    // A panel row's click: turn the snapshot into a navigation and hand it
    // to the browser view, which owns the router. The panel closes as part
    // of the request.
    let open_row = {
        let panels = panels.clone();
        Callback::from(move |row: StateRow| {
            panels.request(panel_target(&row.path, &row.kind));
        })
    };
    let close_panels = {
        let panels = panels.clone();
        Callback::from(move |_| panels.close())
    };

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
    let logo = state
        .config
        .as_ref()
        .map(|config| config.site_logo.clone())
        .unwrap_or_default();

    let body = if !state.load_error.is_empty() {
        html! { <p class="notice">{ &state.load_error }</p> }
    } else if state.config.is_none() {
        html! { <p class="notice">{"加载中…"}</p> }
    } else if redirect.is_some() {
        // The effect above is already navigating; mount nothing meanwhile, so
        // a route the guard rejects is never painted (or fetched) for a frame.
        Html::default()
    } else {
        // The else arm is only reached with a loaded config; capture it (and
        // the store + session fact) for the route switch, whose Setup and
        // Authorize arms are the two views that read them.
        match state.config.clone() {
            Some(config) => {
                let site = store.clone();
                let admin_authenticated = state.admin_authenticated;
                html! {
                    <Switch<Route> render={Callback::from(move |route| {
                        switch_route(route, config.clone(), site.clone(), admin_authenticated)
                    })} />
                }
            }
            None => Html::default(),
        }
    };

    html! {
        <div class="shell">
            <header class="topbar">
                <span class="brand">
                    <BrandLogo value={logo} />
                    <span>{ title }</span>
                </span>
                if on_browser {
                    // The navbar entries, in the order `PANELS` declares,
                    // centred as one group between the brand and the trailing
                    // entries. Each is a toggle: the single-slot panel store
                    // decides open / switch / close, `aria-expanded` says
                    // which, and the open panel's entry carries the active
                    // styling hook (`navActive`).
                    <nav class="navGroup" aria-label="站点功能">
                        for kind in PANELS {
                            <button
                                class={if panels.is_open(kind) { "navActive" } else { "nav" }}
                                type="button"
                                aria-expanded={if panels.is_open(kind) { "true" } else { "false" }}
                                onclick={{
                                    let panels = panels.clone();
                                    Callback::from(move |_| panels.toggle(kind))
                                }}
                            >
                                { panel_label(kind) }
                            </button>
                        }
                    </nav>
                }
                <Link<Route> to={Route::Admin} classes="nav">{"管理"}</Link<Route>>
                if state.admin_authenticated {
                    <button class="nav" type="button" title="退出管理员登录" onclick={logout}>
                        {"退出登录"}
                    </button>
                }
                // The theme switch, after 管理 / 退出登录 exactly as the old
                // App.tsx header had it — and unconditional: it is offered
                // to every visitor on every landing (setup, admin, browser),
                // since the choice is per-browser, not per-session.
                <ThemeToggle />
            </header>
            { body }

            // The two list panels, mounted in the shell so they float over
            // the route rather than inside it. Only one is ever open — the
            // panel store holds a single slot, so opening 最近访问 while
            // 收藏 is open switches rather than stacks.
            if on_browser {
                <FavoritesPanel
                    open={panels.is_open(PanelKind::Favorites)}
                    on_close={close_panels.clone()}
                    on_open={open_row.clone()}
                />
                <RecentPanel
                    open={panels.is_open(PanelKind::Recent)}
                    on_close={close_panels}
                    on_open={open_row}
                />
            }
        </div>
    }
}

#[function_component(App)]
pub fn app() -> Html {
    let store = use_site_store();
    // Created here, in the app's own root, so one owner lives as long as
    // the session: the navbar, both panels and the preview's heart all
    // read the same favourites list and the same single panel slot.
    let favorites = use_favorites_store();
    let panels = use_panel_store();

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
            <ContextProvider<PanelStore> context={panels}>
                <ContextProvider<FavoritesStore> context={favorites}>
                    <ContextProvider<SiteStore> context={store}>
                        <BrowserRouter>
                            <Shell />
                        </BrowserRouter>
                    </ContextProvider<SiteStore>>
                </ContextProvider<FavoritesStore>>
            </ContextProvider<PanelStore>>
        </>
    }
}
