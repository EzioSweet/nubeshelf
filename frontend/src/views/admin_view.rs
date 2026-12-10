//! 管理员页 — the one address the admin's controls live behind.
//!
//! A port of the old Solid `AdminView.tsx`. Three states, decided here
//! rather than by the landing guard, and that is deliberate: `/admin` and
//! `/admin/recover` are exempt from the guard's redirects because none of
//! the states is a place the guard could send anyone *to*.
//!
//! 1. **Not the admin** → `AdminLogin`, opening on the door the instance
//!    still has: a legacy password to migrate with, a one-time token to
//!    redeem, or an authenticator to type a code from. `/admin/recover`
//!    forces the recovery door even when a code would work.
//! 2. **The admin** → `AdminSettings`, which owns its own page, card,
//!    title and connection banner; this component contributes only the
//!    branch.

use stylist::Style;
use stylist::css;
use yew::prelude::*;

use crate::state::site::SiteStore;
use crate::types::Config;

use super::admin_login::AdminLogin;
use super::admin_settings::AdminSettings;

#[derive(Properties, PartialEq)]
pub struct AdminViewProps {
    /// The `/api/config` payload the shell fetched — what this page
    /// decides from.
    pub config: Config,
    /// `/api/me.adminAuthenticated`: whether this browser already holds an
    /// admin session.
    pub admin_authenticated: bool,
    /// The site store, handed to both branches so a login, a save or a
    /// reset can re-read `/api/config` + `/api/me` through the shell.
    pub site: SiteStore,
    /// True on `/admin/recover`, which is the same page with the recovery
    /// door already open.
    pub recover: bool,
}

/// Which door the login page opens on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginMode {
    Migrate,
    Recover,
    Login,
}

/// `recover` wins, then the migration a legacy instance needs.
///
/// Only a caller with no session needs a non-code door: an admin who is
/// already logged in reaches the settings, and an instance with an
/// authenticator has a code to type.
pub fn login_mode(recover: bool, migration_required: bool, admin_authenticated: bool) -> LoginMode {
    if recover {
        return LoginMode::Recover;
    }
    if migration_required && !admin_authenticated {
        return LoginMode::Migrate;
    }
    LoginMode::Login
}

fn admin_view_style() -> Style {
    Style::new(css!(
        r##"
        display: flex;
        flex: 1;
        justify-content: center;
        padding: var(--space-6) var(--space-4);
        "##
    ))
    .expect("built-in component stylesheet must parse")
}

#[function_component(AdminView)]
pub fn admin_view(props: &AdminViewProps) -> Html {
    if props.admin_authenticated {
        // The signed-in branch, and nothing else: `AdminSettings` owns
        // the page, the card, the title and the unconnected-drive notice,
        // because all four are about the settings rather than the branch.
        html! {
            <AdminSettings
                authorized={props.config.authorized}
                site={props.site.clone()}
            />
        }
    } else {
        let style = admin_view_style();
        html! {
            <main id="main-content" class={style.get_class_name().to_string()}>
                <AdminLogin
                    mode={login_mode(
                        props.recover,
                        props.config.migration_required,
                        props.admin_authenticated,
                    )}
                    migration_required={props.config.migration_required}
                    config={props.config.clone()}
                    site={props.site.clone()}
                />
            </main>
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_mode_recover_wins_migration_second_login_last() {
        // `/admin/recover` forces recovery even when a legacy password exists
        // or a session is already held — the CLI copy points at that door.
        assert_eq!(login_mode(true, true, false), LoginMode::Recover);
        assert_eq!(login_mode(true, false, false), LoginMode::Recover);
        assert_eq!(login_mode(true, true, true), LoginMode::Recover);
        // Migration only for a caller with no session: an admin who is
        // already logged in reaches the settings, never this fn's answer.
        assert_eq!(login_mode(false, true, false), LoginMode::Migrate);
        assert_eq!(login_mode(false, true, true), LoginMode::Login);
        assert_eq!(login_mode(false, false, false), LoginMode::Login);
        assert_eq!(login_mode(false, false, true), LoginMode::Login);
    }
}
