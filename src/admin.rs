//! The single-admin TOTP primitives: secret generation, RFC 6238 verification with replay
//! prevention, the enrollment QR code, and the token helpers the enrollment/recovery flows share.
//!
//! Nothing here touches HTTP. The handlers in later tasks own the status codes; this module only
//! decides whether a code is valid, which time step it matched, and what a QR payload looks like.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use qrcode::QrCode;
use qrcode::render::svg;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use totp_rs::{Algorithm, Builder, Secret, Totp};

use crate::store::{Settings, Store, now_secs};
use crate::web::cookies::hmac_sha256;

/// How long a pending enrollment (setup, migration, recovery, reset) stays confirmable.
pub const ENROLLMENT_TTL_SECS: i64 = 900;
/// How long a CLI-issued recovery token stays redeemable.
pub const RECOVERY_TTL_SECS: i64 = 900;

/// The one key holding the pending enrollment (spec §5.1). One key, one record: the instance never
/// holds two enrollments at once, which is what makes `409 enrollment_in_progress` a single check.
pub const PENDING_ENROLLMENT_KEY: &str = "meta:pending_enrollment";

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
const ISSUER: &str = "nubeshelf";
/// The `otpauth://` account name, so the label is always `nubeshelf:admin`.
const ACCOUNT_NAME: &str = "admin";
/// Side length in pixels the QR SVG is rendered at.
const QR_MIN_PX: u32 = 240;
const QR_DATA_URL_PREFIX: &str = "data:image/svg+xml;base64,";

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AdminError {
    /// The stored or supplied secret is not usable Base32, or is shorter than the 128-bit floor.
    #[error("totp secret is not usable")]
    InvalidSecret,
    /// The code is not even a code: wrong length, or a non-digit. Rejected before any cryptography,
    /// so it is a different answer from [`AdminError::InvalidCode`] to the caller that meters
    /// attempts — a garbage body must never be able to fill an instance-wide budget.
    #[error("code is not a code")]
    MalformedCode,
    /// A well-formed code that matches no accepted time step, i.e. a real guess at the secret.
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

/// Which flow a pending enrollment belongs to. The record shape is shared by all four on purpose:
/// setup, migration, reset and recovery differ only in *who was allowed to start them*, not in what
/// confirming one does (commit a secret, record the spent step, drop the record).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EnrollmentKind {
    /// First-run wizard: stages a whole `Settings` alongside the secret.
    Setup,
    /// An old site-password instance moving to TOTP (Task 5).
    Migration,
    /// An enrolled admin replacing a lost authenticator with a CLI ticket (Task 5).
    Reset,
    /// Recovery from a CLI-issued local token (Task 5).
    Recovery,
}

/// A staged, not-yet-confirmed enrollment: everything needed to commit the change later, and nothing
/// that would make the change already in effect.
///
/// The three fields that make this safe to persist are:
///
/// - `token_hash`, never the cookie token itself. The browser holds the raw random token; the store
///   holds only its HMAC under the session secret, so a database dump cannot be replayed as a cookie
///   and the hash cannot be compared across instances.
/// - `expires_at`, an absolute deadline. Expiry is checked on every read, and an expired record is
///   removed rather than ignored, so an abandoned enrollment cannot be revived later.
/// - `settings`, `Some` only for [`EnrollmentKind::Setup`]: the wizard's Azure credentials are
///   staged here instead of written, so nothing is configured until the code checks out. This is why
///   `Settings` carries serde derives (persistence only — it holds plaintext secrets).
///
/// `session_version` records the admin session version the enrollment was started under; the commit
/// writes it, so a session minted at confirm time is versioned against the version the instance had
/// when a human was actually shown a QR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingEnrollment {
    pub kind: EnrollmentKind,
    /// Base32 TOTP secret, generated for this enrollment and never returned to a caller.
    pub secret: String,
    /// HMAC-SHA256 of the enrollment cookie token, keyed by the session secret.
    pub token_hash: String,
    /// Absolute unix deadline; past it the record is refused and removed.
    pub expires_at: i64,
    pub session_version: u64,
    pub settings: Option<Settings>,
}

impl PendingEnrollment {
    /// Whether the record is still confirmable at `now`. Exactly-at-deadline is expired, matching the
    /// `exp > now` rule every cookie in this app already uses.
    pub fn is_expired(&self, now: i64) -> bool {
        self.expires_at <= now
    }
}

/// What the store holds for the pending-enrollment key, with expiry as a first-class answer.
///
/// The handlers need `Expired` and `Absent` to be distinguishable — an expired enrollment is a 401
/// `enrollment_expired` ("start again"), while no enrollment at all is a plain 401 — but both must
/// clean up, so the cleanup lives in one place rather than in each caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingStatus {
    /// No record, or one too corrupt to use. Either way the instance is not mid-enrollment.
    Absent,
    /// A record past its deadline. It has been removed by the read.
    Expired,
    /// A record still inside its window. Boxed because the record carries a whole staged `Settings`,
    /// and the two empty answers are just as common as this one (clippy's `large_enum_variant`).
    Live(Box<PendingEnrollment>),
}

/// Reads the pending enrollment and reports which of the three states the key is in, removing an
/// expired or undecodable record on the way past (spec §5.1: expired records are cleaned up by the
/// read/write paths).
///
/// A value that does not decode is reported as `Absent`, not as an error: the enrollment route has to
/// stay reachable so the owner can start again, and a corrupt byte must not wedge the install.
pub fn read_pending(store: &Store) -> anyhow::Result<PendingStatus> {
    let Some(raw) = store.get_str(PENDING_ENROLLMENT_KEY)? else {
        return Ok(PendingStatus::Absent);
    };
    let Ok(record) = serde_json::from_str::<PendingEnrollment>(&raw) else {
        // Undecodable: drop it so the key does not block a fresh enrollment forever.
        store.del(PENDING_ENROLLMENT_KEY)?;
        return Ok(PendingStatus::Absent);
    };
    if record.is_expired(now_secs()) {
        store.del(PENDING_ENROLLMENT_KEY)?;
        return Ok(PendingStatus::Expired);
    }
    Ok(PendingStatus::Live(Box::new(record)))
}

/// The live pending enrollment, if there is one; an expired record reads as absent here.
pub fn load_pending(store: &Store) -> anyhow::Result<Option<PendingEnrollment>> {
    match read_pending(store)? {
        PendingStatus::Live(record) => Ok(Some(*record)),
        PendingStatus::Absent | PendingStatus::Expired => Ok(None),
    }
}

/// Writes the pending enrollment as one value, so a half-written record is not observable.
pub fn store_pending(store: &Store, record: &PendingEnrollment) -> anyhow::Result<()> {
    store.set_str(PENDING_ENROLLMENT_KEY, &serde_json::to_string(record)?)
}

/// Removes the pending enrollment, whether it is being committed, cancelled, or replaced after expiry.
pub fn delete_pending(store: &Store) -> anyhow::Result<()> {
    store.del(PENDING_ENROLLMENT_KEY)
}

/// Drops the pending record if it exists and has expired, reporting whether anything was removed.
///
/// Called on the *write* path too: a start must not be refused with `409` by a record nobody can
/// confirm any more, and a caller that only checks `load_pending` would keep that record until some
/// other read happened to remove it.
pub fn clear_expired_pending(store: &Store) -> anyhow::Result<bool> {
    match read_pending(store)? {
        PendingStatus::Expired => Ok(true),
        PendingStatus::Absent | PendingStatus::Live(_) => Ok(false),
    }
}

/// A fresh 20-byte secret, Base32-encoded (RFC 4648, unpadded) as authenticator apps expect.
pub fn new_secret() -> String {
    to_base32(&rand::random::<[u8; SECRET_BYTES]>())
}

/// The TOTP parameters for `secret`: SHA-1, 6 digits, 30 s, one period of skew, fixed label.
pub fn totp_for_secret(secret: &str) -> Result<Totp, AdminError> {
    totp_from_bytes(decode_secret(secret)?)
}

/// Builds the TOTP from already-decoded secret bytes, so callers that need both do not decode twice.
fn totp_from_bytes(bytes: Vec<u8>) -> Result<Totp, AdminError> {
    Builder::new()
        .with_algorithm(Algorithm::SHA1)
        .with_digits(DIGITS as u8)
        .with_skew(SKEW as u16)
        .with_step_duration(PERIOD_SECS)
        .with_secret(bytes)
        .with_issuer(Some(ISSUER))
        .with_account_name(ACCOUNT_NAME)
        .build()
        .map_err(|_| AdminError::InvalidSecret)
}

fn decode_secret(secret: &str) -> Result<Vec<u8>, AdminError> {
    Secret::try_from_base32(secret)
        .map(|secret| secret.as_bytes().to_vec())
        .map_err(|_| AdminError::InvalidSecret)
}

/// Checks `code` against `secret` at `now` (unix seconds), accepting the current step plus or minus
/// one, and returns the step that matched so the caller can persist it.
///
/// A step at or before `last_step` is rejected as `ReplayedCode` even though the code itself is
/// correct: without this, the whole skew window could be replayed for 90 seconds, and a code spent
/// on one action (an enrollment start) could be spent again on another.
///
/// The three refusals are distinct on purpose, because callers meter brute-force attempts by what was
/// actually checked: [`AdminError::MalformedCode`] never reached the cryptography and is not an
/// attempt at the secret, while [`AdminError::InvalidCode`] and [`AdminError::ReplayedCode`] both are.
pub fn verify_code(secret: &str, code: &str, now: i64, last_step: u64) -> Result<u64, AdminError> {
    // Reject shape before cryptography: a code is exactly `DIGITS` ASCII digits. Anything else
    // cannot match, and saying so separately keeps `InvalidCode` meaning "a real guess that missed".
    if code.len() != DIGITS || !code.bytes().all(|b| b.is_ascii_digit()) {
        return Err(AdminError::MalformedCode);
    }
    let secret_bytes = decode_secret(secret)?;
    let totp = totp_from_bytes(secret_bytes.clone())?;

    let current = (now.max(0) as u64) / PERIOD_SECS;
    // Walk current-skew ..= current+skew from the oldest step up, saturating at zero so a
    // pre-epoch `now` cannot underflow. Checking oldest first means a code that is both valid and
    // already spent is reported as replayed rather than silently matching a newer step.
    let first = current.saturating_sub(SKEW as u64);
    for step in first..=(current + SKEW as u64) {
        let generated = totp.generate(step * PERIOD_SECS).to_string();
        if !codes_match(&secret_bytes, &generated, code) {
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
    let url = totp.to_url().map_err(|_| AdminError::QrEncoding)?;
    let code = QrCode::new(url).map_err(|_| AdminError::QrEncoding)?;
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

/// Mints a one-time recovery token and stores only its hash, returning the token and its deadline.
///
/// The caller — `nubeshelf admin recovery` — prints the token and nothing else. This function writes
/// the ticket but deliberately does **not** bump the session version and does not flush: issuing a
/// ticket is not a revocation (nothing about the instance's credentials has changed yet, and the
/// admin may never redeem the token), and the durability point belongs to the one caller that
/// prints a secret, so it flushes right before the print.
///
/// A second call replaces the first ticket. One ticket at a time is the design: the CLI is the only
/// writer and the newest ticket is the one a human is still holding, so the older one becoming dead
/// is what the operator expects.
pub fn issue_recovery_token(store: &Store, session_secret: &[u8]) -> anyhow::Result<(String, i64)> {
    let token = random_token();
    let expires_at = now_secs().saturating_add(RECOVERY_TTL_SECS);
    store.set_recovery_ticket(&RecoveryTicket {
        token_hash: hash_token(session_secret, &token),
        expires_at,
    })?;
    Ok((token, expires_at))
}

/// The live recovery ticket, honouring its deadline.
///
/// Reports the same three states as [`read_pending`], and for the same reason: the recovery endpoint
/// needs "an expired ticket exists" (which is an answer to give the operator) to be distinguishable
/// from "no ticket has ever been issued", while both must leave the key clean. An expired ticket is
/// deleted on the way past — expiry is absolute, so the token can never be redeemed later.
pub fn read_recovery_ticket(store: &Store) -> anyhow::Result<RecoveryTicketStatus> {
    let Some(ticket) = store.get_recovery_ticket()? else {
        return Ok(RecoveryTicketStatus::Absent);
    };
    if ticket.expires_at <= now_secs() {
        store.delete_recovery_ticket()?;
        return Ok(RecoveryTicketStatus::Expired);
    }
    Ok(RecoveryTicketStatus::Live(Box::new(ticket)))
}

/// What the store holds for the recovery-ticket key. Mirrors [`PendingStatus`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryTicketStatus {
    /// No ticket, or one too corrupt to use.
    Absent,
    /// A ticket past its deadline. It has been removed by the read.
    Expired,
    /// A redeemable ticket. Boxed to keep the enum small next to its two empty siblings.
    Live(Box<RecoveryTicket>),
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
    Secret::from(bytes.to_vec()).to_base32()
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
            .to_string()
    }

    #[test]
    fn rfc6238_test_vectors() {
        let totp = totp_for_secret(SECRET).unwrap();
        assert_eq!(totp.generate(59).to_string(), "287082");
        assert_eq!(totp.generate(1_111_111_109).to_string(), "081804");
        assert_eq!(totp.generate(1_234_567_890).to_string(), "005924");
    }

    #[test]
    fn otpauth_uri_uses_the_fixed_label() {
        let url = totp_for_secret(SECRET).unwrap().to_url().unwrap();
        assert!(
            url.starts_with("otpauth://totp/nubeshelf:admin?secret="),
            "{url}"
        );
        assert!(url.contains("issuer=nubeshelf"), "{url}");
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
    fn verify_code_distinguishes_a_missed_guess_from_a_body_that_is_not_a_code() {
        // Well-formed but wrong: a real guess at the secret, and the caller meters it as one.
        assert_eq!(
            verify_code(SECRET, "000000", 59, 0),
            Err(AdminError::InvalidCode)
        );
        // Never was a code, so it never reached the cryptography — and must be reported as such, or
        // a caller metering attempts cannot tell an attacker's guesses from a garbage body.
        for bad in [
            "", "12345", "1234567", "abcdef", "28708a", "28 082", "+28708",
        ] {
            assert_eq!(
                verify_code(SECRET, bad, 59, 0),
                Err(AdminError::MalformedCode),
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
        assert!(
            first
                .chars()
                .all(|c| c.is_ascii_uppercase() || ('2'..='7').contains(&c))
        );
        assert_eq!(
            Secret::try_from_base32(&first).unwrap().as_bytes().len(),
            20
        );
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
