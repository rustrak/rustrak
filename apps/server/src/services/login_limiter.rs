//! Password login attempts per email: ten a minute, as Sentry limits
//! `auth:login:username` (`src/sentry/api/endpoints/auth_login.py`). Every
//! attempt counts, right or wrong, and an unknown email counts like a known
//! one, so the limit itself says nothing about which accounts exist.
//!
//! In memory because one process owns the database. Keyed by the SHA-256 of
//! the normalized email (Sentry keys by its md5), so an entry is the same size
//! whatever the caller sends. Expired entries are swept once a window, so none
//! outlives two; a new email costs an Argon2 run, which keeps the map small.

use sha2::{Digest as _, Sha256};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const LIMIT: u32 = 10;
const WINDOW: Duration = Duration::from_secs(60);

pub struct LoginLimiter {
    limit: u32,
    window: Duration,
    state: Mutex<State>,
}

impl Default for LoginLimiter {
    fn default() -> Self {
        Self::new(LIMIT, WINDOW)
    }
}

#[derive(Default)]
struct State {
    attempts: HashMap<[u8; 32], (Instant, u32)>,
    last_sweep: Option<Instant>,
}

impl LoginLimiter {
    fn new(limit: u32, window: Duration) -> Self {
        Self {
            limit,
            window,
            state: Mutex::default(),
        }
    }

    /// Records one attempt for `email`. `Err` holds the seconds until the
    /// next attempt is allowed.
    pub fn attempt(&self, email: &str) -> Result<(), u64> {
        self.attempt_at(email, Instant::now())
    }

    fn attempt_at(&self, email: &str, now: Instant) -> Result<(), u64> {
        let key = Sha256::digest(crate::models::User::normalize_email(email)).into();
        self.attempt_key(key, now).map_err(|l| l.retry_after)
    }

    fn attempt_key(&self, key: [u8; 32], now: Instant) -> Result<(), Lockout> {
        let (limit, window) = (self.limit, self.window);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let State {
            attempts,
            last_sweep,
        } = &mut *state;
        let sweep_due = last_sweep.is_none_or(|at| now.duration_since(at) >= window);
        if sweep_due {
            attempts.retain(|_, (start, _)| now.duration_since(*start) < window);
            *last_sweep = Some(now);
        }
        let (start, count) = attempts.entry(key).or_insert((now, 0));
        if now.duration_since(*start) >= window {
            (*start, *count) = (now, 0);
        }
        *count += 1;
        if *count <= limit {
            return Ok(());
        }
        let left = window.saturating_sub(now.duration_since(*start));
        Err(Lockout {
            retry_after: left.as_secs_f64().ceil().max(1.0) as u64,
            first: *count == limit + 1,
        })
    }

    /// Hands one attempt back, for a caller that counts only failures.
    fn refund_key(&self, key: [u8; 32]) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, count)) = state.attempts.get_mut(&key) {
            *count = count.saturating_sub(1);
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.state.lock().unwrap().attempts.len()
    }
}

/// A refused attempt: the seconds until the next one is allowed, and whether
/// this is the attempt that went over the limit, the one worth telling
/// someone about.
#[derive(Debug, PartialEq)]
pub struct Lockout {
    pub retry_after: u64,
    pub first: bool,
}

/// Wrong codes typed at the second step of a password login, per account:
/// five every fifteen minutes. A right code is handed back
/// ([`TwoFactorLimiter::refund`]), so signing in often locks nobody out. A six-digit code with one step of drift either way
/// is guessed with 3 in 1,000,000 odds a try, so this keeps a month of
/// non-stop guessing under 5%, where ten a minute reached 70%.
///
/// Its own map, keyed by user id: on the email limiter's map a login with a
/// crafted "email" could spend another account's budget.
pub struct TwoFactorLimiter(LoginLimiter);

const TWO_FACTOR_LIMIT: u32 = 5;
const TWO_FACTOR_WINDOW: Duration = Duration::from_secs(15 * 60);

impl Default for TwoFactorLimiter {
    fn default() -> Self {
        Self(LoginLimiter::new(TWO_FACTOR_LIMIT, TWO_FACTOR_WINDOW))
    }
}

impl TwoFactorLimiter {
    /// Takes one attempt for `user_id` before its code is checked.
    pub fn attempt(&self, user_id: i32) -> Result<(), Lockout> {
        self.attempt_at(user_id, Instant::now())
    }

    fn attempt_at(&self, user_id: i32, now: Instant) -> Result<(), Lockout> {
        self.0.attempt_key(Self::key(user_id), now)
    }

    /// Hands back the attempt of a code that was right.
    pub fn refund(&self, user_id: i32) {
        self.0.refund_key(Self::key(user_id));
    }

    fn key(user_id: i32) -> [u8; 32] {
        Sha256::digest(user_id.to_be_bytes()).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_resets_after_a_minute() {
        let limiter = LoginLimiter::default();
        let t0 = Instant::now();
        for _ in 0..LIMIT {
            assert!(limiter.attempt_at("a@example.com", t0).is_ok());
        }
        assert_eq!(limiter.attempt_at("a@example.com", t0), Err(60));
        assert_eq!(
            limiter.attempt_at("a@example.com", t0 + Duration::from_secs(45)),
            Err(15)
        );
        assert!(limiter.attempt_at("a@example.com", t0 + WINDOW).is_ok());
    }

    #[test]
    fn two_factor_codes_allow_five_per_fifteen_minutes() {
        let limiter = TwoFactorLimiter::default();
        let t0 = Instant::now();
        for _ in 0..TWO_FACTOR_LIMIT {
            assert!(limiter.attempt_at(7, t0).is_ok());
        }
        assert_eq!(
            limiter.attempt_at(7, t0).map_err(|l| l.retry_after),
            Err(900)
        );
        assert!(limiter.attempt_at(8, t0).is_ok(), "per account");
        assert!(limiter.attempt_at(7, t0 + TWO_FACTOR_WINDOW).is_ok());
    }

    #[test]
    fn only_the_attempt_that_locks_an_account_says_so() {
        let limiter = TwoFactorLimiter::default();
        let t0 = Instant::now();
        for _ in 0..TWO_FACTOR_LIMIT {
            limiter.attempt_at(7, t0).unwrap();
        }
        let first = limiter.attempt_at(7, t0).unwrap_err();
        assert!(first.first);
        assert!(!limiter.attempt_at(7, t0).unwrap_err().first);
    }

    #[test]
    fn a_right_two_factor_code_is_not_counted() {
        let limiter = TwoFactorLimiter::default();
        let t0 = Instant::now();
        for _ in 0..TWO_FACTOR_LIMIT * 3 {
            assert!(limiter.attempt_at(7, t0).is_ok());
            limiter.refund(7);
        }
        // Wrong ones still add up between the right ones.
        for _ in 0..TWO_FACTOR_LIMIT {
            assert!(limiter.attempt_at(7, t0).is_ok());
        }
        assert_eq!(
            limiter.attempt_at(7, t0).map_err(|l| l.retry_after),
            Err(900)
        );
    }

    #[test]
    fn expired_entries_are_swept_once_a_window() {
        let limiter = LoginLimiter::default();
        let t0 = Instant::now();
        limiter.attempt_at("early@example.com", t0).unwrap();
        limiter.attempt_at("late@example.com", t0 + WINDOW).unwrap();
        assert_eq!(limiter.len(), 1);
    }
}
