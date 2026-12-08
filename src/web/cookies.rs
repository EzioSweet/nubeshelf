use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, Mac};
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnlockPayload {
    pub exp: i64,
    pub paths: Vec<String>,
}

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

pub fn sign_session(secret: &[u8], exp: i64) -> String {
    let json = serde_json::to_string(&SessionPayload { exp }).expect("payload serializes");
    sign(secret, &json)
}

pub fn verify_session(secret: &[u8], token: &str, now: i64) -> Option<SessionPayload> {
    let payload: SessionPayload = verify_json(secret, token)?;
    (payload.exp > now).then_some(payload)
}

pub fn sign_unlock(secret: &[u8], exp: i64, paths: &[String]) -> String {
    let json = serde_json::to_string(&UnlockPayload {
        exp,
        paths: paths.to_vec(),
    })
    .expect("payload serializes");
    sign(secret, &json)
}

pub fn verify_unlock(secret: &[u8], token: &str, now: i64) -> Option<UnlockPayload> {
    let payload: UnlockPayload = verify_json(secret, token)?;
    (payload.exp > now).then_some(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_tamper() {
        let t = sign_session(b"k", 1000);
        assert_eq!(verify_session(b"k", &t, 999).unwrap().exp, 1000);
        assert!(verify_session(b"k", &t, 1001).is_none()); // 过期
        assert!(verify_session(b"other", &t, 999).is_none()); // 篡改密钥
        assert!(verify_session(b"k", "garbage", 999).is_none());
    }

    #[test]
    fn unlock_roundtrip() {
        let t = sign_unlock(b"k", 1000, &["/a".into(), "/b".into()]);
        assert_eq!(
            verify_unlock(b"k", &t, 999).unwrap().paths,
            vec!["/a", "/b"]
        );
    }

    #[test]
    fn exp_equal_to_now_is_expired() {
        let t = sign_session(b"k", 1000);
        assert!(verify_session(b"k", &t, 1000).is_none());
        assert!(verify_session(b"k", &t, 1001).is_none());
        assert!(verify_session(b"k", &t, 999).is_some());

        let u = sign_unlock(b"k", 1000, &[]);
        assert!(verify_unlock(b"k", &u, 1000).is_none());
        assert!(verify_unlock(b"k", &u, 1001).is_none());
        assert!(verify_unlock(b"k", &u, 999).is_some());
    }

    #[test]
    fn unlock_paths_preserve_order_and_emptiness() {
        let paths = vec!["/docs".to_string(), "/temp/a b".to_string()];
        let t = sign_unlock(b"secret", 2000, &paths);
        assert_eq!(verify_unlock(b"secret", &t, 100).unwrap().paths, paths);
        assert!(verify_unlock(b"other", &t, 100).is_none());
        assert!(
            verify_unlock(b"secret", &sign_unlock(b"secret", 2000, &[]), 100)
                .unwrap()
                .paths
                .is_empty()
        );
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
        let t = sign_session(b"k", 1000);
        let (payload_b64, tag_b64) = t.split_once('.').unwrap();

        let forged_payload = URL_SAFE_NO_PAD.encode(r#"{"exp":999999999}"#);
        assert!(verify_session(b"k", &format!("{forged_payload}.{tag_b64}"), 0).is_none());

        let forged_tag = URL_SAFE_NO_PAD.encode([0u8; 32]);
        assert!(verify_session(b"k", &format!("{payload_b64}.{forged_tag}"), 0).is_none());

        let short_tag = URL_SAFE_NO_PAD.encode([0u8; 8]);
        assert!(verify_session(b"k", &format!("{payload_b64}.{short_tag}"), 0).is_none());
    }

    #[test]
    fn rejects_malformed_tokens() {
        let t = sign_session(b"k", 1000);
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
                verify_session(b"k", &token, 0).is_none(),
                "token: {token:?}"
            );
        }
    }

    #[test]
    fn rejects_signed_non_json_or_wrong_shape_payload() {
        assert!(verify_session(b"k", &sign(b"k", "not json"), 0).is_none());
        assert!(verify_session(b"k", &sign(b"k", r#"{"exp":"1000"}"#), 0).is_none());
        assert!(verify_session(b"k", &sign(b"k", "{}"), 0).is_none());
        assert!(verify_unlock(b"k", &sign_session(b"k", 1000), 0).is_none());
    }

    #[test]
    fn unlock_token_cannot_be_replayed_as_session() {
        let unlock = sign_unlock(b"k", 1000, &["/secret".into()]);
        assert!(verify_session(b"k", &unlock, 0).is_none());
    }

    #[test]
    fn empty_secret_roundtrips_and_rejects_other_secret() {
        let t = sign_session(b"", 1000);
        assert_eq!(verify_session(b"", &t, 0).unwrap().exp, 1000);
        assert!(verify_session(b"k", &t, 0).is_none());
    }

    #[test]
    fn cookie_constants_are_seven_days() {
        assert_eq!(COOKIE_TTL_SECS, 7 * 24 * 3600);
        assert_eq!(COOKIE_TTL_SECS, 604_800);
        assert_eq!(SESSION_COOKIE, "session");
        assert_eq!(UNLOCK_COOKIE, "unlocked");
    }
}
