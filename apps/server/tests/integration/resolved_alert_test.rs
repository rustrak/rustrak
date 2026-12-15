//! `resolved` alert rules, Sentry's "An issue is resolved"
//! (`issue_resolved_trigger`): fired for a resolution whoever made it.

use super::digest_test::digest_in_order;
use crate::common::{TestDb, create_test_project};
use chrono::{Duration, Utc};
use rustrak::models::issue::StatusChange;
use rustrak::models::{
    AlertRuleChannelInput, AlertType, CreateAlertIntegration, CreateAlertRule, Project,
    ProviderType,
};
use rustrak::services::{AlertService, IssueService};
use serde_json::{Value, json};
use uuid::Uuid;

const RESOLVE: StatusChange<'static> = StatusChange::Set("resolved", None);
const REOPEN: StatusChange<'static> = StatusChange::Set("unresolved", None);

struct Env {
    db: TestDb,
    project: Project,
    dir: tempfile::TempDir,
}

impl Env {
    /// A project with one `resolved` rule, filtered by `conditions`.
    async fn new(conditions: Value) -> Self {
        let db = TestDb::new().await;
        let project = create_test_project(&db.pool, "Resolved alerts").await;
        let channel = AlertService::create_channel(
            &db.pool,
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
        AlertService::create_rule(
            &db.pool,
            project.id,
            CreateAlertRule {
                name: "resolved".into(),
                alert_types: vec![AlertType::Resolved],
                conditions,
                cooldown_minutes: 0,
                channels: vec![AlertRuleChannelInput {
                    integration_id: channel.id,
                    routing_override: json!({}),
                }],
            },
        )
        .await
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        Self { db, project, dir }
    }

    /// An event of the issue `name`, seen in `environment`.
    async fn issue(&self, name: &str, environment: &str) -> Uuid {
        let event = json!({
            "platform": "rust", "message": name, "fingerprint": [name],
            "environment": environment,
        });
        digest_in_order(
            &self.db.pool,
            self.dir.path(),
            self.project.id,
            vec![(Utc::now(), event)],
        )
        .await;
        sqlx::query_scalar("SELECT id FROM issues WHERE project_id = $1 AND calculated_value = $2")
            .bind(self.project.id)
            .bind(name)
            .fetch_one(&self.db.pool)
            .await
            .unwrap()
    }

    async fn change(&self, issue: Uuid, change: StatusChange<'_>) {
        IssueService::change_status(&self.db.pool, issue, change, None)
            .await
            .unwrap();
    }

    /// The issues alerted about so far, once the queue is worked off.
    async fn alerted(&self) -> Vec<Uuid> {
        AlertService::fire_resolved(&self.db.pool, "http://dashboard", &Default::default())
            .await
            .unwrap();
        sqlx::query_scalar("SELECT issue_id FROM alert_history WHERE project_id = $1 ORDER BY id")
            .bind(self.project.id)
            .fetch_all(&self.db.pool)
            .await
            .unwrap()
    }
}

#[actix_web::test]
async fn resolving_by_hand_in_bulk_or_by_age_fires_the_rule() {
    let env = Env::new(json!({})).await;
    let by_hand = env.issue("by hand", "production").await;
    let in_bulk = env.issue("in bulk", "production").await;
    let by_age = env.issue("by age", "production").await;
    assert!(env.alerted().await.is_empty());

    env.change(by_hand, RESOLVE).await;
    assert_eq!(env.alerted().await, [by_hand]);

    IssueService::bulk_update(
        &env.db.pool,
        env.project.id,
        &[by_hand, in_bulk],
        Some(RESOLVE),
        None,
        None,
    )
    .await
    .unwrap();
    // The one already resolved is not resolved again.
    assert_eq!(env.alerted().await, [by_hand, in_bulk]);

    sqlx::query("UPDATE projects SET resolve_age = 1 WHERE id = $1")
        .bind(env.project.id)
        .execute(&env.db.pool)
        .await
        .unwrap();
    IssueService::resolve_by_age(&env.db.pool, Utc::now() + Duration::hours(2), 100)
        .await
        .unwrap();
    assert_eq!(env.alerted().await, [by_hand, in_bulk, by_age]);
}

/// Sentry reads the group's status when it evaluates the trigger.
#[actix_web::test]
async fn an_issue_reopened_before_the_alert_fires_nothing() {
    let env = Env::new(json!({})).await;
    let issue = env.issue("flaps", "production").await;
    env.change(issue, RESOLVE).await;
    env.change(issue, REOPEN).await;
    assert!(env.alerted().await.is_empty());

    env.change(issue, RESOLVE).await;
    assert_eq!(env.alerted().await, [issue]);
}

/// Sentry's `_get_environment_by_group`: a resolution has no environment of
/// its own, so it takes the issue's when there is exactly one.
#[actix_web::test]
async fn an_environment_filter_needs_the_issue_to_be_in_that_one_only() {
    let env = Env::new(json!({ "environments": ["production"] })).await;
    let production = env.issue("production", "production").await;
    let staging = env.issue("staging", "staging").await;
    let both = env.issue("both", "production").await;
    assert_eq!(env.issue("both", "staging").await, both);

    for issue in [production, staging, both] {
        env.change(issue, RESOLVE).await;
    }
    assert_eq!(env.alerted().await, [production]);
}
