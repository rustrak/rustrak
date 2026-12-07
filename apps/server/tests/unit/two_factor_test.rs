//! TOTP and recovery-code primitives (`services::two_factor`).

use rustrak::services::two_factor::{
    base32_decode, base32_encode, generate_secret, hotp, looks_like_totp, matching_step,
    normalize_recovery_code, otpauth_uri, step_at,
};

/// The SHA-1 secret of RFC 6238 Appendix B.
const RFC_SECRET: &[u8] = b"12345678901234567890";

#[test]
fn hotp_matches_rfc_6238_vectors_truncated_to_six_digits() {
    // (time, 8-digit code from the RFC); the last six digits are ours.
    for (time, code) in [
        (59, 94287082u32),
        (1111111109, 7081804),
        (1111111111, 14050471),
        (1234567890, 89005924),
        (2000000000, 69279037),
    ] {
        let step = step_at(time) as u64;
        assert_eq!(
            hotp(RFC_SECRET, step),
            Some(code % 1_000_000),
            "time {time}"
        );
    }
}

#[test]
fn base32_follows_rfc_4648() {
    for (raw, encoded) in [
        ("", ""),
        ("f", "MY"),
        ("fo", "MZXQ"),
        ("foo", "MZXW6"),
        ("foob", "MZXW6YQ"),
        ("fooba", "MZXW6YTB"),
        ("foobar", "MZXW6YTBOI"),
    ] {
        assert_eq!(base32_encode(raw.as_bytes()), encoded);
        assert_eq!(base32_decode(encoded).unwrap(), raw.as_bytes());
    }
    // As an app shows it: lowercase, grouped, padded.
    assert_eq!(base32_decode("mzxw 6ytb oi======").unwrap(), b"foobar");
    assert_eq!(base32_decode("MZ1W"), None);
}

#[test]
fn a_new_secret_is_160_bits_and_never_repeats() {
    let a = generate_secret();
    assert_eq!(base32_decode(&a).unwrap().len(), 20);
    assert_ne!(a, generate_secret());
}

#[test]
fn matching_step_accepts_one_step_of_drift_either_way() {
    let now = step_at(1234567890);
    for step in [now - 1, now, now + 1] {
        let code = format!("{:06}", hotp(RFC_SECRET, step as u64).unwrap());
        assert_eq!(matching_step(RFC_SECRET, &code, now, None), Some(step));
    }
    let far = format!("{:06}", hotp(RFC_SECRET, (now + 2) as u64).unwrap());
    assert_eq!(matching_step(RFC_SECRET, &far, now, None), None);
}

#[test]
fn matching_step_refuses_a_code_at_or_before_the_last_accepted_step() {
    let now = step_at(1234567890);
    let code = format!("{:06}", hotp(RFC_SECRET, now as u64).unwrap());
    assert_eq!(matching_step(RFC_SECRET, &code, now, Some(now)), None);
    assert_eq!(
        matching_step(RFC_SECRET, &code, now, Some(now - 1)),
        Some(now)
    );
}

#[test]
fn matching_step_refuses_malformed_codes() {
    let now = step_at(1234567890);
    for code in ["", "12345", "1234567", "12a456", " 05924"] {
        assert_eq!(matching_step(RFC_SECRET, code, now, None), None, "{code:?}");
    }
}

#[test]
fn recovery_codes_are_told_apart_from_totp_codes() {
    assert!(looks_like_totp("005924"));
    assert!(!looks_like_totp("abcde-fghjk"));
    assert_eq!(normalize_recovery_code(" ABCDE-fghjk "), "abcdefghjk");
}

#[test]
fn otpauth_uri_names_the_issuer_and_escapes_the_account() {
    let uri = otpauth_uri("Rustrak", "a b+c@example.com", "MZXW6YTBOI");
    assert_eq!(
        uri,
        "otpauth://totp/Rustrak:a%20b%2Bc%40example.com?secret=MZXW6YTBOI&issuer=Rustrak&algorithm=SHA1&digits=6&period=30"
    );
}
