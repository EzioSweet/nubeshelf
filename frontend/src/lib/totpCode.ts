/**
 * The six-digit code rules, shared by every screen that asks for a TOTP code.
 *
 * Pure, and in `lib/` rather than beside a component for a mechanical reason as well as a good one: this
 * suite has no DOM and no JSX transform for tests, so a `.ts` test cannot import a `.tsx` module. Keeping
 * the decisions here is what lets them be called directly instead of asserted against a source listing —
 * and they are worth calling: "only six digits" is the gate every submit passes through.
 */

/**
 * Turns whatever was typed or pasted into at most six ASCII digits.
 *
 * The input is a code a human copies off another screen, so everything that is not a digit is noise: an
 * authenticator's copy button may add spaces (`123 456`), a screenshot OCR adds punctuation, a Chinese IME
 * produces full-width glyphs (`１２３４５６`), and a paste of the whole `otpauth://` line — which some
 * apps' "copy" offers — would otherwise fill the field. `maxlength` does not apply to every paste path in
 * every browser, so the truncation happens here too: the API compares six digits and nothing else.
 *
 * Dropping rather than refusing is the right direction. The user can always see the six digits they meant,
 * and a field that silently kept `12a3b4` would spend an authentication attempt (spec §5.6 meters failures)
 * on a value the server was never going to verify.
 */
export function normalizeCode(raw: string): string {
  // `\uFF10-\uFF19` is the full-width digit block, which is a Chinese IME's default.
  const digits = raw
    .replace(/[\uFF10-\uFF19]/g, (glyph) => String.fromCharCode(glyph.charCodeAt(0) - 0xff10 + 0x30))
    .replace(/[^0-9]/g, "");
  return digits.slice(0, 6);
}

/**
 * Whether this is a code the API can verify: exactly six ASCII digits.
 *
 * Checked before every submit, so a five-digit typo is a message on the form rather than a round trip that
 * spends one of the caller's five allowed attempts — and a wrong-length body never reaches
 * `verify_code`'s `MalformedCode` arm at all.
 */
export function isSixDigits(code: string): boolean {
  return /^[0-9]{6}$/.test(code);
}
