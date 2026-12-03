//! Two-factor sign-in with an authenticator app: TOTP (RFC 6238, SHA-1,
//! six digits, 30-second steps, which every authenticator app accepts) and
//! one-time recovery codes.
//!
//! A user's secret lives in `user_totp` only once they confirmed a code; a
//! setup in progress keeps it in the server-side session. Recovery codes are
//! stored as SHA-256: they are random enough that a slow hash adds nothing.

use chrono::{DateTime, Utc};
use hmac::{Hmac, KeyInit, Mac};
use rand::RngExt;
use sha1::Sha1;
use sha2::{Digest, Sha256};

use crate::db::DbPool;
use crate::error::{AppError, AppResult};

/// Seconds per time step.
const STEP_SECONDS: u64 = 30;
/// Steps accepted on either side of now, for clocks that drift.
const SKEW_STEPS: i64 = 1;
/// Bytes of a new secret: 160 bits, the HMAC-SHA-1 block RFC 4226 advises.
const SECRET_BYTES: usize = 20;
/// Recovery codes handed out at once.
pub const RECOVERY_CODE_COUNT: usize = 10;
/// Characters of a recovery code, without the dash.
const RECOVERY_CODE_LEN: usize = 10;

const BASE32_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
/// Recovery codes leave out characters that read alike (0/o, 1/l/i).
const RECOVERY_ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";

/// A new random secret, base32 as an authenticator app expects it.
pub fn generate_secret() -> String {
    let bytes: [u8; SECRET_BYTES] = rand::rng().random();
    base32_encode(&bytes)
}

/// RFC 4648 base32 without padding.
pub fn base32_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(5) * 8);
    let (mut buffer, mut bits) = (0u32, 0u32);
    for &byte in bytes {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(BASE32_ALPHABET[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(BASE32_ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// RFC 4648 base32, case-insensitive, ignoring spaces and padding. `None` on
/// a character outside the alphabet.
pub fn base32_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 5 / 8);
    let (mut buffer, mut bits) = (0u32, 0u32);
    for c in text.bytes().filter(|c| *c != b' ' && *c != b'=') {
        let value = BASE32_ALPHABET
            .iter()
            .position(|a| *a == c.to_ascii_uppercase())? as u32;
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}

/// The six-digit HOTP code (RFC 4226) of `secret` at `counter`.
/// `None` only if the HMAC refused the key, which it never does.
pub fn hotp(secret: &[u8], counter: u64) -> Option<u32> {
    let mut mac = <Hmac<Sha1> as KeyInit>::new_from_slice(secret).ok()?;
    mac.update(&counter.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = (digest[digest.len() - 1] & 0x0f) as usize;
    let value = u32::from_be_bytes([
        digest[offset] & 0x7f,
        digest[offset + 1],
        digest[offset + 2],
        digest[offset + 3],
    ]);
    Some(value % 1_000_000)
}

/// The time step `unix_seconds` falls in.
pub fn step_at(unix_seconds: i64) -> i64 {
    unix_seconds.div_euclid(STEP_SECONDS as i64)
}

/// The step `code` belongs to, within the skew around `now_step`, and only
/// after `after` (the last step accepted), so a code is never accepted
/// twice. `None` for a wrong, reused or malformed code.
pub fn matching_step(secret: &[u8], code: &str, now_step: i64, after: Option<i64>) -> Option<i64> {
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let code: u32 = code.parse().ok()?;
    (now_step - SKEW_STEPS..=now_step + SKEW_STEPS)
        .filter(|step| *step >= 0 && after.is_none_or(|last| *step > last))
        .find(|step| hotp(secret, *step as u64) == Some(code))
}

/// The `otpauth://` URI an authenticator app scans as a QR code.
pub fn otpauth_uri(issuer: &str, account: &str, secret: &str) -> String {
    let encode = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    // The label's issuer prefix and the parameter must agree (Key URI Format).
    format!(
        "otpauth://totp/{}:{}?secret={}&issuer={}&algorithm=SHA1&digits=6&period={}",
        encode(issuer),
        encode(account),
        secret,
        encode(issuer),
        STEP_SECONDS
    )
    .replace('+', "%20")
}

/// A code as typed, without the spaces apps show inside it ("123 456").
pub fn compact_code(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Whether `code` has the shape of a TOTP code rather than a recovery code.
pub fn looks_like_totp(code: &str) -> bool {
    code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit())
}

/// A new recovery code, `xxxxx-xxxxx`.
fn generate_recovery_code() -> String {
    let mut rng = rand::rng();
    let chars: String = (0..RECOVERY_CODE_LEN)
        .map(|_| RECOVERY_ALPHABET[rng.random_range(0..RECOVERY_ALPHABET.len())] as char)
        .collect();
    format!("{}-{}", &chars[..5], &chars[5..])
}

/// A recovery code as typed, reduced to what is hashed: lowercase, without
/// dashes or spaces.
pub fn normalize_recovery_code(code: &str) -> String {
    code.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .flat_map(char::to_lowercase)
        .collect()
}

fn hash_recovery_code(code: &str) -> String {
    hex::encode(Sha256::digest(normalize_recovery_code(code).as_bytes()))
}

/// A user's two-factor state, without the secret.
pub struct TwoFactorStatus {
    pub enabled_at: DateTime<Utc>,
    pub recovery_codes_remaining: i64,
}

pub struct TwoFactorService;

impl TwoFactorService {
    /// The user's state, or `None` when two-factor sign-in is off.
    pub async fn status(pool: &DbPool, user_id: i32) -> AppResult<Option<TwoFactorStatus>> {
        let enabled_at: Option<(DateTime<Utc>,)> =
            sqlx::query_as("SELECT enabled_at FROM user_totp WHERE user_id = $1")
                .bind(user_id)
                .fetch_optional(pool)
                .await?;
        let Some((enabled_at,)) = enabled_at else {
            return Ok(None);
        };
        let (remaining,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM user_recovery_codes WHERE user_id = $1 AND used_at IS NULL",
        )
        .bind(user_id)
        .fetch_one(pool)
        .await?;
        Ok(Some(TwoFactorStatus {
            enabled_at,
            recovery_codes_remaining: remaining,
        }))
    }

    pub async fn is_enabled(pool: &DbPool, user_id: i32) -> AppResult<bool> {
        let row: Option<(i32,)> =
            sqlx::query_as("SELECT user_id FROM user_totp WHERE user_id = $1")
                .bind(user_id)
                .fetch_optional(pool)
                .await?;
        Ok(row.is_some())
    }

    /// Every user with two-factor sign-in on, for the team roster.
    pub async fn enabled_user_ids(pool: &DbPool) -> AppResult<Vec<i32>> {
        let rows: Vec<(i32,)> = sqlx::query_as("SELECT user_id FROM user_totp")
            .fetch_all(pool)
            .await?;
        Ok(rows.into_iter().map(|(id,)| id).collect())
    }

    /// Turns two-factor sign-in on with a secret whose code at `step` the
    /// user just typed, ends every session of theirs, and returns their
    /// recovery codes, in plain text this once. A user who already has it on
    /// gets a conflict.
    pub async fn enable(
        pool: &DbPool,
        user_id: i32,
        secret: &str,
        step: i64,
    ) -> AppResult<Vec<String>> {
        let mut tx = pool.begin().await?;
        Self::lock_user(&mut tx, user_id).await?;
        let inserted = sqlx::query(
            "INSERT INTO user_totp (user_id, secret, last_step, enabled_at) VALUES ($1, $2, $3, $4)
             ON CONFLICT (user_id) DO NOTHING",
        )
        .bind(user_id)
        .bind(secret)
        .bind(step)
        .bind(Utc::now())
        .execute(&mut *tx)
        .await?;
        if inserted.rows_affected() == 0 {
            return Err(AppError::Conflict(
                "Two-factor sign-in is already on".to_string(),
            ));
        }
        let codes = Self::replace_codes(&mut tx, user_id).await?;
        // Sessions opened with the password alone end with it.
        crate::services::AuthSessionService::revoke_user_sessions(&mut *tx, user_id).await?;
        tx.commit().await?;
        Ok(codes)
    }

    /// New recovery codes in place of the old ones, used or not. `None`,
    /// with nothing written, when two-factor sign-in is off: it may have been
    /// turned off while the caller was still confirming their password.
    pub async fn regenerate_recovery_codes(
        pool: &DbPool,
        user_id: i32,
    ) -> AppResult<Option<Vec<String>>> {
        // Read-then-write: BEGIN IMMEDIATE on SQLite, the user's row on
        // PostgreSQL, so the check and the new codes see one state.
        let mut tx = crate::db::begin_write(pool).await?;
        Self::lock_user(&mut tx, user_id).await?;
        let enrolled: Option<(i32,)> =
            sqlx::query_as("SELECT user_id FROM user_totp WHERE user_id = $1")
                .bind(user_id)
                .fetch_optional(&mut *tx)
                .await?;
        if enrolled.is_none() {
            return Ok(None);
        }
        let codes = Self::replace_codes(&mut tx, user_id).await?;
        tx.commit().await?;
        Ok(Some(codes))
    }

    /// Queues writers to one user's two-factor state on PostgreSQL, where two
    /// overlapping regenerations would otherwise each delete only the codes
    /// committed before them and both sets would stay valid. SQLite runs one
    /// writer at a time already.
    async fn lock_user(
        tx: &mut sqlx::Transaction<'_, crate::db::Db>,
        user_id: i32,
    ) -> AppResult<()> {
        #[cfg(feature = "postgres")]
        sqlx::query("SELECT id FROM users WHERE id = $1 FOR UPDATE")
            .bind(user_id)
            .execute(&mut **tx)
            .await?;
        #[cfg(not(feature = "postgres"))]
        let _ = (tx, user_id);
        Ok(())
    }

    async fn replace_codes(
        tx: &mut sqlx::Transaction<'_, crate::db::Db>,
        user_id: i32,
    ) -> AppResult<Vec<String>> {
        sqlx::query("DELETE FROM user_recovery_codes WHERE user_id = $1")
            .bind(user_id)
            .execute(&mut **tx)
            .await?;
        let codes: Vec<String> = (0..RECOVERY_CODE_COUNT)
            .map(|_| generate_recovery_code())
            .collect();
        for code in &codes {
            sqlx::query("INSERT INTO user_recovery_codes (user_id, code_hash) VALUES ($1, $2)")
                .bind(user_id)
                .bind(hash_recovery_code(code))
                .execute(&mut **tx)
                .await?;
        }
        Ok(codes)
    }

    /// Turns two-factor sign-in off and drops the recovery codes. `false`
    /// when it was not on.
    pub async fn disable(pool: &DbPool, user_id: i32) -> AppResult<bool> {
        let mut tx = pool.begin().await?;
        let disabled = Self::disable_in(&mut tx, user_id).await?;
        tx.commit().await?;
        Ok(disabled)
    }

    /// An admin's reset: turns it off and ends the user's sessions in one
    /// transaction, so a failure leaves both as they were and a retry does
    /// both again. `false`, with nothing changed, when it was not on.
    pub async fn reset(pool: &DbPool, user_id: i32) -> AppResult<bool> {
        let mut tx = pool.begin().await?;
        if !Self::disable_in(&mut tx, user_id).await? {
            return Ok(false);
        }
        // Whoever made the reset necessary may hold a session.
        crate::services::AuthSessionService::revoke_user_sessions(&mut *tx, user_id).await?;
        tx.commit().await?;
        Ok(true)
    }

    async fn disable_in(
        tx: &mut sqlx::Transaction<'_, crate::db::Db>,
        user_id: i32,
    ) -> AppResult<bool> {
        Self::lock_user(tx, user_id).await?;
        // The codes go with the row they reference (ON DELETE CASCADE).
        let deleted = sqlx::query("DELETE FROM user_totp WHERE user_id = $1")
            .bind(user_id)
            .execute(&mut **tx)
            .await?;
        Ok(deleted.rows_affected() > 0)
    }

    /// Checks a code typed at sign-in: a TOTP code from the user's app, or
    /// one of their unused recovery codes, which it spends. Each is accepted
    /// once only, also when two requests race.
    pub async fn verify(pool: &DbPool, user_id: i32, code: &str) -> AppResult<bool> {
        let code = compact_code(code);
        if looks_like_totp(&code) {
            Self::verify_totp(pool, user_id, &code).await
        } else {
            Self::spend_recovery_code(pool, user_id, &code).await
        }
    }

    async fn verify_totp(pool: &DbPool, user_id: i32, code: &str) -> AppResult<bool> {
        let row: Option<(String, Option<i64>)> =
            sqlx::query_as("SELECT secret, last_step FROM user_totp WHERE user_id = $1")
                .bind(user_id)
                .fetch_optional(pool)
                .await?;
        let Some((secret_text, last_step)) = row else {
            return Ok(false);
        };
        let secret = base32_decode(&secret_text)
            .ok_or_else(|| AppError::Internal("Stored TOTP secret is not base32".to_string()))?;
        let Some(step) = matching_step(&secret, code, step_at(Utc::now().timestamp()), last_step)
        else {
            return Ok(false);
        };
        // Only the request that moves `last_step` forward wins a race, and
        // only on the secret the code was checked against: one turned off
        // and on again in between is another authenticator.
        let updated = sqlx::query(
            "UPDATE user_totp SET last_step = $1
             WHERE user_id = $2 AND secret = $3 AND (last_step IS NULL OR last_step < $1)",
        )
        .bind(step)
        .bind(user_id)
        .bind(&secret_text)
        .execute(pool)
        .await?;
        Ok(updated.rows_affected() == 1)
    }

    async fn spend_recovery_code(pool: &DbPool, user_id: i32, code: &str) -> AppResult<bool> {
        if normalize_recovery_code(code).len() != RECOVERY_CODE_LEN {
            return Ok(false);
        }
        let updated = sqlx::query(
            "UPDATE user_recovery_codes SET used_at = $1
             WHERE user_id = $2 AND code_hash = $3 AND used_at IS NULL",
        )
        .bind(Utc::now())
        .bind(user_id)
        .bind(hash_recovery_code(code))
        .execute(pool)
        .await?;
        Ok(updated.rows_affected() > 0)
    }
}
