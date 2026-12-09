//! The admin's own endpoints: TOTP login, the two ownership proofs, and the enrollment they stage.
//!
//! The *body key names* are load-bearing here: `MigrateBody` has one field called `password`,
//! `RecoverBody` one called `token`, `OtpStartBody` one called `currentCode` — every one of them
//! `#[serde(default)]` server-side, so a renamed key deploys cleanly and fails at run time as a
//! 401 that reads exactly like a wrong credential. The tests below pin each body field by name.

use serde::Serialize;

use crate::types::Enrollment;

use super::client::{json_body, request, ApiError, Method, OkResponse};
use super::setup::CodeBody;

/// The body of `POST /api/admin/migrate`: the instance's old site password, sent verbatim.
#[derive(Debug, Serialize)]
struct PasswordBody<'a> {
    password: &'a str,
}

/// The body of `POST /api/admin/recover`: the one-time token minted on the host.
#[derive(Debug, Serialize)]
struct TokenBody<'a> {
    token: &'a str,
}

/// The body of `POST /api/admin/otp/start`: the code from the *current* authenticator — a
/// different secret from the pending one the confirm checks, hence its own name.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct OtpStartBody<'a> {
    current_code: &'a str,
}

/// `POST /api/login`: verify a six-digit TOTP code and mint the admin session.
///
/// `401 unauthorized` for a wrong code, `401 otp_replayed` for a correct code whose step is
/// already spent, `429 rate_limited` once the budget is gone, `400 bad_request` on an instance
/// with no authenticator bound yet.
pub async fn post_admin_login(code: &str) -> Result<OkResponse, ApiError> {
    let body = json_body(&CodeBody { code })?;
    request(Method::Post, "/api/login", Some(body)).await
}

/// `POST /api/admin/migrate`: prove ownership with the legacy site password, then stage a TOTP
/// enrollment. The password is opaque bytes and goes verbatim. An instance with no legacy
/// password at all answers `403 recovery_required`, which names the local command instead.
pub async fn migrate_legacy(password: &str) -> Result<Enrollment, ApiError> {
    let body = json_body(&PasswordBody { password })?;
    request(Method::Post, "/api/admin/migrate", Some(body)).await
}

/// `POST /api/admin/recover`: redeem the one-time token from `nubeshelf admin recovery` and stage
/// an enrollment. The ticket is consumed atomically with the staging, so it cannot be spent twice.
pub async fn recover_admin(token: &str) -> Result<Enrollment, ApiError> {
    let body = json_body(&TokenBody { token })?;
    request(Method::Post, "/api/admin/recover", Some(body)).await
}

/// `GET /api/admin/enrollment`: re-read the QR of the enrollment this browser started.
/// Credentialed by the enrollment cookie rather than by a session — migration and recovery are
/// reached by a caller who has no session yet, which is their whole point.
pub async fn get_admin_enrollment() -> Result<Enrollment, ApiError> {
    request(Method::Get, "/api/admin/enrollment", None).await
}

/// `POST /api/admin/enrollment/confirm`: check the new code, then commit the migration,
/// recovery or reset — one batch, followed by a fresh session at the new version.
pub async fn confirm_admin_enrollment(code: &str) -> Result<OkResponse, ApiError> {
    let body = json_body(&CodeBody { code })?;
    request(Method::Post, "/api/admin/enrollment/confirm", Some(body)).await
}

/// `POST /api/admin/otp/start`: prove the current authenticator, then stage a replacement QR.
/// `currentCode`, not `code` — the two codes belong to two different secrets.
pub async fn start_otp_reset(current_code: &str) -> Result<Enrollment, ApiError> {
    let body = json_body(&OtpStartBody { current_code })?;
    request(Method::Post, "/api/admin/otp/start", Some(body)).await
}

/// Whether a failed enrollment confirm should leave its QR on screen.
///
/// The QR is the only on-screen copy of the new secret, and no screen here can ask for it again
/// reliably. So clearing it is the destructive answer, and only a code that *says* the record is
/// unrecoverable may give it: `enrollment_expired`. Everything else keeps the QR — a wrong code
/// (`unauthorized`, which the backend also answers for a missing record), a replayed code
/// (`otp_replayed`), a throttled attempt (`rate_limited`), and any code this build has never
/// heard of. Being wrong in the forgiving direction costs one retry; the other loses the
/// enrollment for its whole lifetime.
pub fn keeps_qr_on_failure(code: &str) -> bool {
    code != "enrollment_expired"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_keys_match_the_backend_bodies_exactly() {
        // Each of these is a single field the backend reads with #[serde(default)]: a renamed
        // key would deploy cleanly and fail as a 401 reading exactly like a wrong credential.
        assert_eq!(
            serde_json::to_string(&CodeBody { code: "123456" }).unwrap(),
            r#"{"code":"123456"}"#
        );
        assert_eq!(
            serde_json::to_string(&PasswordBody {
                password: "hunter2"
            })
            .unwrap(),
            r#"{"password":"hunter2"}"#
        );
        // The password is opaque bytes: spaces are part of it and are never trimmed.
        assert_eq!(
            serde_json::to_string(&PasswordBody { password: " pw " }).unwrap(),
            r#"{"password":" pw "}"#
        );
        assert_eq!(
            serde_json::to_string(&TokenBody { token: "token-123" }).unwrap(),
            r#"{"token":"token-123"}"#
        );
        assert_eq!(
            serde_json::to_string(&OtpStartBody {
                current_code: "654321"
            })
            .unwrap(),
            r#"{"currentCode":"654321"}"#
        );
    }

    #[test]
    fn keeps_qr_on_failure_drops_only_on_enrollment_expired() {
        // The table the old client pinned: every code keeps the QR except the one that says
        // the record is already unrecoverable. Only the exact code counts, not a lookalike.
        for (code, keeps) in [
            ("unauthorized", true),
            ("otp_replayed", true),
            ("enrollment_expired", false),
            ("bad_request", true),
            ("rate_limited", true),
            ("", true),
            ("enrollment_expired_and_then_some", true),
            ("some_future_code", true),
        ] {
            assert_eq!(keeps_qr_on_failure(code), keeps, "code={code}");
        }
    }
}
