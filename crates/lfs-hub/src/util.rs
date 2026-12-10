//! Small helpers: time, random tokens, hashing.

use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since the Unix epoch.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// A random token as lowercase hex (`bytes` random bytes).
pub fn random_token(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::fill(&mut buf[..]);
    hex::encode(buf)
}

/// A random code of `len` decimal digits.
pub fn random_digits(len: usize) -> String {
    let mut buf = vec![0u8; len];
    rand::fill(&mut buf[..]);
    // Rejection sampling keeps every digit equally likely.
    let mut out = String::with_capacity(len);
    let mut i = 0;
    while out.len() < len {
        if i == buf.len() {
            rand::fill(&mut buf[..]);
            i = 0;
        }
        let b = buf[i];
        i += 1;
        if b < 250 {
            out.push(char::from(b'0' + b % 10));
        }
    }
    out
}

/// Tokens are stored hashed, so a copy of the database can't be used to log in.
pub fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

pub fn hash_passphrase(pass: &str) -> Result<String, String> {
    use argon2::password_hash::PasswordHasher;
    argon2::Argon2::default()
        .hash_password(pass.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| e.to_string())
}

pub fn verify_passphrase(pass: &str, hash: &str) -> bool {
    use argon2::password_hash::{phc::PasswordHash, PasswordVerifier};
    PasswordHash::new(hash).is_ok_and(|h| {
        argon2::Argon2::default()
            .verify_password(pass.as_bytes(), &h)
            .is_ok()
    })
}

/// "1 hour 5 min", "15 min", "40 s"
pub fn format_duration(secs: i64) -> String {
    let secs = secs.max(0);
    if secs < 60 {
        return format!("{secs} s");
    }
    let m = (secs + 59) / 60;
    match (m / 60, m % 60) {
        (0, m) => format!("{m} min"),
        (1, 0) => "1 hour".into(),
        (h, 0) => format!("{h} hours"),
        (1, m) => format!("1 hour {m} min"),
        (h, m) => format!("{h} hours {m} min"),
    }
}

pub fn minutes_label(min: u32) -> String {
    format_duration(i64::from(min) * 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_random_hex() {
        let a = random_token(16);
        assert_eq!(a.len(), 32);
        assert_ne!(a, random_token(16));
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn digits() {
        let d = random_digits(6);
        assert_eq!(d.len(), 6);
        assert!(d.chars().all(|c| c.is_ascii_digit()));
    }

    #[test]
    fn passphrases() {
        let h = hash_passphrase("correct horse").unwrap();
        assert!(h.starts_with("$argon2id$"));
        assert!(verify_passphrase("correct horse", &h));
        assert!(!verify_passphrase("wrong", &h));
        assert!(!verify_passphrase("x", "not a hash"));
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration(-5), "0 s");
        assert_eq!(format_duration(40), "40 s");
        assert_eq!(format_duration(61), "2 min");
        assert_eq!(format_duration(900), "15 min");
        assert_eq!(format_duration(3600), "1 hour");
        assert_eq!(format_duration(3900), "1 hour 5 min");
        assert_eq!(format_duration(7200), "2 hours");
        assert_eq!(minutes_label(180), "3 hours");
    }
}
