//! Archived until a condition is met: Sentry's `GroupSnooze`, written from
//! its behaviour (`models/groupsnooze.py`).

use chrono::{DateTime, Utc};

use crate::error::{AppError, AppResult};

/// Sentry's longest window: a week, in minutes.
const MAX_WINDOW: i64 = 7 * 24 * 60;

/// What archives an issue until a condition is met, as `statusDetails`
/// asks for it. Zero is not a condition, as in Sentry.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SnoozeRequest {
    /// Minutes until it ends.
    pub duration: Option<i64>,
    pub count: Option<i64>,
    /// Minutes `count` events must arrive in; from now when unset.
    pub window: Option<i64>,
    pub user_count: Option<i64>,
    /// Minutes `user_count` users must arrive in; from now when unset.
    pub user_window: Option<i64>,
}

impl SnoozeRequest {
    /// The request, refused when a value is negative or a window is longer
    /// than a week; `None` when it holds no condition.
    pub fn validated(self) -> AppResult<Option<Self>> {
        let fields = [
            ("ignoreDuration", self.duration, i64::MAX),
            ("ignoreCount", self.count, i64::MAX),
            ("ignoreWindow", self.window, MAX_WINDOW),
            ("ignoreUserCount", self.user_count, i64::MAX),
            ("ignoreUserWindow", self.user_window, MAX_WINDOW),
        ];
        for (name, value, max) in fields {
            if value.is_some_and(|v| !(0..=max).contains(&v)) {
                return Err(AppError::Validation(format!(
                    "{name} must be between 0 and {max}"
                )));
            }
        }
        let set = |v: Option<i64>| v.filter(|v| *v > 0);
        let request = Self {
            duration: set(self.duration),
            count: set(self.count),
            window: set(self.window),
            user_count: set(self.user_count),
            user_window: set(self.user_window),
        };
        let any =
            request.duration.is_some() || request.count.is_some() || request.user_count.is_some();
        Ok(any.then_some(request))
    }
}

/// An issue's snooze, as stored.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Snooze {
    pub until_at: Option<DateTime<Utc>>,
    pub event_count: Option<i64>,
    pub event_window: Option<i64>,
    pub user_count: Option<i64>,
    pub user_window: Option<i64>,
    pub times_seen: i64,
    pub users_seen: i64,
}

impl Snooze {
    /// Sentry's `statusDetails` of an issue archived until a condition is met.
    pub fn status_details(&self) -> serde_json::Value {
        serde_json::json!({
            "ignoreUntil": self.until_at,
            "ignoreCount": self.event_count,
            "ignoreWindow": self.event_window,
            "ignoreUserCount": self.user_count,
            "ignoreUserWindow": self.user_window,
        })
    }

    /// What the activity of a lifted snooze records: Sentry's `SnoozeDetails`.
    pub fn details(&self) -> serde_json::Value {
        serde_json::json!({
            "until": self.until_at,
            "count": self.event_count,
            "window": self.event_window,
            "user_count": self.user_count,
            "user_window": self.user_window,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_is_no_condition_and_a_window_is_a_week_at_most() {
        let none = SnoozeRequest {
            duration: Some(0),
            window: Some(60),
            ..Default::default()
        };
        assert_eq!(none.validated().unwrap(), None);

        let count = SnoozeRequest {
            count: Some(10),
            window: Some(MAX_WINDOW),
            ..Default::default()
        };
        assert_eq!(count.validated().unwrap(), Some(count));

        for bad in [
            SnoozeRequest {
                count: Some(-1),
                ..Default::default()
            },
            SnoozeRequest {
                user_count: Some(1),
                user_window: Some(MAX_WINDOW + 1),
                ..Default::default()
            },
        ] {
            assert!(bad.validated().is_err());
        }
    }
}
