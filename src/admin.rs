//! The single-admin TOTP primitives: secret generation, RFC 6238 verification with replay
//! prevention, the enrollment QR code, and the token helpers the enrollment/recovery flows share.
//!
//! Nothing here touches HTTP. The handlers in later tasks own the status codes; this module only
//! decides whether a code is valid, which time step it matched, and what a QR payload looks like.

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use qrcode::render::svg;
use qrcode::QrCode;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use totp_rs::{Algorithm, Secret, TOTP};

use crate::web::cookies::hmac_sha256;

/// How long a pending enrollment (setup, migration, recovery, reset) stays confirmable.
pub const ENROLLMENT_TTL_SECS: i64 = 900;
/// How long a CLI-issued recovery token stays redeemable.
pub const RECOVERY_TTL_SECS: i64 = 900;

/// RFC 6238 period in seconds; the test vectors and the authenticator apps all assume 30.
/// Private on purpose: callers pass absolute timestamps to [`verify_code`], which owns the step
/// arithmetic, so nothing outside this module needs the period.
const PERIOD_SECS: u64 = 30;
/// Digits in a one-time code.
const DIGITS: usize = 6;
/// One period of clock drift accepted on either side of the current step.
const SKEW: u8 = 1;
/// RFC 4226 recommends a 160-bit secret, which is 32 Base32 characters.
const SECRET_BYTES: usize = 20;
/// Recovery and enrollment cookie tokens, and the size of the hash stored instead of them.
const TOKEN_BYTES: usize = 32;

/// The `otpauth://` issuer. Fixed, never the site title: a colon in the label breaks authenticator
/// apps, and the title is user-editable.
const ISSUER: &str = "one-go";
/// The `otpauth://` account name, so the label is always `one-go:admin`.
const ACCOUNT_NAME: &str = "admin";
/// Side length in pixels the QR SVG is rendered at.
const QR_MIN_PX: u32 = 240;
const QR_DATA_URL_PREFIX: &str = "data:image/svg+xml;base64,";

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AdminError {
    /// The stored or supplied secret is not usable Base32, or is shorter than the 128-bit floor.
    #[error("totp secret is not usable")]
    InvalidSecret,
    /// The code is malformed, or does not match any accepted time step.
    #[error("code does not match")]
    InvalidCode,
    /// The code is correct but its time step is at or before the last step already accepted.
    #[error("code has already been used")]
    ReplayedCode,
    /// The `otpauth://` URI could not be encoded into a QR code.
    #[error("could not encode the qr code")]
    QrEncoding,
}

/// A one-time recovery token as persisted by the CLI: only the hash and its deadline, never the
/// token a human was shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryTicket {
    pub token_hash: String,
    pub expires_at: i64,
}

/// A fresh 20-byte secret, Base32-encoded (RFC 4648, unpadded) as authenticator apps expect.
pub fn new_secret() -> String {
    to_base32(&rand::random::<[u8; SECRET_BYTES]>())
}

/// The TOTP parameters for `secret`: SHA-1, 6 digits, 30 s, one period of skew, fixed label.
pub fn totp_for_secret(secret: &str) -> Result<TOTP, AdminError> {
    totp_from_bytes(decode_secret(secret)?)
}

/// Builds the TOTP from already-decoded secret bytes, so callers that need both do not decode twice.
fn totp_from_bytes(bytes: Vec<u8>) -> Result<TOTP, AdminError> {
    TOTP::new(
        Algorithm::SHA1,
        DIGITS,
        SKEW,
        PERIOD_SECS,
        bytes,
        Some(ISSUER.to_string()),
        ACCOUNT_NAME.to_string(),
    )
    .map_err(|_| AdminError::InvalidSecret)
}

fn decode_secret(secret: &str) -> Result<Vec<u8>, AdminError> {
    Secret::Encoded(secret.to_string())
        .to_bytes()
        .map_err(|_| AdminError::InvalidSecret)
}

/// Checks `code` against `secret` at `now` (unix seconds), accepting the current step plus or minus
/// one, and returns the step that matched so the caller can persist it.
///
/// A step at or before `last_step` is rejected as `ReplayedCode` even though the code itself is
/// correct: without this, the whole skew window could be replayed for 90 seconds, and a code spent
/// on one action (an enrollment start) could be spent again on another.
pub fn verify_code(secret: &str, code: &str, now: i64, last_step: u64) -> Result<u64, AdminError> {
    // Reject shape before cryptography: a code is exactly `DIGITS` ASCII digits. Anything else
    // cannot match, and saying so keeps `InvalidCode` meaning "this was never a code".
    if code.len() != DIGITS || !code.bytes().all(|b| b.is_ascii_digit()) {
        return Err(AdminError::InvalidCode);
    }
    let secret_bytes = decode_secret(secret)?;
    let totp = totp_from_bytes(secret_bytes.clone())?;

    let current = (now.max(0) as u64) / PERIOD_SECS;
    // Walk current-skew ..= current+skew from the oldest step up, saturating at zero so a
    // pre-epoch `now` cannot underflow. Checking oldest first means a code that is both valid and
    // already spent is reported as replayed rather than silently matching a newer step.
    let first = current.saturating_sub(SKEW as u64);
    for step in first..=(current + SKEW as u64) {
        if !codes_match(&secret_bytes, &totp.generate(step * PERIOD_SECS), code) {
            continue;
        }
        return if step <= last_step {
            Err(AdminError::ReplayedCode)
        } else {
            Ok(step)
        };
    }
    Err(AdminError::InvalidCode)
}

/// The enrollment QR code as a `data:image/svg+xml;base64,...` URL.
///
/// The `otpauth://` URI — which carries the secret in plaintext — is consumed here and never
/// returned, so callers cannot leak it by serialising this value.
pub fn qr_data_url(secret: &str) -> Result<String, AdminError> {
    let totp = totp_for_secret(secret)?;
    let code = QrCode::new(totp.get_url()).map_err(|_| AdminError::QrEncoding)?;
    let svg = code
        .render::<svg::Color>()
        .min_dimensions(QR_MIN_PX, QR_MIN_PX)
        .build();
    Ok(format!(
        "{QR_DATA_URL_PREFIX}{}",
        STANDARD.encode(svg.as_bytes())
    ))
}

/// A fresh 32-byte token, base64url without padding — enrollment cookies and recovery tokens.
pub fn random_token() -> String {
    URL_SAFE_NO_PAD.encode(rand::random::<[u8; TOKEN_BYTES]>())
}

/// The hash stored instead of a token: HMAC-SHA256 under the process session secret, base64url.
///
/// Keyed rather than a plain SHA-256 so a database dump alone cannot be brute-forced offline against
/// a dictionary of tokens, and so a token cannot be compared across instances.
pub fn hash_token(session_secret: &[u8], token: &str) -> String {
    URL_SAFE_NO_PAD.encode(hmac_sha256(session_secret, token.as_bytes()))
}

/// Base32 (RFC 4648, unpadded), the encoding `otpauth://` and authenticator apps expect.
fn to_base32(bytes: &[u8]) -> String {
    match Secret::Raw(bytes.to_vec()).to_encoded() {
        Secret::Encoded(encoded) => encoded,
        // `to_encoded` only ever returns `Encoded`; the arm is here to keep the match total.
        Secret::Raw(_) => unreachable!("Secret::to_encoded always returns Secret::Encoded"),
    }
}

/// Compares two codes through fixed-width HMACs, so the loop always runs over exactly 32 bytes and
/// its duration depends on neither code's contents. Same trick as the site-password comparison.
fn codes_match(key: &[u8], expected: &str, provided: &str) -> bool {
    let left = hmac_sha256(key, expected.as_bytes());
    let right = hmac_sha256(key, provided.as_bytes());
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 6238 Appendix B: the ASCII secret `12345678901234567890`, Base32-encoded.
    const SECRET: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
    const DATA_URL_PREFIX: &str = "data:image/svg+xml;base64,";

    /// The code a correct authenticator shows during `step`, i.e. at `step * 30` seconds.
    fn code_at(step: i64) -> String {
        totp_for_secret(SECRET)
            .unwrap()
            .generate((step * PERIOD_SECS as i64) as u64)
    }

    #[test]
    fn rfc6238_test_vectors() {
        let totp = totp_for_secret(SECRET).unwrap();
        assert_eq!(totp.generate(59), "287082");
        assert_eq!(totp.generate(1_111_111_109), "081804");
        assert_eq!(totp.generate(1_234_567_890), "005924");
    }

    #[test]
    fn otpauth_uri_uses_the_fixed_label() {
        let url = totp_for_secret(SECRET).unwrap().get_url();
        assert!(
            url.starts_with("otpauth://totp/one-go:admin?secret="),
            "{url}"
        );
        assert!(url.contains("issuer=one-go"), "{url}");
        assert!(url.contains(&format!("secret={SECRET}")), "{url}");
    }

    #[test]
    fn verify_code_returns_the_matched_step() {
        assert_eq!(verify_code(SECRET, "287082", 59, 0), Ok(1));
    }

    #[test]
    fn verify_code_rejects_a_step_that_was_already_used() {
        assert_eq!(
            verify_code(SECRET, "287082", 59, 1),
            Err(AdminError::ReplayedCode)
        );
        // An older step inside the skew window counts the same way.
        assert_eq!(
            verify_code(SECRET, &code_at(0), 59, 1),
            Err(AdminError::ReplayedCode)
        );
        // The same code is fine while it is still ahead of `last_step`.
        assert_eq!(verify_code(SECRET, "287082", 59, 0), Ok(1));
    }

    #[test]
    fn verify_code_rejects_wrong_and_malformed_codes() {
        assert_eq!(
            verify_code(SECRET, "000000", 59, 0),
            Err(AdminError::InvalidCode)
        );
        for bad in [
            "", "12345", "1234567", "abcdef", "28708a", "28 082", "+28708",
        ] {
            assert_eq!(
                verify_code(SECRET, bad, 59, 0),
                Err(AdminError::InvalidCode),
                "input {bad:?}"
            );
        }
    }

    #[test]
    fn verify_code_accepts_one_step_of_skew_and_no_more() {
        let now = 1_500; // step 50
        assert_eq!(verify_code(SECRET, &code_at(49), now, 0), Ok(49));
        assert_eq!(verify_code(SECRET, &code_at(50), now, 0), Ok(50));
        assert_eq!(verify_code(SECRET, &code_at(51), now, 0), Ok(51));
        assert_eq!(
            verify_code(SECRET, &code_at(48), now, 0),
            Err(AdminError::InvalidCode)
        );
        assert_eq!(
            verify_code(SECRET, &code_at(52), now, 0),
            Err(AdminError::InvalidCode)
        );
    }

    #[test]
    fn verify_code_rejects_an_unusable_secret() {
        assert_eq!(
            verify_code("not base32 !!!", "287082", 59, 0),
            Err(AdminError::InvalidSecret)
        );
        // Decodes, but is shorter than the 128 bits RFC 4226 requires as a floor.
        assert_eq!(
            verify_code("GEZDGNBVGY", "287082", 59, 0),
            Err(AdminError::InvalidSecret)
        );
    }

    #[test]
    fn new_secret_is_20_random_base32_bytes() {
        let first = new_secret();
        let second = new_secret();
        assert_ne!(first, second);
        assert_eq!(first.len(), 32, "20 bytes encode to 32 Base32 chars");
        assert!(!first.contains('='));
        assert!(first
            .chars()
            .all(|c| c.is_ascii_uppercase() || ('2'..='7').contains(&c)));
        assert_eq!(Secret::Encoded(first.clone()).to_bytes().unwrap().len(), 20);
        assert!(totp_for_secret(&second).is_ok());
    }

    #[test]
    fn qr_data_url_is_svg_and_hides_the_secret() {
        let url = qr_data_url(SECRET).unwrap();
        assert!(url.starts_with(DATA_URL_PREFIX), "{url}");

        let svg = String::from_utf8(
            STANDARD
                .decode(url.trim_start_matches(DATA_URL_PREFIX))
                .expect("base64 payload"),
        )
        .expect("utf-8 svg");
        assert!(svg.starts_with("<?xml"), "{svg}");
        assert!(svg.contains("<svg"), "{svg}");
        assert!(svg.contains("<path"), "{svg}");

        // Neither the URI nor the secret may survive anywhere in the response payload.
        assert!(!svg.contains("otpauth"), "{svg}");
        assert!(!svg.contains(SECRET), "{svg}");
        assert!(!svg.contains(&SECRET.to_lowercase()), "{svg}");
        assert!(!url.contains("otpauth"));
        assert!(!url.contains(SECRET));
    }

    #[test]
    fn qr_data_url_rejects_an_unusable_secret() {
        assert_eq!(qr_data_url("!!!").err(), Some(AdminError::InvalidSecret));
    }

    #[test]
    fn hash_token_is_stable_and_depends_on_the_secret() {
        assert_eq!(hash_token(b"k", "abc"), hash_token(b"k", "abc"));
        assert_ne!(hash_token(b"k", "abc"), hash_token(b"k", "abd"));
        assert_ne!(hash_token(b"k", "abc"), hash_token(b"other", "abc"));
        assert_eq!(hash_token(b"k", ""), hash_token(b"k", ""));
        assert_eq!(
            URL_SAFE_NO_PAD
                .decode(hash_token(b"k", "abc"))
                .unwrap()
                .len(),
            32
        );
    }

    #[test]
    fn random_token_is_32_random_bytes() {
        let first = random_token();
        let second = random_token();
        assert_ne!(first, second);
        assert_eq!(URL_SAFE_NO_PAD.decode(&first).unwrap().len(), 32);
        assert!(!first.contains('='));
        assert!(!first.contains('+'));
        assert!(!first.contains('/'));
    }

    #[test]
    fn ttl_constants_are_fifteen_minutes() {
        assert_eq!(ENROLLMENT_TTL_SECS, 900);
        assert_eq!(RECOVERY_TTL_SECS, 900);
    }

    #[test]
    fn recovery_ticket_json_shape() {
        let ticket = RecoveryTicket {
            token_hash: "hash".to_string(),
            expires_at: 1_234,
        };
        let json = serde_json::to_string(&ticket).unwrap();
        assert_eq!(json, r#"{"token_hash":"hash","expires_at":1234}"#);
        assert_eq!(
            serde_json::from_str::<RecoveryTicket>(&json).unwrap(),
            ticket
        );
    }
}
