//! Rustrak's events, for the plugins that subscribe to them (`#[on_event]`).
//!
//! The change that causes one queues it, in its own transaction or before
//! the file it came from is deleted, as a row of `plugin_deliveries` per
//! plugin active in its project. `UNIQUE (plugin_id, event_id)` makes a
//! replay queue nothing twice. The host delivers the rows later, in batches,
//! off the digest ([`super::host::PluginHost::deliver_events`]).
//!
//! The data of each kind is a public contract, documented for plugin
//! authors and pinned by tests: a field is added in the same version, never
//! removed or changed.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::db::Db;
use crate::error::AppResult;
use crate::models::monitor::{FailureReason, MonitorFailure};
use crate::models::{Issue, Release};

pub const ISSUE_CREATED: &str = "issue.created";
pub const ISSUE_UNRESOLVED: &str = "issue.unresolved";
pub const RELEASE_CREATED: &str = "release.created";
pub const MONITOR_FAILED: &str = "monitor.failed";

/// Each kind and the version of its data this Rustrak sends.
const KINDS: &[(&str, u32)] = &[
    (ISSUE_CREATED, 1),
    (ISSUE_UNRESOLVED, 1),
    (RELEASE_CREATED, 1),
    (MONITOR_FAILED, 1),
];

/// Whether this Rustrak sends `kind` with data in `version`.
pub fn supports(kind: &str, version: u32) -> bool {
    KINDS.contains(&(kind, version))
}

/// Events one plugin may have waiting at once. Past it, a new one is
/// dropped and logged: a plugin that cannot keep up never fills Rustrak's
/// database.
const MAX_PENDING: i64 = 10_000;

/// A plugin active somewhere, subscribed to a kind.
#[derive(Debug)]
pub(super) struct Subscriber {
    pub plugin: Arc<str>,
    pub all_projects: bool,
    pub projects: HashSet<i32>,
}

impl Subscriber {
    fn active_in(&self, project: i32) -> bool {
        self.all_projects || self.projects.contains(&project)
    }
}

/// Who subscribes to which kind, by kind.
pub(super) type Index = HashMap<String, Vec<Subscriber>>;

/// Where events are published. The host rebuilds its index whenever a
/// plugin is installed, removed or moved between projects; every event
/// reads it, so one that nothing subscribes to costs a lookup in memory.
#[derive(Clone, Default)]
pub struct PluginEvents(Arc<Inner>);

#[derive(Default)]
struct Inner {
    index: RwLock<Index>,
    /// The dashboard's public address, for the links in the data.
    dashboard_url: Option<String>,
    /// Woken when an event is queued, so the host delivers it without
    /// waiting for its next poll.
    queued: tokio::sync::Notify,
}

/// One event, before its project is added to its data.
pub struct Event {
    pub id: String,
    pub occurred_at: DateTime<Utc>,
    pub data: Value,
}

impl PluginEvents {
    pub fn new(dashboard_url: Option<String>) -> Self {
        Self(Arc::new(Inner {
            dashboard_url,
            ..Inner::default()
        }))
    }

    pub(super) fn replace(&self, index: Index) {
        *self.0.index.write().unwrap_or_else(|e| e.into_inner()) = index;
    }

    /// Whether any plugin takes `kind` in `project`.
    pub fn has_subscribers(&self, kind: &str, project: i32) -> bool {
        !self.subscribers(kind, project).is_empty()
    }

    /// The plugins `kind` goes to in `project`.
    fn subscribers(&self, kind: &str, project: i32) -> Vec<Arc<str>> {
        let index = self.0.index.read().unwrap_or_else(|e| e.into_inner());
        index.get(kind).map_or_else(Vec::new, |subs| {
            subs.iter()
                .filter(|s| s.active_in(project))
                .map(|s| s.plugin.clone())
                .collect()
        })
    }

    /// Returns once an event is queued, or after `max`.
    pub(super) async fn wait(&self, max: std::time::Duration) {
        let _ = tokio::time::timeout(max, self.0.queued.notified()).await;
    }

    /// Queues `kind` in `project` for each plugin active there that takes
    /// it, on `conn` (a transaction's, to queue it with the change that
    /// caused it). `event` is built only then.
    pub async fn publish(
        &self,
        conn: &mut <Db as sqlx::Database>::Connection,
        kind: &'static str,
        project: i32,
        event: impl FnOnce() -> Event,
    ) -> AppResult<()> {
        let plugins = self.subscribers(kind, project);
        if plugins.is_empty() {
            return Ok(());
        }
        let version = KINDS
            .iter()
            .find(|(k, _)| *k == kind)
            .map_or(1, |(_, v)| *v);
        let Event {
            id,
            occurred_at,
            mut data,
        } = event();
        let (slug, name): (String, String) =
            sqlx::query_as("SELECT slug, name FROM projects WHERE id = $1")
                .bind(project)
                .fetch_one(&mut *conn)
                .await?;
        if let Value::Object(fields) = &mut data {
            fields.insert(
                "project".into(),
                serde_json::json!({ "id": project, "slug": slug, "name": name }),
            );
        }
        let data = data.to_string();
        let now = Utc::now().timestamp();
        for plugin in plugins {
            let queued = sqlx::query(
                "INSERT INTO plugin_deliveries \
                 (plugin_id, event_id, kind, version, project_id, occurred_at, data, run_at) \
                 SELECT $1, $2, $3, $4, $5, $6, $7, $8 \
                 WHERE (SELECT count(*) FROM plugin_deliveries \
                        WHERE plugin_id = $1 AND done_at IS NULL) < $9 \
                 AND EXISTS (SELECT 1 FROM plugins WHERE id = $1 AND state = 'enabled') \
                 ON CONFLICT (plugin_id, event_id) DO NOTHING",
            )
            .bind(&*plugin)
            .bind(&id)
            .bind(kind)
            .bind(version as i32)
            .bind(project)
            .bind(occurred_at.timestamp())
            .bind(&data)
            .bind(now)
            .bind(MAX_PENDING)
            .execute(&mut *conn)
            .await?;
            if queued.rows_affected() == 0 {
                // Queued before, or uninstalled since the index was read.
                let known: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM plugin_deliveries \
                     WHERE plugin_id = $1 AND event_id = $2) \
                     OR NOT EXISTS (SELECT 1 FROM plugins WHERE id = $1 AND state = 'enabled')",
                )
                .bind(&*plugin)
                .bind(&id)
                .fetch_one(&mut *conn)
                .await?;
                if !known {
                    log::warn!(target: "rustrak::plugin", "[{plugin}] {MAX_PENDING} events waiting: {id} dropped");
                }
            }
        }
        self.0.queued.notify_one();
        Ok(())
    }

    /// `issue.created` or `issue.unresolved`: the issue, and the event that
    /// caused it.
    pub fn issue(
        &self,
        issue: &Issue,
        project_slug: &str,
        kind: &str,
        event: IssueEventFacts<'_>,
    ) -> Event {
        let r = issue.to_response(project_slug);
        let url = self.0.dashboard_url.as_deref().map(|base| {
            crate::services::AlertService::build_issue_url(base, issue.project_id, issue.id)
        });
        let event_id = event.id.simple().to_string();
        Event {
            // An event id is unique within its project only.
            id: format!("{kind}:{}:{event_id}", issue.project_id),
            occurred_at: issue.last_seen,
            data: serde_json::to_value(IssueData {
                issue: IssueFields {
                    id: r.id,
                    short_id: r.short_id,
                    title: r.title,
                    value: r.value,
                    culprit: r.culprit,
                    level: r.level,
                    platform: r.platform,
                    status: r.status,
                    substatus: r.substatus,
                    priority: r.priority,
                    issue_type: r.issue_type,
                    issue_category: r.issue_category,
                    first_seen: r.first_seen,
                    last_seen: r.last_seen,
                    event_count: r.event_count,
                    first_release: r.first_release,
                    last_release: r.last_release,
                    assigned_to: r.assigned_to,
                    assignee_type: r.assignee_type,
                    url,
                },
                event: EventFields {
                    id: event_id,
                    level: event.level,
                    environment: event.environment,
                    release: event.release.filter(|r| !r.is_empty()),
                },
            })
            .expect("plain data serializes"),
        }
    }

    /// `release.created`.
    pub fn release(&self, release: &Release) -> Event {
        Event {
            id: format!("{RELEASE_CREATED}:{}", release.id),
            occurred_at: release.date_created,
            data: serde_json::json!({
                "release": {
                    "id": release.id,
                    "version": release.version,
                    "ref": release.reference,
                    "url": release.url,
                    "date_created": release.date_created,
                    "date_released": release.date_released,
                }
            }),
        }
    }

    /// `monitor.failed`.
    pub fn monitor_failed(&self, failure: &MonitorFailure) -> Event {
        let reason = match failure.reason {
            FailureReason::Missed => "missed",
            FailureReason::Timeout => "timeout",
            FailureReason::Error => "error",
        };
        Event {
            // A check-in id is unique within its monitor only.
            id: format!(
                "{MONITOR_FAILED}:{}:{}:{reason}",
                failure.monitor_environment_id, failure.check_in_id
            ),
            occurred_at: failure.occurred_at,
            data: serde_json::json!({
                "monitor": { "slug": failure.monitor_slug, "name": failure.monitor_name },
                "check_in_id": failure.check_in_id,
                "environment": failure.environment,
                "reason": reason,
            }),
        }
    }
}

/// What the digest knows of the event behind an issue event.
pub struct IssueEventFacts<'a> {
    pub id: Uuid,
    pub level: Option<&'a str>,
    pub environment: Option<&'a str>,
    pub release: Option<&'a str>,
}

#[derive(Serialize)]
struct IssueData<'a> {
    issue: IssueFields,
    event: EventFields<'a>,
}

#[derive(Serialize)]
struct IssueFields {
    id: Uuid,
    short_id: String,
    title: String,
    value: String,
    culprit: String,
    level: Option<String>,
    platform: Option<String>,
    status: String,
    substatus: Option<String>,
    priority: Option<String>,
    issue_type: String,
    issue_category: String,
    first_seen: DateTime<Utc>,
    last_seen: DateTime<Utc>,
    event_count: i32,
    first_release: String,
    last_release: String,
    assigned_to: Option<i32>,
    assignee_type: Option<String>,
    url: Option<String>,
}

#[derive(Serialize)]
struct EventFields<'a> {
    id: String,
    level: Option<&'a str>,
    environment: Option<&'a str>,
    release: Option<&'a str>,
}
