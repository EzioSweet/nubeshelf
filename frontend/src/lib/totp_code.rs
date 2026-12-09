//! The six-digit code rules, shared by every screen that asks for a TOTP code.
//!
//! Pure, and in `lib/` so the decisions can be called directly instead of asserted against a
//! source listing: "only six digits" is the gate every submit passes through.

/// Turns whatever was typed or pasted into at most six ASCII digits.
///
/// The input is a code a human copies off another screen, so everything that is not a digit
/// is noise: an authenticator's copy button may add spaces (`123 456`), a screenshot OCR adds
/// punctuation, a Chinese IME produces full-width glyphs (`１２３４５６`), and a paste of the
/// whole `otpauth://` line would otherwise fill the field. Dropping rather than refusing is
/// the right direction — the user can always see the six digits they meant.
pub fn normalize_code(raw: &str) -> String {
    let mut digits = String::with_capacity(6);
    for ch in raw.chars() {
        let digit = if ('\u{ff10}'..='\u{ff19}').contains(&ch) {
            // Full-width digit block, a Chinese IME's default, folds to ASCII.
            char::from_u32(ch as u32 - 0xff10 + 0x30).unwrap_or(ch)
        } else {
            ch
        };
        if digit.is_ascii_digit() {
            digits.push(digit);
            if digits.len() == 6 {
                break;
            }
        }
    }
    digits
}

/// Whether this is a code the API can verify: exactly six ASCII digits.
///
/// Checked before every submit, so a five-digit typo is a message on the form rather than a
/// round trip that spends one of the caller's allowed attempts.
pub fn is_six_digits(code: &str) -> bool {
    code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_code_cases() {
        // Brief-verbatim case.
        assert_eq!(normalize_code("１２３ ４５６７"), "123456");
        assert_eq!(normalize_code("123456"), "123456");
        assert_eq!(normalize_code("123 456"), "123456");
        assert_eq!(normalize_code("12a3b4"), "1234");
        assert_eq!(normalize_code("1234567"), "123456");
        assert_eq!(normalize_code(""), "");
        assert_eq!(normalize_code("abcdef"), "");
        assert_eq!(normalize_code("otpauth://totp/x?secret=123456"), "123456");
        // Full-width block edges.
        assert_eq!(normalize_code("０９"), "09");
    }

    #[test]
    fn is_six_digits_cases() {
        // Brief-verbatim cases.
        assert!(is_six_digits("123456"));
        assert!(!is_six_digits("12345"));
        assert!(!is_six_digits("1234567"));
        assert!(!is_six_digits("12345a"));
        assert!(!is_six_digits("12 456"));
        assert!(!is_six_digits("１２３４５６"));
        assert!(!is_six_digits(""));
        assert!(is_six_digits("000000"));
    }
}
