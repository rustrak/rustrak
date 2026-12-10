//! Rustrak's issues, read and changed with `ctx.issues()`, through the same
//! code as Rustrak's API: a change records its activity and reaches the
//! linked GitHub issues as one made in the dashboard does.
//!
//! Only in the projects the plugin is active in, and only with the
//! permissions `rustrak.config.ts` declares (`core: { issues: ['read',
//! 'update'] }`). On a route, only what the person calling it may do too.
//! Refused, a call answers `Error::NotFound` (no such issue, or a project
//! the plugin is not active in), `Error::Forbidden` (a permission missing)
//! or `Error::BadRequest` (refused as the API refuses it, and why).
//!
//! The types are WIT's (`rustrak:plugin@0.1.3`): a version of Rustrak that
//! adds a field or a value does it in a new version, and this one keeps
//! answering these.
//!
//! ```ignore
//! use rustrak_plugin::events::IssueEvent;
//!
//! #[on_event("issue.created")]
//! fn triage(ctx: &Ctx, event: Json<IssueEvent>) -> Result<()> {
//!     let issue = event.0.issue;
//!     if issue.culprit.starts_with("vendor/") {
//!         ctx.issues().ignore(&issue.id)?;
//!         ctx.issues().comment(&issue.id, "Ignored: it comes from vendored code.")?;
//!     }
//!     Ok(())
//! }
//! ```

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::__private::bindings::rustrak::plugin::{core_types as wt, issues as wit};
pub use crate::events::{Issue, IssueStatus, Priority, Substatus};
use crate::http::Error;

/// `ctx.issues()`.
pub struct Issues;

/// A status [`Issues::update`] sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusChange {
    Unresolved,
    Resolved,
    /// Resolved in the release that ships next; plainly resolved while the
    /// project has no release.
    ResolvedInNextRelease,
    Ignored(IgnoreUntil),
}

/// What an ignored issue waits for before it opens again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IgnoreUntil {
    /// Someone opens it.
    Forever,
    /// It gets more events than it used to.
    Escalating,
}

/// What [`Issues::update`] changes; a field left `None` stays as it is.
#[derive(Debug, Clone, Default)]
pub struct Changes {
    pub status: Option<StatusChange>,
    pub priority: Option<Priority>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueFilter {
    /// Neither resolved nor ignored.
    Open,
    Resolved,
    /// Ignored.
    Muted,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueSort {
    LastSeen,
    FirstSeen,
    EventCount,
    Priority,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueCategory {
    Error,
    Feedback,
    Performance,
}

/// Which issues [`Issues::list`] answers, as the issues API filters them:
/// a field left as it is by `Default` is the API's default.
#[derive(Debug, Clone, Default)]
pub struct IssueQuery {
    /// Default open.
    pub filter: Option<IssueFilter>,
    /// Default last seen, newest first.
    pub sort: Option<IssueSort>,
    /// Oldest or smallest first.
    pub ascending: bool,
    /// Default error.
    pub category: Option<IssueCategory>,
    /// Text in its type, value, transaction or culprit.
    pub text: Option<String>,
    /// Seen in one of these environments; empty is any.
    pub environments: Vec<String>,
    /// With an event in one of these releases; empty is any.
    pub releases: Vec<String>,
    /// One of these levels (`fatal`, `error`...); empty is any.
    pub levels: Vec<String>,
    /// One of these priorities; empty is any.
    pub priorities: Vec<Priority>,
    /// From 1; default 1.
    pub page: Option<u32>,
    /// 1 to 100; default 20.
    pub per_page: Option<u32>,
}

/// One page of a project's issues.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IssuePage {
    pub items: Vec<Issue>,
    pub total_count: i64,
    pub page: i64,
    pub per_page: i64,
    pub total_pages: i64,
}

/// An issue's event.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    /// The Sentry event id, 32 hex digits.
    pub id: String,
    /// RFC 3339.
    pub timestamp: String,
    pub level: String,
    pub platform: String,
    pub environment: Option<String>,
    pub release: Option<String>,
    /// Its message, for a message event.
    pub message: Option<String>,
    /// Its outermost exception, for an error.
    pub exception: Option<Exception>,
    /// As text, whatever the SDK sent.
    pub tags: BTreeMap<String, String>,
    pub user: Option<EventUser>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Exception {
    /// Its type: `TypeError`, say.
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub value: Option<String>,
}

/// The user an SDK reported.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventUser {
    pub id: Option<String>,
    pub email: Option<String>,
    pub username: Option<String>,
    pub ip_address: Option<String>,
}

pub(crate) fn error(e: wt::CoreError) -> Error {
    match e {
        wt::CoreError::NotFound => Error::NotFound,
        wt::CoreError::Forbidden => Error::Forbidden,
        wt::CoreError::Invalid(m) => Error::BadRequest(m),
        wt::CoreError::Other(m) => Error::Internal(m),
    }
}

fn unknown(what: &str) -> Error {
    Error::BadRequest(format!("{what} is not one this version of Rustrak knows"))
}

fn priority_in(p: Priority) -> Result<wt::Priority, Error> {
    Ok(match p {
        Priority::Low => wt::Priority::Low,
        Priority::Medium => wt::Priority::Medium,
        Priority::High => wt::Priority::High,
        Priority::Unknown => return Err(unknown("the priority")),
    })
}

fn priority_out(p: wt::Priority) -> Priority {
    match p {
        wt::Priority::Low => Priority::Low,
        wt::Priority::Medium => Priority::Medium,
        wt::Priority::High => Priority::High,
    }
}

impl From<wt::Issue> for Issue {
    fn from(i: wt::Issue) -> Self {
        Issue {
            id: i.id,
            short_id: i.short_id,
            title: i.title,
            value: i.value,
            culprit: i.culprit,
            level: i.level,
            platform: i.platform,
            status: match i.status {
                wt::IssueStatus::Unresolved => IssueStatus::Unresolved,
                wt::IssueStatus::Resolved => IssueStatus::Resolved,
                wt::IssueStatus::Ignored => IssueStatus::Ignored,
            },
            substatus: i.substatus.map(|s| match s {
                wt::IssueSubstatus::Ongoing => Substatus::Ongoing,
                wt::IssueSubstatus::Escalating => Substatus::Escalating,
                wt::IssueSubstatus::Regressed => Substatus::Regressed,
                wt::IssueSubstatus::New => Substatus::New,
                wt::IssueSubstatus::ArchivedUntilEscalating => Substatus::ArchivedUntilEscalating,
                wt::IssueSubstatus::ArchivedUntilConditionMet => {
                    Substatus::ArchivedUntilConditionMet
                }
                wt::IssueSubstatus::ArchivedForever => Substatus::ArchivedForever,
            }),
            priority: i.priority.map(priority_out),
            issue_type: i.issue_type,
            issue_category: i.issue_category,
            first_seen: i.first_seen,
            last_seen: i.last_seen,
            event_count: i.event_count,
            first_release: i.first_release,
            last_release: i.last_release,
            assigned_to: i.assigned_to,
            assignee_type: i.assignee_type,
            url: i.url,
        }
    }
}

impl From<wit::Event> for Event {
    fn from(e: wit::Event) -> Self {
        Event {
            id: e.id,
            timestamp: e.timestamp,
            level: e.level,
            platform: e.platform,
            environment: e.environment,
            release: e.release,
            message: e.message,
            exception: e.exception.map(|x| Exception {
                kind: x.kind,
                value: x.value,
            }),
            tags: e.tags.into_iter().collect(),
            user: e.user.map(|u| EventUser {
                id: u.id,
                email: u.email,
                username: u.username,
                ip_address: u.ip_address,
            }),
        }
    }
}

impl IssueQuery {
    fn to_wit(&self) -> Result<wit::IssueQuery, Error> {
        Ok(wit::IssueQuery {
            filter: self.filter.map(|f| match f {
                IssueFilter::Open => wit::IssueFilter::Open,
                IssueFilter::Resolved => wit::IssueFilter::Resolved,
                IssueFilter::Muted => wit::IssueFilter::Muted,
                IssueFilter::All => wit::IssueFilter::All,
            }),
            sort: self.sort.map(|s| match s {
                IssueSort::LastSeen => wit::IssueSort::LastSeen,
                IssueSort::FirstSeen => wit::IssueSort::FirstSeen,
                IssueSort::EventCount => wit::IssueSort::EventCount,
                IssueSort::Priority => wit::IssueSort::Priority,
            }),
            ascending: self.ascending,
            category: self.category.map(|c| match c {
                IssueCategory::Error => wit::IssueCategory::Error,
                IssueCategory::Feedback => wit::IssueCategory::Feedback,
                IssueCategory::Performance => wit::IssueCategory::Performance,
            }),
            text: self.text.clone(),
            environments: self.environments.clone(),
            releases: self.releases.clone(),
            levels: self.levels.clone(),
            priorities: self
                .priorities
                .iter()
                .map(|p| priority_in(*p))
                .collect::<Result<_, _>>()?,
            page: self.page,
            per_page: self.per_page,
        })
    }
}

impl Issues {
    /// The issue `id`. Needs `issues: ['read']`.
    pub fn get(&self, id: &str) -> Result<Issue, Error> {
        Ok(wit::get(id).map_err(error)?.into())
    }

    /// Its most recent event; `None` when its events were all deleted.
    /// Needs `issues: ['read']`.
    pub fn latest_event(&self, id: &str) -> Result<Option<Event>, Error> {
        Ok(wit::latest_event(id).map_err(error)?.map(Into::into))
    }

    /// One page of a project's issues. Needs `issues: ['read']`.
    pub fn list(&self, project_id: i64, query: &IssueQuery) -> Result<IssuePage, Error> {
        let page = wit::list(project_id, &query.to_wit()?).map_err(error)?;
        Ok(IssuePage {
            items: page.items.into_iter().map(Into::into).collect(),
            total_count: page.total_count,
            page: page.page,
            per_page: page.per_page,
            total_pages: page.total_pages,
        })
    }

    /// Changes its status or priority: the issue as it is after. Needs
    /// `issues: ['update']`, like the rest of the changes.
    pub fn update(&self, id: &str, changes: Changes) -> Result<Issue, Error> {
        let changes = wit::Changes {
            status: changes.status.map(|s| match s {
                StatusChange::Unresolved => wit::StatusChange::Unresolved,
                StatusChange::Resolved => wit::StatusChange::Resolved,
                StatusChange::ResolvedInNextRelease => wit::StatusChange::ResolvedInNextRelease,
                StatusChange::Ignored(until) => wit::StatusChange::Ignored(match until {
                    IgnoreUntil::Forever => wit::IgnoreUntil::Forever,
                    IgnoreUntil::Escalating => wit::IgnoreUntil::Escalating,
                }),
            }),
            priority: changes.priority.map(priority_in).transpose()?,
        };
        Ok(wit::update(id, changes).map_err(error)?.into())
    }

    /// Resolves it.
    pub fn resolve(&self, id: &str) -> Result<Issue, Error> {
        self.set_status(id, StatusChange::Resolved)
    }

    /// Ignores it until someone opens it again.
    pub fn ignore(&self, id: &str) -> Result<Issue, Error> {
        self.set_status(id, StatusChange::Ignored(IgnoreUntil::Forever))
    }

    /// Opens it again.
    pub fn reopen(&self, id: &str) -> Result<Issue, Error> {
        self.set_status(id, StatusChange::Unresolved)
    }

    pub fn set_priority(&self, id: &str, priority: Priority) -> Result<Issue, Error> {
        self.update(
            id,
            Changes {
                priority: Some(priority),
                ..Changes::default()
            },
        )
    }

    fn set_status(&self, id: &str, status: StatusChange) -> Result<Issue, Error> {
        self.update(
            id,
            Changes {
                status: Some(status),
                ..Changes::default()
            },
        )
    }

    /// Assigns it to the Rustrak user with `email`, who must see its project.
    pub fn assign(&self, id: &str, email: &str) -> Result<Issue, Error> {
        Ok(wit::assign(id, Some(email)).map_err(error)?.into())
    }

    /// Assigns it to nobody.
    pub fn unassign(&self, id: &str) -> Result<Issue, Error> {
        Ok(wit::assign(id, None).map_err(error)?.into())
    }

    /// Adds a comment to its activity.
    pub fn comment(&self, id: &str, text: &str) -> Result<(), Error> {
        wit::comment(id, text).map_err(error)
    }
}
