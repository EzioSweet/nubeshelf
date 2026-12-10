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

use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use yew::prelude::*;
use yew_router::Routable;
use yew_router::prelude::*;

use crate::api::post_logout;
use crate::components::flat_icon::{FlatIcon, FlatIconKind};
use crate::components::theme_toggle::ThemeToggle;
use crate::lib::format::logo_image;
use crate::lib::search::{search_blocked_by_overlay, should_focus_search};
use crate::route::{
    Route, landing_redirect, preview_path_from_query, resolve_landing, search_query_from_query,
    search_query_string,
};
use crate::state::{SiteStore, use_site_store};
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
            html! { <img class="logoImg" src={url.clone()} alt="" width="24" height="24" onerror={on_error} /> }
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

    // The topbar's whole-drive search box. Its term is local state
    // mirrored from the URL's `?q=`: typing edits the mirror, submitting
    // writes the URL (and navigation back/forward re-mirrors it here).
    let search_term = use_state_eq(String::new);
    let url_term = location
        .as_ref()
        .and_then(|location| search_query_from_query(location.query_str()))
        .unwrap_or_default();
    {
        let search_term = search_term.clone();
        let mirrored = url_term.clone();
        use_effect_with(mirrored, move |term| {
            search_term.set((*term).clone());
            || {}
        });
    }

    // `/` focuses the topbar search from anywhere — except inside a field
    // being typed in, under a modal dialog, or under an open preview
    // (the `?preview=` query names one even when its overlay is the only
    // thing on screen). Modifier chords keep their browser meaning.
    {
        use_effect_with((), move |_| {
            let callback = Closure::wrap(Box::new(move |event: web_sys::KeyboardEvent| {
                if event.ctrl_key() || event.meta_key() || event.alt_key() {
                    return;
                }
                let editable = event
                    .target()
                    .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                    .map(|el| {
                        matches!(el.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT")
                            || el.get_attribute("contenteditable").is_some()
                    })
                    .unwrap_or(false);
                let dialog_present = web_sys::window()
                    .and_then(|w| w.document())
                    .and_then(|d| d.query_selector("[role=\"dialog\"]").ok().flatten())
                    .is_some();
                let preview_active = web_sys::window()
                    .and_then(|w| w.location().search().ok())
                    .and_then(|s| preview_path_from_query(&s))
                    .is_some();
                if search_blocked_by_overlay(preview_active, dialog_present) {
                    return;
                }
                if should_focus_search(&event.key(), editable) {
                    event.prevent_default();
                    if let Some(input) = web_sys::window()
                        .and_then(|w| w.document())
                        .and_then(|d| d.get_element_by_id("globalSearch"))
                    {
                        if let Ok(el) = input.dyn_into::<web_sys::HtmlElement>() {
                            let _ = el.focus();
                        }
                    }
                }
            }) as Box<dyn FnMut(web_sys::KeyboardEvent)>);
            let target: Option<web_sys::EventTarget> =
                web_sys::window().map(|w| w.unchecked_into());
            if let Some(target) = &target {
                let _ = target
                    .add_event_listener_with_callback("keydown", callback.as_ref().unchecked_ref());
            }
            move || {
                if let Some(target) = &target {
                    let _ = target.remove_event_listener_with_callback(
                        "keydown",
                        callback.as_ref().unchecked_ref(),
                    );
                }
            }
        });
    }

    // Submitting the topbar search writes `?q=` onto the current browser
    // route (or the root from a gate/admin page): the browser view reads
    // it there and shows whole-drive results over its listing. An empty
    // term navigates to the same route with no query — the clear gesture.
    let on_search_submit = {
        let search_term = search_term.clone();
        let navigator = navigator.clone();
        let pathname = pathname.clone();
        Callback::from(move |event: SubmitEvent| {
            event.prevent_default();
            let Some(navigator) = &navigator else {
                return;
            };
            let target = match Route::recognize(&pathname) {
                Some(route @ (Route::Root | Route::Browser { .. })) => route,
                _ => Route::Root,
            };
            let term = (*search_term).trim().to_string();
            if term.is_empty() {
                navigator.push(&target);
            } else {
                let _ = navigator
                    .push_with_query(&target, yew_router::query::Raw(search_query_string(&term)));
            }
        })
    };
    let on_search_input = {
        let search_term = search_term.clone();
        Callback::from(move |event: InputEvent| {
            if let Some(input) = event
                .target()
                .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok())
            {
                search_term.set(input.value());
            }
        })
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
                "NubeShelf".to_string()
            } else {
                config.site_title.clone()
            }
        })
        .unwrap_or_else(|| "NubeShelf".to_string());
    let logo = state
        .config
        .as_ref()
        .map(|config| config.site_logo.clone())
        .unwrap_or_default();

    let body = if !state.load_error.is_empty() {
        html! { <p class="notice">{ &state.load_error }</p> }
    } else if state.config.is_none() {
        html! { <p class="notice" role="status">{"加载中…"}</p> }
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
            // Skip link: the first focusable element, landing on the
            // routed view's `<main id="main-content">` (every view that
            // owns a main carries that id; the loading/error notices
            // have no main to skip to and render no landmark at all).
            <a class="skipLink" href="#main-content">{ "跳到主要内容" }</a>
            <header class="topbar">
                <span class="brand">
                    <BrandLogo value={logo} />
                    <h1 class="brandTitle">{ title }</h1>
                </span>
                <form class="topSearch" role="search" onsubmit={on_search_submit}>
                    <span class="topSearchIcon" aria-hidden="true">
                        <FlatIcon kind={FlatIconKind::Search} />
                    </span>
                    <label class="srOnly" for="globalSearch">{ "全盘搜索" }</label>
                    <input
                        id="globalSearch"
                        class="topSearchInput"
                        type="search"
                        name="q"
                        autocomplete="off"
                        spellcheck="false"
                        placeholder="搜索全盘文件…"
                        value={(*search_term).clone()}
                        oninput={on_search_input}
                    />
                    <kbd class="topSearchKbd" aria-hidden="true">{ "/" }</kbd>
                    <button class="srOnly" type="submit">{ "搜索" }</button>
                </form>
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
