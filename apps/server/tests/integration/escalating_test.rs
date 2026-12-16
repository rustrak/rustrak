//! Archived "until escalating" (GH #170): the issue reopens as `escalating`
//! once the current hour has more events than its forecast allows, as
//! Sentry's escalating issues do (`tasks/post_process.py`,
//! `issues/escalating/`).

use super::digest_test::digest_in_order;
use crate::common::{TestDb, create_test_project, create_test_token};
use actix_web::test;
use chrono::{DateTime, Duration, Utc};
use rustrak::db::DbPool;
use rustrak::models::{
    AlertRuleChannelInput, AlertType, CreateAlertIntegration, CreateAlertRule, Issue, Project,
    ProviderType,
};
use rustrak::services::escalation::EscalationService;
use rustrak::services::{AlertService, IssueService, IssueSocialService};
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

fn event() -> Value {
    json!({ "platform": "rust", "message": "boom", "fingerprint": ["escalating"] })
}

struct Env {
    db: TestDb,
    project: Project,
    token: String,
    dir: TempDir,
}

impl Env {
    async fn new(name: &str) -> Self {
        let db = TestDb::new().await;
        let project = create_test_project(&db.pool, name).await;
        let token = create_test_token(&db.pool).await;
        Self {
            db,
            project,
            token,
            dir: TempDir::new().unwrap(),
        }
    }

    fn pool(&self) -> &DbPool {
        &self.db.pool
    }

    /// `count` events at `at`, in one batch.
    async fn events(&self, at: DateTime<Utc>, count: usize) {
        digest_in_order(
            self.pool(),
            self.dir.path(),
            self.project.id,
            (0..count).map(|_| (at, event())).collect(),
        )
        .await;
    }

    async fn issue(&self) -> Issue {
        let id: Uuid = sqlx::query_scalar("SELECT id FROM issues WHERE project_id = $1")
            .bind(self.project.id)
            .fetch_one(self.pool())
            .await
            .expect("one issue");
        IssueService::get_by_id(self.pool(), id).await.unwrap()
    }

    async fn archive_until_escalating(&self) {
        let issue = self.issue().await;
        let app = crate::common::app(self.pool()).await;
        let req = test::TestRequest::patch()
            .uri(&format!(
                "/api/projects/{}/issues/{}",
                self.project.id, issue.id
            ))
            .insert_header(("Authorization", format!("Bearer {}", self.token)))
            .set_json(json!({ "status": "ignored", "substatus": "archived_until_escalating" }))
            .to_request();
        assert_eq!(test::call_service(&app, req).await.status().as_u16(), 200);
    }

    async fn status(&self) -> (String, Option<String>) {
        let issue = self.issue().await;
        (issue.status, issue.substatus)
    }

    async fn activity(&self, kind: &str) -> Vec<Value> {
        let issue = self.issue().await;
        IssueSocialService::list_activity(self.pool(), issue.id)
            .await
            .unwrap()
            .into_iter()
            .filter(|a| a.activity_type == kind)
            .map(|a| serde_json::from_str(&a.data).unwrap())
            .collect()
    }
}

const ARCHIVED: (&str, Option<&str>) = ("ignored", Some("archived_until_escalating"));

/// The digest counts the UTC hour it runs in: a test that sends the hour's
/// events in two batches waits out the last seconds of one, so both land in
/// the same hour.
async fn same_hour() {
    let left = 3600 - Utc::now().timestamp() % 3600;
    if left < 30 {
        tokio::time::sleep(std::time::Duration::from_secs(left as u64 + 1)).await;
    }
}

/// Two events in its busiest hour of the week before: a forecast of 20 an
/// hour. Twenty this hour keep it archived; the twenty-first escalates it.
#[actix_web::test]
async fn more_events_this_hour_than_the_forecast_escalate_the_issue() {
    let env = Env::new("Escalates").await;
    env.events(Utc::now() - Duration::days(2), 2).await;
    env.archive_until_escalating().await;

    same_hour().await;
    env.events(Utc::now(), 20).await;
    let (status, substatus) = env.status().await;
    assert_eq!((status.as_str(), substatus.as_deref()), ARCHIVED);

    env.events(Utc::now(), 1).await;
    let (status, substatus) = env.status().await;
    assert_eq!(
        (status.as_str(), substatus.as_deref()),
        ("unresolved", Some("escalating"))
    );
    assert_eq!(
        env.activity("set_escalating").await,
        vec![json!({ "forecast": 20 })]
    );
}

/// An issue first seen less than a day ago is left to Sentry's new-issue
/// logic: archived until escalating, no burst reopens it yet.
#[actix_web::test]
async fn an_issue_under_a_day_old_does_not_escalate() {
    let env = Env::new("Young").await;
    env.events(Utc::now() - Duration::hours(2), 1).await;
    env.archive_until_escalating().await;

    env.events(Utc::now(), 50).await;

    let (status, substatus) = env.status().await;
    assert_eq!((status.as_str(), substatus.as_deref()), ARCHIVED);
}

impl Env {
    /// An issue a day old, archived until escalating with a forecast of 20,
    /// at `priority`, locked by a person or not.
    async fn archived_at(name: &str, priority: &str, locked: bool) -> Self {
        let env = Self::new(name).await;
        env.events(Utc::now() - Duration::days(2), 2).await;
        sqlx::query(
            "UPDATE issues SET priority = $1, priority_locked_at = $2 WHERE project_id = $3",
        )
        .bind(priority)
        .bind(locked.then(Utc::now))
        .bind(env.project.id)
        .execute(env.pool())
        .await
        .unwrap();
        env.archive_until_escalating().await;
        env
    }

    async fn escalate(&self) {
        self.events(Utc::now(), 21).await;
        assert_eq!(self.status().await.1.as_deref(), Some("escalating"));
    }
}

/// Sentry's `get_priority_for_escalating_group`: one level up, low to
/// medium and anything else to high.
#[actix_web::test]
async fn escalating_raises_the_priority_one_level() {
    for (from, to) in [("low", "medium"), ("medium", "high"), ("high", "high")] {
        let env = Env::archived_at(&format!("Priority {from}"), from, false).await;
        env.escalate().await;
        assert_eq!(
            env.issue().await.priority.as_deref(),
            Some(to),
            "from {from}"
        );
    }
}

/// A priority a person set is theirs: escalating leaves it.
#[actix_web::test]
async fn escalating_keeps_a_priority_a_person_set() {
    let env = Env::archived_at("Locked", "low", true).await;
    env.escalate().await;
    assert_eq!(env.issue().await.priority.as_deref(), Some("low"));
}

/// The project's alerts so far, by type.
async fn alerts(env: &Env) -> Vec<(String, i64)> {
    sqlx::query_as(
        "SELECT alert_type, COUNT(*) FROM alert_history WHERE project_id = $1 \
         GROUP BY alert_type ORDER BY alert_type",
    )
    .bind(env.project.id)
    .fetch_all(env.pool())
    .await
    .unwrap()
}

/// Sentry's "An issue escalates" fires on the event that escalates it, and
/// that event, no longer muted, fires "The event occurs" too. The archived
/// events before it fire nothing.
#[actix_web::test]
async fn the_event_that_escalates_an_issue_fires_its_alerts() {
    let env = Env::archived_at("Alerts", "medium", false).await;
    let channel = AlertService::create_channel(
        env.pool(),
        &Default::default(),
        CreateAlertIntegration {
            name: "Local-only sink".into(),
            provider_type: ProviderType::Webhook,
            credentials: json!({ "url": "http://127.0.0.1:9/unused" }),
            is_enabled: true,
        },
    )
    .await
    .unwrap();
    for alert_type in [AlertType::Escalating, AlertType::NewEvent] {
        AlertService::create_rule(
            env.pool(),
            env.project.id,
            CreateAlertRule {
                name: alert_type.to_string(),
                alert_types: vec![alert_type],
                conditions: json!({}),
                cooldown_minutes: 0,
                channels: vec![AlertRuleChannelInput {
                    integration_id: channel.id,
                    routing_override: json!({}),
                }],
            },
        )
        .await
        .unwrap();
    }

    same_hour().await;
    env.events(Utc::now(), 20).await;
    assert_eq!(alerts(&env).await, vec![]);

    env.events(Utc::now(), 1).await;
    assert_eq!(
        alerts(&env).await,
        vec![("escalating".into(), 1), ("new_event".into(), 1)]
    );
}

/// Sentry's daily `run_escalating_forecast`: the forecast follows the last
/// week. Five events an hour while archived raise it from 20 to 50, so 21
/// more no longer escalate the issue.
#[actix_web::test]
async fn the_daily_forecast_follows_the_last_week() {
    let env = Env::new("Refresh").await;
    env.events(Utc::now() - Duration::days(2), 2).await;
    env.archive_until_escalating().await;
    env.events(Utc::now() - Duration::days(1), 5).await;

    let refreshed = EscalationService::refresh_forecasts(env.pool(), Utc::now())
        .await
        .unwrap();
    assert_eq!(refreshed, 1);

    env.events(Utc::now(), 21).await;
    let (status, substatus) = env.status().await;
    assert_eq!((status.as_str(), substatus.as_deref()), ARCHIVED);
}

/// The list's Archive acts on several issues at once, with Sentry's bulk
/// `substatus`: archived until escalating, forecast and all.
#[actix_web::test]
async fn a_bulk_archive_until_escalating_escalates_too() {
    let env = Env::new("Bulk").await;
    env.events(Utc::now() - Duration::days(2), 2).await;
    let issue = env.issue().await;
    let app = crate::common::app(env.pool()).await;
    let req = test::TestRequest::put()
        .uri(&format!("/api/projects/{}/issues", env.project.id))
        .insert_header(("Authorization", format!("Bearer {}", env.token)))
        .set_json(json!({
            "ids": [issue.id],
            "status": "ignored",
            "substatus": "archived_until_escalating",
        }))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status().as_u16(), 200);
    let (status, substatus) = env.status().await;
    assert_eq!((status.as_str(), substatus.as_deref()), ARCHIVED);

    env.escalate().await;
}

/// Events dated ahead (a device's clock) are not this hour's: Sentry counts
/// `timestamp < now` only.
#[actix_web::test]
async fn events_dated_ahead_do_not_escalate() {
    let env = Env::archived_at("Ahead", "medium", false).await;
    env.events(Utc::now() + Duration::days(1), 25).await;
    let (status, substatus) = env.status().await;
    assert_eq!((status.as_str(), substatus.as_deref()), ARCHIVED);
    EscalationService::refresh_forecasts(env.pool(), Utc::now())
        .await
        .unwrap();

    env.escalate().await;
}
