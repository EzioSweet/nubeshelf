use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

/// Seven days, the lifetime shared by the session and unlock cookies.
pub const COOKIE_TTL_SECS: i64 = 7 * 24 * 3600;
pub const SESSION_COOKIE: &str = "session";
pub const UNLOCK_COOKIE: &str = "unlocked";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionPayload {
    pub exp: i64,
    /// The admin session version the cookie was minted for. Required, with no `#[serde(default)]`:
    /// a cookie written before versioning existed fails to decode, so pre-upgrade sessions are
    /// invalid by construction rather than by a comparison someone could forget to make.
    pub ver: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnlockPayload {
    pub exp: i64,
    pub ver: u64,
}

/// Domain separator inside the signed unlock payload. The payload shape `{exp, ver}` is now
/// identical to `SessionPayload`'s, and both cookies are signed with the same secret, so without
/// a separator an unlock cookie whose folder-password version happens to equal the admin session
/// version (both are small counters starting near zero) would verify as an admin session. The
/// prefix keeps the two cookie kinds disjoint regardless of version values.
const UNLOCK_DOMAIN: &str = "unlock:";

fn mac(secret: &[u8], message: &[u8]) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).expect("hmac accepts any key length");
    mac.update(message);
    mac
}

/// The HMAC-SHA256 tag of `message` under `key`, as a fixed-width 32-byte array.
///
/// Shared with the site-password comparison so both modules agree on one primitive.
pub(crate) fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    mac(key, message).finalize().into_bytes().into()
}

pub fn sign(secret: &[u8], payload: &str) -> String {
    let payload_b64 = URL_SAFE_NO_PAD.encode(payload.as_bytes());
    let tag = hmac_sha256(secret, payload_b64.as_bytes());
    format!("{payload_b64}.{}", URL_SAFE_NO_PAD.encode(tag))
}

pub fn verify(secret: &[u8], token: &str) -> Option<String> {
    let (payload_b64, tag_b64) = token.split_once('.')?;
    let tag = URL_SAFE_NO_PAD.decode(tag_b64).ok()?;
    mac(secret, payload_b64.as_bytes())
        .verify_slice(&tag)
        .ok()?;
    let payload = URL_SAFE_NO_PAD.decode(payload_b64).ok()?;
    String::from_utf8(payload).ok()
}

fn verify_json<T: for<'de> Deserialize<'de>>(secret: &[u8], token: &str) -> Option<T> {
    serde_json::from_str(&verify(secret, token)?).ok()
}

pub fn sign_session(secret: &[u8], exp: i64, ver: u64) -> String {
    let json = serde_json::to_string(&SessionPayload { exp, ver }).expect("payload serializes");
    sign(secret, &json)
}

/// Verifies a session cookie and its version. `None` means "not an admin session": a bad signature,
/// an expired cookie, a payload of the wrong shape, or a `ver` other than the version now current
/// (which is how a session is revoked wholesale — bump the version, every older cookie stops working).
pub fn verify_session(
    secret: &[u8],
    token: &str,
    now: i64,
    expected_ver: u64,
) -> Option<SessionPayload> {
    let payload: SessionPayload = verify_json(secret, token)?;
    (payload.exp > now && payload.ver == expected_ver).then_some(payload)
}

pub fn sign_unlock(secret: &[u8], exp: i64, ver: u64) -> String {
    let json = serde_json::to_string(&UnlockPayload { exp, ver }).expect("payload serializes");
    sign(secret, &format!("{UNLOCK_DOMAIN}{json}"))
}

pub fn verify_unlock(secret: &[u8], token: &str, now: i64) -> Option<UnlockPayload> {
    let raw = verify(secret, token)?;
    let json = raw.strip_prefix(UNLOCK_DOMAIN)?;
    let payload: UnlockPayload = serde_json::from_str(json).ok()?;
    (payload.exp > now).then_some(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_tamper() {
        let t = sign_session(b"k", 1000, 3);
        assert_eq!(verify_session(b"k", &t, 999, 3).unwrap().exp, 1000);
        assert!(verify_session(b"k", &t, 1001, 3).is_none()); // 过期
        assert!(verify_session(b"other", &t, 999, 3).is_none()); // 篡改密钥
        assert!(verify_session(b"k", "garbage", 999, 3).is_none());
    }

    /// The session carries the admin session version, so a bump invalidates every cookie minted
    /// before it. A payload without `ver` — i.e. a cookie from before the upgrade — must fail to
    /// decode, which fails closed rather than authenticating an old token.
    #[test]
    fn session_version_must_match_and_a_versionless_payload_is_rejected() {
        let token = sign_session(b"k", 1000, 3);
        assert_eq!(verify_session(b"k", &token, 999, 3).unwrap().ver, 3);
        assert!(verify_session(b"k", &token, 999, 4).is_none());
        assert!(verify_session(b"k", &token, 999, 2).is_none());
        assert!(verify_session(b"k", &sign(b"k", r#"{"exp":1000}"#), 999, 0).is_none());
        // Zero is a real version, not "unset": a `ver: 0` cookie is rejected where 1 is expected.
        assert!(verify_session(b"k", &sign_session(b"k", 1000, 0), 999, 1).is_none());
        assert_eq!(
            verify_session(b"k", &sign_session(b"k", 1000, 0), 999, 0)
                .unwrap()
                .ver,
            0
        );
        // An extra field is still rejected outright.
        assert!(
            verify_session(b"k", &sign(b"k", r#"{"exp":1000,"ver":3,"x":1}"#), 999, 3).is_none()
        );
    }

    #[test]
    fn unlock_roundtrip() {
        let t = sign_unlock(b"k", 1000, 3);
        let payload = verify_unlock(b"k", &t, 999).unwrap();
        assert_eq!(payload.exp, 1000);
        assert_eq!(payload.ver, 3);
        assert!(verify_unlock(b"other", &t, 999).is_none());
    }

    /// Cookies minted by the pre-upgrade payload shape `{exp, paths}` must not decode as the new
    /// `{exp, ver}` shape: they fail closed and the visitor simply unlocks again.
    #[test]
    fn unlock_rejects_the_old_paths_payload_shape() {
        // The exact bytes an old issuer signed (no domain prefix, `paths` field).
        let old = sign(b"k", r#"{"exp":1000,"paths":["/a"]}"#);
        assert!(verify_unlock(b"k", &old, 999).is_none());
        // Even a correctly domain-separated old-shape payload is rejected by the shape itself.
        let old_shape = sign(b"k", r#"unlock:{"exp":1000,"paths":["/a"]}"#);
        assert!(verify_unlock(b"k", &old_shape, 999).is_none());
        // Missing `ver`, and unknown extra fields, are likewise rejected.
        assert!(verify_unlock(b"k", &sign(b"k", r#"unlock:{"exp":1000}"#), 999).is_none());
        assert!(
            verify_unlock(
                b"k",
                &sign(b"k", r#"unlock:{"exp":1000,"ver":1,"x":2}"#),
                999
            )
            .is_none()
        );
    }

    #[test]
    fn exp_equal_to_now_is_expired() {
        let t = sign_session(b"k", 1000, 0);
        assert!(verify_session(b"k", &t, 1000, 0).is_none());
        assert!(verify_session(b"k", &t, 1001, 0).is_none());
        assert!(verify_session(b"k", &t, 999, 0).is_some());

        let u = sign_unlock(b"k", 1000, 0);
        assert!(verify_unlock(b"k", &u, 1000).is_none());
        assert!(verify_unlock(b"k", &u, 1001).is_none());
        assert!(verify_unlock(b"k", &u, 999).is_some());
    }

    #[test]
    fn verify_returns_payload_string() {
        let payload = r#"{"exp":7,"extra":true}"#;
        let t = sign(b"k", payload);
        assert_eq!(verify(b"k", &t).as_deref(), Some(payload));
        assert_eq!(verify(b"k2", &t), None);
    }

    #[test]
    fn token_is_payload_dot_mac_in_base64url_no_pad() {
        let t = sign(b"k", "{}");
        let (payload_b64, tag_b64) = t.split_once('.').unwrap();
        assert_eq!(URL_SAFE_NO_PAD.decode(payload_b64).unwrap(), b"{}".to_vec());
        assert_eq!(URL_SAFE_NO_PAD.decode(tag_b64).unwrap().len(), 32);
        assert!(!t.contains('='));
        assert!(!t.contains('+'));
        assert!(!t.contains('/'));
    }

    #[test]
    fn rejects_tampered_payload_and_tag() {
        let t = sign_session(b"k", 1000, 0);
        let (payload_b64, tag_b64) = t.split_once('.').unwrap();

        let forged_payload = URL_SAFE_NO_PAD.encode(r#"{"exp":999999999}"#);
        assert!(verify_session(b"k", &format!("{forged_payload}.{tag_b64}"), 0, 0).is_none());

        let forged_tag = URL_SAFE_NO_PAD.encode([0u8; 32]);
        assert!(verify_session(b"k", &format!("{payload_b64}.{forged_tag}"), 0, 0).is_none());

        let short_tag = URL_SAFE_NO_PAD.encode([0u8; 8]);
        assert!(verify_session(b"k", &format!("{payload_b64}.{short_tag}"), 0, 0).is_none());
    }

    #[test]
    fn rejects_malformed_tokens() {
        let t = sign_session(b"k", 1000, 0);
        let (payload_b64, tag_b64) = t.split_once('.').unwrap();
        let cases = [
            String::new(),
            ".".to_string(),
            "garbage".to_string(),
            "no-dot-here".to_string(),
            format!("{payload_b64}."),
            format!(".{tag_b64}"),
            format!("{payload_b64}.{tag_b64}.extra"),
            "not!.valid".to_string(),
        ];
        for token in cases {
            assert!(
                verify_session(b"k", &token, 0, 0).is_none(),
                "token: {token:?}"
            );
        }
    }

    #[test]
    fn rejects_signed_non_json_or_wrong_shape_payload() {
        assert!(verify_session(b"k", &sign(b"k", "not json"), 0, 0).is_none());
        assert!(
            verify_session(b"k", &sign(b"k", r#"{"exp":"1000"}"#), 0, 0).is_none(),
            "string exp"
        );
        assert!(verify_session(b"k", &sign(b"k", "{}"), 0, 0).is_none());
        assert!(
            verify_session(b"k", &sign(b"k", r#"{"exp":1000,"ver":"3"}"#), 0, 0).is_none(),
            "string ver"
        );
        assert!(verify_unlock(b"k", &sign_session(b"k", 1000, 0), 0).is_none());
    }

    #[test]
    fn unlock_token_cannot_be_replayed_as_session() {
        // The payloads now have the same `{exp, ver}` shape and share a signing secret, so the
        // domain separator is the only thing keeping cookie kinds apart — even when the
        // folder-password version equals the expected admin session version.
        let unlock = sign_unlock(b"k", 1000, 0);
        assert!(verify_session(b"k", &unlock, 0, 0).is_none());
        let session = sign_session(b"k", 1000, 0);
        assert!(verify_unlock(b"k", &session, 0).is_none());
    }

    #[test]
    fn empty_secret_roundtrips_and_rejects_other_secret() {
        let t = sign_session(b"", 1000, 0);
        assert_eq!(verify_session(b"", &t, 0, 0).unwrap().exp, 1000);
        assert!(verify_session(b"k", &t, 0, 0).is_none());
    }

    #[test]
    fn cookie_constants_are_seven_days() {
        assert_eq!(COOKIE_TTL_SECS, 7 * 24 * 3600);
        assert_eq!(COOKIE_TTL_SECS, 604_800);
        assert_eq!(SESSION_COOKIE, "session");
        assert_eq!(UNLOCK_COOKIE, "unlocked");
    }
}
