//! The setup wizard's API calls and the pure mapping behind its form.
//!
//! Setup is two-phase: `POST /api/setup` *stages* the settings, a TOTP secret and a
//! pending-enrollment record, and answers with the QR of that secret; only
//! `POST /api/setup/confirm`, holding a six-digit code from that QR, commits anything.
//!
//! The site password is gone from the product — access is the `publicAccess` switch — so
//! neither the form nor the payload has a password field: `SetupBody` has no such key, and a
//! body that still sent one would be silently ignored.

use serde::Serialize;

use crate::types::{Enrollment, StreamMode};

use super::client::{json_body, request, ApiError, Method, OkResponse};

/// The address that starts the Microsoft sign-in; the browser follows the 302 itself.
pub const AUTH_START_PATH: &str = "/api/auth/start";

/// The OAuth callback path the backend registers with Microsoft.
const CALLBACK_PATH: &str = "/api/auth/callback";

/// The callback address a visitor must register in Azure for *this* origin.
///
/// Trailing slashes are stripped: the backend compares the stored value byte for byte against
/// what it sends Microsoft, and `https://x//api/auth/callback` is a different registration. An
/// empty origin yields the same-origin path, which is what a non-browser caller gets.
pub fn default_redirect_uri(origin: &str) -> String {
    format!("{}{CALLBACK_PATH}", origin.trim_end_matches('/'))
}

/// The tenant select: the two presets, or a tenant id typed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TenantChoice {
    Organizations,
    Consumers,
    Custom,
}

impl TenantChoice {
    fn preset(self) -> Option<&'static str> {
        match self {
            TenantChoice::Organizations => Some("organizations"),
            TenantChoice::Consumers => Some("consumers"),
            TenantChoice::Custom => None,
        }
    }
}

/// The tenant field split the way the form needs it: a select value plus the custom text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TenantField {
    pub choice: TenantChoice,
    pub custom: String,
}

/// Splits a stored tenant onto the select. Anything that is not one of the two presets is a
/// tenant id, so it goes to the custom field; an empty tenant reads as `organizations`, which
/// is the backend's own default.
pub fn split_tenant(value: &str) -> TenantField {
    let value = value.trim();
    if value == "consumers" {
        TenantField {
            choice: TenantChoice::Consumers,
            custom: String::new(),
        }
    } else if value == "organizations" || value.is_empty() {
        TenantField {
            choice: TenantChoice::Organizations,
            custom: String::new(),
        }
    } else {
        TenantField {
            choice: TenantChoice::Custom,
            custom: value.to_string(),
        }
    }
}

/// The tenant to submit: the preset, or the trimmed custom text (empty when nothing was typed).
pub fn join_tenant(field: &TenantField) -> String {
    match field.choice.preset() {
        Some(preset) => preset.to_string(),
        None => field.custom.trim().to_string(),
    }
}

/// The setup form's state, one field per input — and no site password, because the field no
/// longer exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupForm {
    pub tenant: TenantField,
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
    pub site_title: String,
    pub site_logo: String,
    pub root_path: String,
    pub stream_mode: StreamMode,
}

/// The wizard's starting values.
///
/// Built locally rather than prefilled from the server: `/api/config` carries no Azure prefill,
/// and `/setup` is only reachable on an instance that has never been configured — so there is
/// nothing stored to prefill *from*. `redirectUri` is the one field that is not a constant:
/// only the visiting origin knows it.
pub fn default_setup_form(origin: &str) -> SetupForm {
    SetupForm {
        tenant: TenantField {
            choice: TenantChoice::Organizations,
            custom: String::new(),
        },
        client_id: String::new(),
        client_secret: String::new(),
        redirect_uri: default_redirect_uri(origin),
        site_title: "我的网盘".to_string(),
        site_logo: String::new(),
        root_path: "/".to_string(),
        stream_mode: StreamMode::Redirect,
    }
}

/// The body of `POST /api/setup` — all eight fields, always, and no password.
///
/// The backend deserialises every field with `#[serde(default)]` and stages the whole
/// `Settings` struct, so an omitted key silently stages an empty value: leaving `siteLogo`
/// out would blank the logo. `clientSecret` is read as *keep-if-empty* by the backend,
/// exactly as `PUT /api/settings` reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupPayload {
    pub tenant: String,
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
    pub site_title: String,
    pub site_logo: String,
    pub root_path: String,
    pub stream_mode: StreamMode,
}

/// Turns the form into the full payload. The identifiers are trimmed (the backend compares or
/// parses them, so surrounding space is noise); the secret is opaque, so trimming it would
/// change what is stored; the title and logo are stored as typed.
pub fn setup_payload_from_form(form: &SetupForm) -> SetupPayload {
    SetupPayload {
        tenant: join_tenant(&form.tenant),
        client_id: form.client_id.trim().to_string(),
        client_secret: form.client_secret.clone(),
        redirect_uri: form.redirect_uri.trim().to_string(),
        site_title: form.site_title.clone(),
        site_logo: form.site_logo.clone(),
        root_path: form.root_path.trim().to_string(),
        stream_mode: form.stream_mode,
    }
}

/// `POST /api/setup`: stage the settings and a TOTP secret, and return that secret's QR.
/// **Nothing is committed here.** A second call while a record is live answers
/// `enrollment_in_progress` rather than silently replacing the secret.
pub async fn post_setup(payload: &SetupPayload) -> Result<Enrollment, ApiError> {
    let body = json_body(payload)?;
    request(Method::Post, "/api/setup", Some(body)).await
}

/// `GET /api/setup/qr`: re-read the QR of the enrollment this browser started — so a refresh
/// or a second tab does not strand the owner in front of an enrollment they cannot complete.
pub async fn get_setup_qr() -> Result<Enrollment, ApiError> {
    request(Method::Get, "/api/setup/qr", None).await
}

/// The body of both confirm endpoints: six digits and nothing else.
#[derive(Debug, Serialize)]
pub(crate) struct CodeBody<'a> {
    pub code: &'a str,
}

/// `POST /api/setup/confirm`: check the code, then commit everything at once.
pub async fn confirm_setup(code: &str) -> Result<OkResponse, ApiError> {
    let body = json_body(&CodeBody { code })?;
    request(Method::Post, "/api/setup/confirm", Some(body)).await
}

/// `DELETE /api/setup`: cancel the enrollment this browser started and let the wizard start
/// over — the only escape for an owner who lost the code.
pub async fn cancel_setup() -> Result<OkResponse, ApiError> {
    request(Method::Delete, "/api/setup", None).await
}

/// `POST /api/logout`: clears the admin session cookie. The endpoint answers 200 whatever the
/// caller's state, so there is nothing to handle beyond the shared error envelope.
pub async fn post_logout() -> Result<OkResponse, ApiError> {
    request(Method::Post, "/api/logout", None).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_form() -> SetupForm {
        SetupForm {
            tenant: TenantField {
                choice: TenantChoice::Organizations,
                custom: String::new(),
            },
            client_id: "cid".to_string(),
            client_secret: String::new(),
            redirect_uri: "https://x/api/auth/callback".to_string(),
            site_title: "我的网盘".to_string(),
            site_logo: String::new(),
            root_path: "/".into(),
            stream_mode: StreamMode::Redirect,
        }
    }

    #[test]
    fn default_redirect_uri_appends_the_callback_path() {
        assert_eq!(
            default_redirect_uri("https://x"),
            "https://x/api/auth/callback"
        );
        assert_eq!(
            default_redirect_uri("https://x/"),
            "https://x/api/auth/callback"
        );
        assert_eq!(
            default_redirect_uri("https://x///"),
            "https://x/api/auth/callback"
        );
        assert_eq!(
            default_redirect_uri("http://127.0.0.1:3000/"),
            "http://127.0.0.1:3000/api/auth/callback"
        );
        assert_eq!(default_redirect_uri(""), "/api/auth/callback");
        assert_eq!(default_redirect_uri("/"), "/api/auth/callback");
    }

    #[test]
    fn split_and_join_tenant_round_trip_the_presets_and_custom() {
        assert_eq!(
            split_tenant("organizations"),
            TenantField {
                choice: TenantChoice::Organizations,
                custom: String::new()
            }
        );
        assert_eq!(
            split_tenant("consumers"),
            TenantField {
                choice: TenantChoice::Consumers,
                custom: String::new()
            }
        );
        assert_eq!(
            split_tenant("contoso.onmicrosoft.com"),
            TenantField {
                choice: TenantChoice::Custom,
                custom: "contoso.onmicrosoft.com".to_string()
            }
        );
        // Empty defaults to organizations, as the backend does.
        for empty in ["", "   "] {
            assert_eq!(
                split_tenant(empty).choice,
                TenantChoice::Organizations,
                "{empty:?}"
            );
        }
        assert_eq!(
            join_tenant(&TenantField {
                choice: TenantChoice::Consumers,
                custom: String::new()
            }),
            "consumers"
        );
        // The custom text is trimmed on the way out.
        assert_eq!(
            join_tenant(&TenantField {
                choice: TenantChoice::Custom,
                custom: "  consumers  ".to_string()
            }),
            "consumers"
        );
        assert_eq!(
            join_tenant(&TenantField {
                choice: TenantChoice::Custom,
                custom: "   ".to_string()
            }),
            ""
        );
    }

    #[test]
    fn default_setup_form_starts_from_the_documented_defaults() {
        let form = default_setup_form("https://drive.example.com");
        assert_eq!(form.tenant.choice, TenantChoice::Organizations);
        assert_eq!(form.tenant.custom, "");
        assert_eq!(form.client_id, "");
        assert_eq!(form.client_secret, "");
        assert_eq!(form.site_title, "我的网盘");
        assert_eq!(form.site_logo, "");
        assert_eq!(form.root_path, "/");
        assert_eq!(form.stream_mode, StreamMode::Redirect);
        assert_eq!(
            form.redirect_uri,
            "https://drive.example.com/api/auth/callback"
        );
        assert_eq!(default_setup_form("").redirect_uri, "/api/auth/callback");
    }

    #[test]
    fn setup_payload_carries_all_eight_fields_and_no_site_password() {
        let payload = setup_payload_from_form(&sample_form());
        let wire = serde_json::to_string(&payload).unwrap();
        let value: serde_json::Value = serde_json::from_str(&wire).unwrap();
        let mut keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "clientId",
                "clientSecret",
                "redirectUri",
                "rootPath",
                "siteLogo",
                "siteTitle",
                "streamMode",
                "tenant"
            ]
        );
        assert!(!wire.contains("sitePassword"), "{wire}");
        assert_eq!(
            wire,
            r#"{"tenant":"organizations","clientId":"cid","clientSecret":"","redirectUri":"https://x/api/auth/callback","siteTitle":"我的网盘","siteLogo":"","rootPath":"/","streamMode":"redirect"}"#
        );
    }

    #[test]
    fn setup_payload_trims_identifiers_but_not_the_secret() {
        let mut form = sample_form();
        form.tenant = TenantField {
            choice: TenantChoice::Custom,
            custom: "contoso.onmicrosoft.com".to_string(),
        };
        form.client_id = "  cid  ".to_string();
        form.client_secret = " s3cret ".to_string();
        form.redirect_uri = " https://x/api/auth/callback ".to_string();
        form.site_logo = "🗂️".to_string();
        form.root_path = " /Media ".into();
        form.stream_mode = StreamMode::Proxy;
        let payload = setup_payload_from_form(&form);
        assert_eq!(payload.tenant, "contoso.onmicrosoft.com");
        assert_eq!(payload.client_id, "cid");
        assert_eq!(payload.redirect_uri, "https://x/api/auth/callback");
        assert_eq!(payload.root_path, "/Media");
        assert_eq!(payload.client_secret, " s3cret ");
        assert_eq!(payload.site_logo, "🗂️");
        // A blank secret is sent blank, which the server reads as keep.
        assert_eq!(setup_payload_from_form(&sample_form()).client_secret, "");
    }
}
