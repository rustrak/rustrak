//! The data of Rustrak's events, version 1, as `#[on_event]` handlers read
//! it with `Json<T>`. Fields are added in the same version, never removed or
//! changed; a value Rustrak adds to a set arrives as a string this SDK does
//! not know (a `level`, a `reason`) or as `Unknown` (a status, a priority),
//! so handle the ones you know and let the rest through.
//!
//! ```ignore
//! use rustrak_plugin::events::IssueEvent;
//!
//! #[on_event("issue.unresolved")]
//! fn count_regression(ctx: &Ctx, event: Json<IssueEvent>) -> Result<()> {
//!     let release = event.0.event.release.unwrap_or_default();
//!     ctx.db().execute(
//!         "INSERT OR IGNORE INTO regressions (event_id, issue, release) VALUES (?1, ?2, ?3)",
//!         params![ctx.event_id(), event.0.issue.short_id, release],
//!     )?;
//!     Ok(())
//! }
//! ```

use serde::{Deserialize, Serialize};

/// The project an event happened in.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: i64,
    pub slug: String,
    pub name: String,
}

/// `issue.created` (a new issue, a user feedback included:
/// `issue_category` is `"feedback"`) and `issue.unresolved` (a resolved
/// issue seen again: `substatus` is `"regressed"`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IssueEvent {
    pub project: Project,
    pub issue: Issue,
    /// The event that caused it.
    pub event: IssueEventSource,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Issue {
    pub id: String,
    pub short_id: String,
    pub title: String,
    pub value: String,
    pub culprit: String,
    pub level: Option<String>,
    pub platform: Option<String>,
    pub status: IssueStatus,
    pub substatus: Option<Substatus>,
    pub priority: Option<Priority>,
    pub issue_type: String,
    pub issue_category: String,
    /// RFC 3339.
    pub first_seen: String,
    /// RFC 3339.
    pub last_seen: String,
    pub event_count: i64,
    pub first_release: String,
    pub last_release: String,
    pub assigned_to: Option<i64>,
    pub assignee_type: Option<String>,
    /// The issue in the dashboard; `None` when Rustrak has no public address.
    pub url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueStatus {
    Unresolved,
    Resolved,
    Ignored,
    /// One this SDK does not know yet.
    #[serde(other)]
    Unknown,
}

/// Why an issue is in its status, as Sentry names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Substatus {
    Ongoing,
    Escalating,
    Regressed,
    New,
    ArchivedUntilEscalating,
    ArchivedUntilConditionMet,
    ArchivedForever,
    /// One this SDK does not know yet.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Low,
    Medium,
    High,
    /// One this SDK does not know yet.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IssueEventSource {
    /// The Sentry event id, 32 hex digits.
    pub id: String,
    pub level: Option<String>,
    pub environment: Option<String>,
    pub release: Option<String>,
}

/// `release.created`: a release Rustrak did not have.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseEvent {
    pub project: Project,
    pub release: Release,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Release {
    pub id: i64,
    pub version: String,
    #[serde(rename = "ref")]
    pub reference: Option<String>,
    pub url: Option<String>,
    /// RFC 3339.
    pub date_created: String,
    /// RFC 3339.
    pub date_released: Option<String>,
}

/// `monitor.failed`: a cron monitor's check-in failed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorEvent {
    pub project: Project,
    pub monitor: Monitor,
    pub check_in_id: String,
    pub environment: String,
    /// `"missed"`, `"timeout"` or `"error"`.
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Monitor {
    pub slug: String,
    pub name: String,
}
