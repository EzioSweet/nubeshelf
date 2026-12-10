//! The API layer: one transport (`client`) and one module per endpoint family —
//! `browser`, `preview`, `settings`, `setup`, `admin`, `state`.
//!
//! The submodules are the canonical homes; the flat re-exports below let callers write
//! `crate::api::list_path(..)` without naming the family. Every endpoint's path, method and
//! body keys were cross-checked against `src/web/api.rs`:

pub mod admin;
pub mod browser;
pub mod client;
pub mod preview;
pub mod search;
pub mod settings;
pub mod setup;
pub mod state;

pub use admin::{
    confirm_admin_enrollment, get_admin_enrollment, keeps_qr_on_failure, migrate_legacy,
    post_admin_login, recover_admin, start_otp_reset,
};
pub use browser::{UnlockResponse, list_path, post_unlock};
pub use client::{
    ApiError, Method, OkResponse, api_url, get_config, get_me, parse_error_body, request,
    request_text,
};
pub use preview::{
    absolute_download_url, download_url, preview_url, raw_text, stream_url, thumb_url,
};
pub use search::{refresh_search, search_path};
pub use settings::{
    CREDENTIAL_FIELDS, CredentialField, SETTINGS_FIELDS, SettingsForm, SettingsPayload,
    build_settings_payload, credential_changes, get_settings, is_blank, is_known_mode,
    put_settings, settings_form_from_view,
};
pub use setup::{
    AUTH_START_PATH, SetupForm, SetupPayload, TenantChoice, TenantField, cancel_setup,
    confirm_setup, default_redirect_uri, default_setup_form, get_setup_qr, join_tenant,
    post_logout, post_setup, setup_payload_from_form, split_tenant,
};
pub use state::put_progress;
