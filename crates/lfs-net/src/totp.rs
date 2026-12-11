//! Parent codes for when the hub can't be reached: standard TOTP
//! (RFC 6238, HMAC-SHA1, 6 digits, 30 seconds), so any authenticator app
//! can show them.
//!
//! The hub makes one secret per computer and shows it to parents as a QR
//! code; the computer gets it over its authenticated link to the hub.

use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;

/// Seconds each code lasts.
pub const PERIOD: u64 = 30;
/// Digits in a code.
pub const DIGITS: usize = 6;
/// Bytes in a new secret (160 bits, as RFC 4226 recommends).
pub const SECRET_LEN: usize = 20;
/// Codes from this many periods before or after now are also accepted, for
/// clocks that are a little off and parents who type slowly.
pub const WINDOW: u64 = 1;

/// The code for time step `step`.
pub fn code_at(secret: &[u8], step: u64) -> u32 {
    let mut mac = <Hmac<Sha1> as KeyInit>::new_from_slice(secret).expect("HMAC takes any key");
    mac.update(&step.to_be_bytes());
    let h = mac.finalize().into_bytes();
    let off = usize::from(h[h.len() - 1] & 0x0f);
    let bin = u32::from_be_bytes([h[off] & 0x7f, h[off + 1], h[off + 2], h[off + 3]]);
    bin % 10u32.pow(DIGITS as u32)
}

/// The time step for a Unix time.
pub fn step(unix_secs: u64) -> u64 {
    unix_secs / PERIOD
}

/// A code as people see it, with leading zeros.
pub fn format_code(code: u32) -> String {
    format!("{code:0width$}", width = DIGITS)
}

/// Check `typed` at `unix_secs`. Returns the time step it belongs to, so the
/// caller can refuse that step and older ones next time (each code works once).
/// Steps up to `used` are refused.
pub fn verify(secret: &[u8], typed: &str, unix_secs: u64, used: u64) -> Option<u64> {
    let digits: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
    if digits.len() != DIGITS || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let want: u32 = digits.parse().ok()?;
    let now = step(unix_secs);
    let mut found = None;
    // Check every step in the window, so how long this takes doesn't say which one matched.
    for s in now.saturating_sub(WINDOW)..=now + WINDOW {
        if s > used && code_at(secret, s) == want && found.is_none() {
            found = Some(s);
        }
    }
    found
}

/// Base32 without padding, as authenticator apps expect.
pub fn to_base32(secret: &[u8]) -> String {
    data_encoding::BASE32_NOPAD.encode(secret)
}

/// Read a base32 secret (any case, spaces and padding ignored).
pub fn from_base32(s: &str) -> Option<Vec<u8>> {
    let clean: String = s
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '=')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    data_encoding::BASE32_NOPAD
        .decode(clean.as_bytes())
        .ok()
        .filter(|b| !b.is_empty())
}

/// The `otpauth://` link an authenticator app reads from a QR code.
/// `account` is the computer's name.
pub fn otpauth_uri(issuer: &str, account: &str, secret: &[u8]) -> String {
    let issuer_enc = percent(issuer);
    format!(
        "otpauth://totp/{issuer_enc}:{}?secret={}&issuer={issuer_enc}&algorithm=SHA1&digits={DIGITS}&period={PERIOD}",
        percent(account),
        to_base32(secret)
    )
}

fn percent(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const RFC_SECRET: &[u8] = b"12345678901234567890";

    #[test]
    fn rfc6238_vectors() {
        // RFC 6238 appendix B, SHA-1, last 6 of the 8 digits.
        for (t, code) in [
            (59u64, 287_082u32),
            (1_111_111_109, 81_804),
            (1_111_111_111, 50_471),
            (1_234_567_890, 5_924),
            (2_000_000_000, 279_037),
        ] {
            assert_eq!(code_at(RFC_SECRET, step(t)), code, "time {t}");
        }
        assert_eq!(format_code(5_924), "005924");
    }

    #[test]
    fn verify_window_and_reuse() {
        let t = 1_234_567_890;
        let now = step(t);
        let c = format_code(code_at(RFC_SECRET, now));
        assert_eq!(verify(RFC_SECRET, &c, t, 0), Some(now));
        assert_eq!(
            verify(RFC_SECRET, &format!(" {} {} ", &c[..3], &c[3..]), t, 0),
            Some(now)
        );
        // Used once: refused.
        assert_eq!(verify(RFC_SECRET, &c, t, now), None);
        // One period late or early still works; two doesn't.
        assert_eq!(verify(RFC_SECRET, &c, t + PERIOD, 0), Some(now));
        assert_eq!(verify(RFC_SECRET, &c, t - PERIOD, 0), Some(now));
        assert_eq!(verify(RFC_SECRET, &c, t + 2 * PERIOD, 0), None);
        // Junk.
        assert_eq!(verify(RFC_SECRET, "12345", t, 0), None);
        assert_eq!(verify(RFC_SECRET, "abcdef", t, 0), None);
        assert_eq!(verify(RFC_SECRET, "", t, 0), None);
    }

    #[test]
    fn base32_and_uri() {
        let b = to_base32(RFC_SECRET);
        assert_eq!(b, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(from_base32(&b.to_lowercase()).unwrap(), RFC_SECRET);
        assert_eq!(
            from_base32("GEZD GNBV GY3T QOJQ GEZD GNBV GY3T QOJQ").unwrap(),
            RFC_SECRET
        );
        assert_eq!(from_base32("not base32!"), None);
        assert_eq!(
            otpauth_uri("Family Safety", "Study PC", RFC_SECRET),
            "otpauth://totp/Family%20Safety:Study%20PC?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Family%20Safety&algorithm=SHA1&digits=6&period=30"
        );
    }
}
