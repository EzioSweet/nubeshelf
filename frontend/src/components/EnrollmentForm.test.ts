import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

import { isSixDigits, normalizeCode } from "../lib/totpCode";

/**
 * `EnrollmentForm` is the one place a TOTP secret reaches the screen, so it is pinned at the source
 * level — the same technique as `index.test.ts`, `copyRules.test.ts` and `appWiring.test.ts`, because this
 * suite has no DOM (and no JSX transform, so a `.ts` test cannot import the `.tsx` component either).
 *
 * Two kinds of assertion:
 *
 * 1. The **pure half** — `normalizeCode`, `isSixDigits` in `lib/totpCode.ts` — is called directly. It is
 *    where "only six digits" actually lives, and it is what the submit path gates on.
 * 2. The **wiring** is read off the source. Each assertion names one line whose absence would either break
 *    the flow (no `<img>`, no cancel button, no length check) or — the serious direction — leak the secret
 *    (`otpauth://`, a `secret` field, a data attribute carrying the URI).
 *
 * Comments are stripped before anything is matched, so a prose mention cannot satisfy an assertion.
 */
const source = readFileSync(fileURLToPath(new URL("./EnrollmentForm.tsx", import.meta.url)), "utf8");

function code(text: string): string {
  return text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/^\s*\/\/.*$/gm, "");
}

const body = code(source);

describe("normalizeCode", () => {
  it("keeps digits and drops everything a paste can carry", () => {
    // An authenticator app's copy button, a phone's autofill and a screenshot OCR all produce noise:
    // "123 456", "123-456", " 123456\n". None of it may reach the API, which would answer 401 for a code
    // the user can see is right.
    expect(normalizeCode("123 456")).toBe("123456");
    expect(normalizeCode("123-456")).toBe("123456");
    expect(normalizeCode(" 123456 ")).toBe("123456");
    expect(normalizeCode("12a3b4c5d6")).toBe("123456");
    expect(normalizeCode("")).toBe("");
  });

  it("truncates to six digits rather than rejecting a longer paste", () => {
    // `maxlength` does not apply to a paste on every browser, and the API compares six digits.
    expect(normalizeCode("1234567890")).toBe("123456");
  });

  it("converts full-width digits, which a Chinese IME produces by default", () => {
    expect(normalizeCode("１２３４５６")).toBe("123456");
    // Mixed input, which is what a half-edited field actually contains.
    expect(normalizeCode("１２3-４５6")).toBe("123456");
  });

  it("cannot smuggle a non-digit through by converting first", () => {
    // The full-width block is converted *then* filtered, so a full-width letter is dropped rather than
    // turned into something that survives the digit filter.
    expect(normalizeCode("１２３abc４５６")).toBe("123456");
  });
});

describe("isSixDigits", () => {
  it("accepts exactly six digits", () => {
    expect(isSixDigits("123456")).toBe(true);
    expect(isSixDigits("000000")).toBe(true);
  });

  it("refuses anything else, before it reaches the API", () => {
    // The submit path gates on this, so a five-digit typo is a message on the form rather than a round
    // trip that spends an authentication attempt (spec §5.6 meters failures).
    expect(isSixDigits("")).toBe(false);
    expect(isSixDigits("12345")).toBe(false);
    expect(isSixDigits("1234567")).toBe(false);
    expect(isSixDigits("12345a")).toBe(false);
    expect(isSixDigits("abcdef")).toBe(false);
    expect(isSixDigits("12 456")).toBe(false);
  });
});

describe("EnrollmentForm — the QR", () => {
  it("draws the QR as an <img> from the server's data URL", () => {
    // The backend renders the QR from the `otpauth://` URI and drops the URI (spec §5.3), so a data URL
    // in an `<img>` is the whole interface: there is nothing to decode client-side.
    expect(body).toMatch(/<img[\s\S]{0,200}?src=\{props\.enrollment\.qrDataUrl\}/);
    expect(body).toMatch(/alt="[^"]*"/);
  });
});

describe("EnrollmentForm — the code input", () => {
  it("is a six-digit numeric field, three ways", () => {
    // `inputmode` asks a phone for the number pad; `pattern` is what a numeric keypad on some Android
    // keyboards still filters on; `maxLength` is the hard cap in the DOM.
    expect(body).toMatch(/inputmode="numeric"/);
    expect(body).toMatch(/pattern="\[0-9\]\{6\}"/);
    expect(body).toMatch(/maxLength=\{6\}/);
  });

  it("routes every edit through normalizeCode and the submit through isSixDigits", () => {
    expect(body).toMatch(/normalizeCode\(/);
    expect(body).toMatch(/isSixDigits\(/);
  });

  it("disables the submit button while busy, so a double click cannot spend two attempts", () => {
    // `canSubmit` is `isSixDigits(code()) && !busy`, so the guard is one expression rather than a
    // `disabled` attribute that a later edit could loosen on its own.
    expect(body).toMatch(/const canSubmit = createMemo\(\(\) => isSixDigits\(code\(\)\) && !props\.busy\)/);
    expect(body).toMatch(/<button class=\{styles\.submit\} type="submit" disabled=\{!canSubmit\(\)\}>/);
  });
});

describe("EnrollmentForm — the ways out", () => {
  it("shows the error the page passed down", () => {
    expect(body).toMatch(/props\.error/);
    expect(body).toMatch(/role="alert"/);
  });

  it("offers 取消 only when the caller can act on it", () => {
    // The prop is optional: the setup wizard's enrollment can be cancelled (`DELETE /api/setup`), and a
    // flow with no cancel route would otherwise render a button that does nothing.
    expect(body).toMatch(/props\.onCancel/);
    expect(body).toMatch(/<Show when=\{props\.onCancel\}/);
  });

  it("tells the user the code expires, since the record really does", () => {
    // 15 minutes (spec §5.3). A stale QR is the single most likely dead end: the code is right and the
    // server refuses because the record is gone.
    expect(body).toContain("过期");
  });
});

describe("EnrollmentForm — the secret never reaches the DOM", () => {
  /**
   * The one property that must hold no matter how the component is restyled.
   *
   * The backend deliberately never serialises the TOTP secret or the `otpauth://` URI (spec §5.3): the QR
   * is rendered from the URI server-side and the URI is then dropped, so `Enrollment` carries only
   * `qrDataUrl` and `expiresAt`. A component that reconstituted a URI — for a "copy this into your app"
   * affordance, say — would hand the second factor to anyone who can screenshot the page, and a `data-*`
   * attribute carrying it would put it in the DOM for any script (or browser extension) to read.
   */
  it("names no otpauth URI and no secret field", () => {
    expect(body).not.toMatch(/otpauth/i);
    expect(body).not.toMatch(/\bsecret\b/i);
  });

  it("puts the enrollment's two fields nowhere but the <img> src", () => {
    // `qrDataUrl` appears once, as the image source. A second mention would be a copyable rendering of
    // the code generator.
    expect(body.match(/qrDataUrl/g)?.length).toBe(1);
    expect(body).not.toMatch(/data-[a-z-]*=\{props\.enrollment/);
  });

  it("does not write the QR into a link the user could open or share", () => {
    expect(body).not.toMatch(/<a[\s\S]{0,120}?qrDataUrl/);
  });
});
