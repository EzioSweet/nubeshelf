//! The landing guard and the route table.
//!
//! A pure port of the old Solid `frontend/src/router.ts` — the precedence, the
//! unguarded admin pages, and the loop-freedom properties are that module's,
//! tested there by `router.test.ts` and here by the matrix test below. Keeping
//! the decision free of Yew and of yew-router is what lets it be tested on the
//! host; `app.rs`'s shell only feeds it `/api/config` + `/api/me` and navigates
//! on the answer.
//!
//! One deliberate deviation from the Task 4 brief's Step 1 snippet: it asserts
//! `landing_redirect(Landing::Browser, "/admin") == Some("/")`, but `router.ts`
//! (and the brief's own Step 3: "`/admin` 和 recover 不被重定向") say `/admin` is
//! never redirected. Bouncing it would also make the admin page unreachable on
//! a configured instance — `/admin` is where settings live. The TS behaviour
//! wins; see the task-4 report.

use yew_router::Routable;

use crate::lib::path::normalize_drive_path;
use crate::types::Config;

/// Which screen the root route shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Landing {
    Setup,
    Admin,
    Authorize,
    Browser,
}

/// Resolves the landing screen. The order is the spec's (§6.1), and every step
/// is a fact the previous one cannot answer:
///
/// 1. `setup_required` → `Setup`. Nothing works before the drive is configured
///    once, and `/setup` is the only screen that can configure it — even for a
///    visitor who is somehow already the admin.
/// 2. `public_access: false` and no admin session → `Admin`. A private
///    instance serves no read at all, so the login is the only thing to offer.
/// 3. An admin whose drive is not connected yet → `Authorize`. Settings are
///    saved but there is no refresh token, and only a browser round trip to
///    Microsoft can fix that.
/// 4. Otherwise the file browser — including for a public visitor on an
///    unauthorised instance, who gets the read-only browser page. `/authorize`
///    is the admin's screen, so sending a stranger there would be a dead end.
pub fn resolve_landing(config: &Config, admin_authenticated: bool) -> Landing {
    if config.setup_required {
        return Landing::Setup;
    }
    if !config.public_access && !admin_authenticated {
        return Landing::Admin;
    }
    if !config.authorized && admin_authenticated {
        return Landing::Authorize;
    }
    Landing::Browser
}

/// The route each gate landing owns. `browser` is not a key: the file browser
/// is the catch-all, so "browser" means "the page you are already on".
fn landing_route(landing: Landing) -> Option<&'static str> {
    match landing {
        Landing::Setup => Some("/setup"),
        Landing::Admin => Some("/admin"),
        Landing::Authorize => Some("/authorize"),
        Landing::Browser => None,
    }
}

/// The three gate routes.
const GATE_ROUTES: [&str; 3] = ["/setup", "/admin", "/authorize"];

/// The two admin pages, which the guard never claims: they decide what to show
/// from their own state, and bouncing either would make the flows they exist
/// for unreachable (spec §6.1 rule 2).
const UNGUARDED_ROUTES: [&str; 2] = ["/admin", "/admin/recover"];

/// Reduces a pathname to the form the landing decision compares against: no
/// query, no hash, no trailing slash (except on the root itself).
pub fn normalize_pathname(path: &str) -> String {
    let bare = path.split(['?', '#']).next().unwrap_or("");
    if bare.len() <= 1 {
        return "/".to_string();
    }
    bare.strip_suffix('/').unwrap_or(bare).to_string()
}

/// True when `path` names one of the three gate routes — and only a gate route.
pub fn is_gate_route(path: &str) -> bool {
    GATE_ROUTES.contains(&normalize_pathname(path).as_str())
}

fn is_unguarded_route(path: &str) -> bool {
    UNGUARDED_ROUTES.contains(&path)
}

/// Where the landing decision sends the visitor from `path`, or `None` to stay.
///
/// - `/admin` and `/admin/recover` are never redirected away from, for any
///   landing: they own their own state.
/// - A gate landing redirects from anywhere except its own route.
/// - The `browser` landing owns no route, so a drive path or the root is left
///   alone, and only a gate route is moved forward — to `/`.
///
/// The answer is never the current path, so following it once always settles
/// the decision. `/login` is deliberately not a gate route: it is a redirect
/// route to `/admin` in the route table below.
pub fn landing_redirect(landing: Landing, path: &str) -> Option<String> {
    let current = normalize_pathname(path);
    if is_unguarded_route(&current) {
        return None;
    }
    if landing == Landing::Browser {
        return if is_gate_route(&current) {
            Some("/".to_string())
        } else {
            None
        };
    }
    let target = landing_route(landing)?;
    if current == target {
        None
    } else {
        Some(target.to_string())
    }
}

/// The route table. Declaration order is match precedence in yew-router 0.20:
/// every named page is tried before the `/*path` catch-all, so `/admin/me`
/// (a directory literally called `admin`) falls through to the browser while
/// `/admin` and `/admin/recover` keep the pages the old Solid table gave them.
/// `Root` precedes the catch-all so `/` is the root rather than an empty splat;
/// the shell renders the browser placeholder for both.
#[derive(Debug, Clone, PartialEq, Routable)]
pub enum Route {
    #[at("/")]
    Root,
    #[at("/setup")]
    Setup,
    #[at("/admin")]
    Admin,
    #[at("/admin/recover")]
    AdminRecover,
    #[at("/login")]
    Login,
    #[at("/authorize")]
    Authorize,
    #[at("/*path")]
    Browser { path: String },
}

/// The query key the open preview lives under (`?preview=<drive path>`).
pub const PREVIEW_PARAM: &str = "preview";

/// The preview path a raw query string names, or `None` when no preview is open.
///
/// Reads the *first* `preview` value (a hand-typed URL may repeat the key); an
/// empty value counts as closed, mirroring the old overlay's close-by-emptying.
///
/// Accepts the query with or without its leading `?`: the one production
/// caller feeds this `gloo_history::Location::query_str()`, which keeps the
/// `?` (gloo's `query()` parser strips it, `query_str()` does not), so the
/// marker must be dropped here or the first key parses as `?preview` and
/// never matches.
pub fn preview_path_from_query(query: &str) -> Option<String> {
    let query = query.strip_prefix('?').unwrap_or(query);
    // form_urlencoded decodes `+` back to a space and `%XX` back to bytes —
    // the exact inverse of `preview_query_string`, like the old pair
    // (`URLSearchParams` out, router query record in).
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if key == PREVIEW_PARAM {
            return if value.is_empty() {
                None
            } else {
                Some(value.into_owned())
            };
        }
    }
    None
}

/// The `preview=…` query string for `preview`, form-urlencoded like the API
/// client builds its queries (`+` for a space, everything else escaped).
pub fn preview_query_string(preview: &str) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    serializer.append_pair(PREVIEW_PARAM, preview);
    serializer.finish()
}

/// The query key the whole-drive search lives under (`?q=<term>`). It
/// shares the query string with `preview` without either reader seeing
/// the other's key: opening a result writes `preview` (dropping `q`),
/// and the back button brings the search entry back whole.
pub const SEARCH_PARAM: &str = "q";

/// The search term a raw query string names, or `None` when no search is
/// running. First value wins, `?` prefix accepted — the same wire rules
/// as [`preview_path_from_query`]. An empty value is `Some("")`: the
/// caller decides blank means no search.
pub fn search_query_from_query(query: &str) -> Option<String> {
    let query = query.strip_prefix('?').unwrap_or(query);
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if key == SEARCH_PARAM {
            return Some(value.into_owned());
        }
    }
    None
}

/// The `q=…` query string for `term`, form-urlencoded like the preview's.
pub fn search_query_string(term: &str) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    serializer.append_pair(SEARCH_PARAM, term);
    serializer.finish()
}

/// The route a decoded drive path names: `/` is the root, anything else
/// the catch-all without its leading slash.
pub fn route_for_drive_path(drive_path: &str) -> Route {
    let normalized = normalize_drive_path(drive_path);
    if normalized == "/" {
        Route::Root
    } else {
        Route::Browser {
            path: normalized.trim_start_matches('/').to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Config;

    /// `config(setup_required, public_access, authorized, admin_configured)`.
    fn config(
        setup_required: bool,
        public_access: bool,
        authorized: bool,
        admin_configured: bool,
    ) -> Config {
        Config {
            site_title: "我的网盘".to_string(),
            site_logo: String::new(),
            public_access,
            admin_configured,
            setup_required,
            migration_required: false,
            authorized,
        }
    }

    #[test]
    fn resolve_landing_brief_cases() {
        // Brief-verbatim cases (Step 1).
        assert_eq!(
            resolve_landing(&config(true, true, false, false), true),
            Landing::Setup
        );
        assert_eq!(
            resolve_landing(&config(false, false, false, true), false),
            Landing::Admin
        );
        assert_eq!(
            resolve_landing(&config(false, false, false, true), true),
            Landing::Authorize
        );
    }

    #[test]
    fn landing_redirect_never_bounces_admin_pages() {
        // Brief Step 3 prose + router.ts: `/admin` and `/admin/recover` are never
        // redirected, for any landing. (The Step 1 snippet's
        // `Browser, "/admin" -> Some("/")` contradicts both; see task report.)
        for landing in [
            Landing::Setup,
            Landing::Admin,
            Landing::Authorize,
            Landing::Browser,
        ] {
            for path in [
                "/admin",
                "/admin/",
                "/admin/recover",
                "/admin/recover/",
                "/admin?x=1",
            ] {
                assert_eq!(
                    landing_redirect(landing, path),
                    None,
                    "{landing:?} from {path}"
                );
            }
        }
        assert_eq!(landing_redirect(Landing::Setup, "/admin/recover"), None);
        // A gate route the browser landing owns no route for moves forward to `/`.
        assert_eq!(
            landing_redirect(Landing::Browser, "/setup"),
            Some("/".into())
        );
        assert_eq!(landing_redirect(Landing::Browser, "/"), None);
    }

    #[test]
    fn resolve_landing_full_matrix_matches_old_router() {
        // The 16-row matrix from router.test.ts.
        let cases: [(bool, bool, bool, bool, Landing); 16] = [
            (true, true, true, true, Landing::Setup),
            (true, true, true, false, Landing::Setup),
            (true, true, false, true, Landing::Setup),
            (true, true, false, false, Landing::Setup),
            (true, false, true, true, Landing::Setup),
            (true, false, true, false, Landing::Setup),
            (true, false, false, true, Landing::Setup),
            (true, false, false, false, Landing::Setup),
            (false, true, true, true, Landing::Browser),
            (false, true, true, false, Landing::Browser),
            (false, true, false, true, Landing::Authorize),
            (false, true, false, false, Landing::Browser),
            (false, false, true, true, Landing::Browser),
            (false, false, true, false, Landing::Admin),
            (false, false, false, true, Landing::Authorize),
            (false, false, false, false, Landing::Admin),
        ];
        for (setup, public, authorized, admin, expected) in cases {
            assert_eq!(
                resolve_landing(&config(setup, public, authorized, true), admin),
                expected,
                "setup={setup} public={public} authorized={authorized} admin={admin}"
            );
        }
    }

    #[test]
    fn landing_redirect_full_table_matches_old_router() {
        // The case table from router.test.ts, ported row for row.
        let cases: [(Landing, &str, Option<&str>); 22] = [
            (Landing::Setup, "/", Some("/setup")),
            (Landing::Setup, "/setup", None),
            (Landing::Setup, "/authorize", Some("/setup")),
            (Landing::Setup, "/相册/2024", Some("/setup")),
            (Landing::Setup, "/login", Some("/setup")),
            (Landing::Admin, "/", Some("/admin")),
            (Landing::Admin, "/setup", Some("/admin")),
            (Landing::Admin, "/login", Some("/admin")),
            (Landing::Admin, "/admin", None),
            (Landing::Admin, "/authorize", Some("/admin")),
            (Landing::Admin, "/相册/2024", Some("/admin")),
            (Landing::Authorize, "/", Some("/authorize")),
            (Landing::Authorize, "/setup", Some("/authorize")),
            (Landing::Authorize, "/login", Some("/authorize")),
            (Landing::Authorize, "/authorize", None),
            (Landing::Authorize, "/相册/2024", Some("/authorize")),
            (Landing::Browser, "/", None),
            (Landing::Browser, "/login", None),
            (Landing::Browser, "/相册/2024", None),
            (Landing::Browser, "/setup", Some("/")),
            (Landing::Browser, "/authorize", Some("/")),
            (Landing::Browser, "/相册/2024", None),
        ];
        for (landing, path, expected) in cases {
            assert_eq!(
                landing_redirect(landing, path).as_deref(),
                expected,
                "{landing:?} from {path}"
            );
        }
        // Idempotent and never the current path (the router.test.ts sweep).
        for landing in [
            Landing::Setup,
            Landing::Admin,
            Landing::Authorize,
            Landing::Browser,
        ] {
            for path in [
                "/",
                "/setup",
                "/login",
                "/admin",
                "/admin/recover",
                "/authorize",
                "/相册/2024",
            ] {
                if let Some(target) = landing_redirect(landing, path) {
                    assert_ne!(target, normalize_pathname(path), "{landing:?} from {path}");
                    assert_eq!(
                        landing_redirect(landing, &target),
                        None,
                        "{landing:?} via {path} -> {target}"
                    );
                }
            }
        }
    }

    #[test]
    fn route_recognize_and_to_path() {
        use yew_router::Routable;
        assert_eq!(Route::recognize("/"), Some(Route::Root));
        assert_eq!(Route::recognize("/setup"), Some(Route::Setup));
        assert_eq!(Route::recognize("/admin"), Some(Route::Admin));
        assert_eq!(
            Route::recognize("/admin/recover"),
            Some(Route::AdminRecover)
        );
        assert_eq!(Route::recognize("/login"), Some(Route::Login));
        assert_eq!(Route::recognize("/authorize"), Some(Route::Authorize));
        // A directory called "admin" below the admin page is a browser path.
        assert_eq!(
            Route::recognize("/admin/me"),
            Some(Route::Browser {
                path: "admin/me".to_string()
            })
        );
        assert_eq!(
            Route::recognize("/相册/2024"),
            Some(Route::Browser {
                path: "相册/2024".to_string()
            })
        );
        assert_eq!(Route::Setup.to_path(), "/setup");
        assert_eq!(Route::Root.to_path(), "/");
    }

    #[test]
    fn route_splat_is_percent_decoded_by_yew_router() {
        // yew-router decodes splat params on recognize and encodes on
        // to_path, so BrowserView joins the splat instead of decoding again
        // (a second decode would corrupt a name literally containing %20).
        assert_eq!(
            Route::recognize("/%E7%9B%B8%E5%86%8C/2024"),
            Some(Route::Browser {
                path: "相册/2024".to_string()
            })
        );
        assert_eq!(
            Route::recognize("/My%2520Photos"),
            Some(Route::Browser {
                path: "My%20Photos".to_string()
            })
        );
        assert_eq!(
            Route::Browser {
                path: "相册/100% #1".to_string()
            }
            .to_path(),
            "/%E7%9B%B8%E5%86%8C/100%25%20%231"
        );
    }

    #[test]
    fn preview_query_round_trip_and_first_value_wins() {
        let nasty = "/相册/100% #1.mp4";
        let query = preview_query_string(nasty);
        assert_eq!(preview_path_from_query(&query), Some(nasty.to_string()));
        assert_eq!(
            preview_path_from_query("preview=%2F%E7%9B%B8%E5%86%8C%2Fa.jpg"),
            Some("/相册/a.jpg".to_string())
        );
        assert_eq!(
            preview_path_from_query("preview=/a.jpg&preview=/b.jpg"),
            Some("/a.jpg".to_string())
        );
        assert_eq!(preview_path_from_query("preview="), None);
        assert_eq!(preview_path_from_query(""), None);
        assert_eq!(preview_path_from_query("other=1"), None);
    }

    #[test]
    fn search_query_round_trip_and_coexists_with_preview() {
        let nasty = "cat & dog 相册";
        let query = search_query_string(nasty);
        assert_eq!(search_query_from_query(&query), Some(nasty.to_string()));
        // Both keys in one string: each reader takes its own first value.
        let both = format!("{}&{}", preview_query_string("/a.jpg"), query);
        assert_eq!(preview_path_from_query(&both), Some("/a.jpg".to_string()));
        assert_eq!(search_query_from_query(&both), Some(nasty.to_string()));
        let both_reversed = format!("{}&{}", query, preview_query_string("/a.jpg"));
        assert_eq!(
            search_query_from_query(&both_reversed),
            Some(nasty.to_string())
        );
        // Leading `?` (gloo wire format) is accepted; empty stays Some("").
        assert_eq!(
            search_query_from_query(&format!("?{query}")),
            Some(nasty.to_string())
        );
        assert_eq!(search_query_from_query("?q="), Some(String::new()));
        assert_eq!(search_query_from_query(""), None);
        assert_eq!(search_query_from_query("preview=/a.jpg"), None);
    }

    #[test]
    fn route_for_drive_path_names_root_and_children() {
        assert_eq!(route_for_drive_path("/"), Route::Root);
        assert_eq!(route_for_drive_path(""), Route::Root);
        assert_eq!(
            route_for_drive_path("/相册/2024/"),
            Route::Browser {
                path: "相册/2024".to_string()
            }
        );
    }

    #[test]
    fn preview_path_from_query_accepts_gloo_location_wire_format() {
        // Regression (Task 12 fix round 1, defect 1): the browser view feeds
        // this fn `gloo_history::Location::query_str()`, which returns the
        // query WITH its leading `?` (gloo-history's `query()` strips the
        // `?` before parsing; `query_str()` does not). Parsed verbatim, the
        // first key is `?preview` and never matches. The fn must therefore
        // accept the `?`-prefixed wire format as well as the bare one the
        // cases above use.
        let nasty = "/相册/100% #1.mp4";
        let with_marker = format!("?{}", preview_query_string(nasty));
        assert_eq!(
            preview_path_from_query(&with_marker),
            Some(nasty.to_string())
        );
        assert_eq!(
            preview_path_from_query("?preview=%2F%E7%9B%B8%E5%86%8C%2Fa.jpg"),
            Some("/相册/a.jpg".to_string())
        );
        // First value still wins behind the marker.
        assert_eq!(
            preview_path_from_query("?preview=/a.jpg&preview=/b.jpg"),
            Some("/a.jpg".to_string())
        );
        // Empty preview behind the marker still counts as closed.
        assert_eq!(preview_path_from_query("?preview="), None);
        assert_eq!(preview_path_from_query("?"), None);
        assert_eq!(preview_path_from_query("?other=1"), None);
    }
}
