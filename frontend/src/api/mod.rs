//! The API layer: one transport (`client`) and one module per endpoint family, mirroring the
//! old SolidJS `frontend/src/api/*.ts` split — `browser`, `preview`, `settings`, `setup`,
//! `admin`, `state`.
//!
//! The submodules are the canonical homes; the flat re-exports below let callers write
//! `crate::api::list_path(..)` without naming the family. Every endpoint's path, method and
//! body keys were cross-checked against `src/web/api.rs`:

pub mod admin;
pub mod browser;
pub mod client;
pub mod preview;
pub mod settings;
pub mod setup;
pub mod state;

pub use admin::{
    confirm_admin_enrollment, get_admin_enrollment, keeps_qr_on_failure, migrate_legacy,
    post_admin_login, recover_admin, start_otp_reset,
};
pub use browser::{list_path, post_unlock, UnlockResponse};
pub use client::{
    api_url, get_config, get_me, parse_error_body, request, request_text, ApiError, Method,
    OkResponse,
};
pub use preview::{download_url, preview_url, raw_text, stream_url, thumb_url};
pub use settings::{
    build_settings_payload, credential_changes, get_settings, is_blank, is_known_mode,
    put_settings, settings_form_from_view, CredentialField, SettingsForm, SettingsPayload,
    CREDENTIAL_FIELDS, SETTINGS_FIELDS,
};
pub use setup::{
    cancel_setup, confirm_setup, default_redirect_uri, default_setup_form, get_setup_qr,
    join_tenant, post_logout, post_setup, setup_payload_from_form, split_tenant, SetupForm,
    SetupPayload, TenantChoice, TenantField, AUTH_START_PATH,
};
pub use state::{
    add_favorite, add_recent, list_favorites, list_recent, put_progress, remove_favorite,
};
