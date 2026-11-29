//! What a page's filters narrow a read to: the project overview's
//! environment and release, applied the same way to events, issues and
//! sessions so every panel answers for the same slice.

use crate::db::dialect::{in_list, json_list};

/// Both unset is the whole project.
#[derive(Debug, Default, Clone, Copy)]
pub struct Scope<'a> {
    /// Only what happened in these environments, comma-separated (`a,b`, as
    /// the query bar writes several picks).
    pub environment: Option<&'a str>,
    /// Only what happened in these releases, comma-separated.
    pub release: Option<&'a str>,
}

impl<'a> Scope<'a> {
    pub fn environment(environment: Option<&'a str>) -> Self {
        Self {
            environment,
            release: None,
        }
    }

    /// The environments as the JSON list [`in_list`] binds; `None` for all.
    pub(crate) fn environments(&self) -> Option<String> {
        json_list(self.environment)
    }

    /// The releases as the JSON list [`in_list`] binds; `None` for all.
    pub(crate) fn releases(&self) -> Option<String> {
        json_list(self.release)
    }
}

/// `($2 IS NULL OR environment IN $2) AND ($3 ... release ...)`: the scope as
/// most reads bind it, environments as `$2` and releases as `$3`.
pub(crate) fn scope_clause(env_param: usize, release_param: usize) -> String {
    format!(
        "(${env_param} IS NULL OR {}) AND (${release_param} IS NULL OR {})",
        in_list("environment", env_param),
        in_list("release", release_param)
    )
}

/// Bucket width for a window, in hours: about 24 to 60 buckets for any of
/// the dashboard's windows.
pub(crate) fn bucket_hours(period_hours: i64) -> i64 {
    match period_hours {
        ..=24 => 1,
        25..=168 => 3,
        169..=336 => 6,
        337..=720 => 12,
        _ => 24,
    }
}
