//! One rule, several triggers: Sentry's workflow fires when any of its
//! "when" conditions is met, once per event however many are.

use super::digest_test::digest_in_order;
use crate::common::{TestDb, create_test_project, create_test_token};
use actix_web::test;
use chrono::Utc;
use rustrak::models::issue::StatusChange;
use rustrak::models::{CreateAlertIntegration, Project, ProviderType};
use rustrak::services::{AlertService, IssueService};
use serde_json::{Value, json};

struct Env {
    db: TestDb,
    project: Project,
    token: String,
    dir: tempfile::TempDir,
}

impl Env {
    async fn new() -> Self {
        let db = TestDb::new().await;
        let project = create_test_project(&db.pool, "Triggers").await;
        let token = create_test_token(&db.pool).await;
        let dir = tempfile::tempdir().unwrap();
        Self {
            db,
            project,
            token,
            dir,
        }
    }

    /// Sends `body` to the rules endpoint: a POST, or a PATCH of `rule`.
    async fn save(&self, rule: Option<i64>, body: Value) -> (u16, Value) {
        let app = crate::common::app(&self.db.pool).await;
        let rules = format!("/api/projects/{}/alert-rules", self.project.id);
        let req = match rule {
            Some(id) => test::TestRequest::patch().uri(&format!("{rules}/{id}")),
            None => test::TestRequest::post().uri(&rules),
        }
        .insert_header(("Authorization", format!("Bearer {}", self.token)))
        .set_json(body)
        .to_request();
        let res = test::call_service(&app, req).await;
        let status = res.status().as_u16();
        // A body the JSON extractor refuses is answered in plain text.
        let body = test::read_body(res).await;
        (status, serde_json::from_slice(&body).unwrap_or_default())
    }

    async fn channel(&self) -> i32 {
        AlertService::create_channel(
            &self.db.pool,
            &Default::default(),
            CreateAlertIntegration {
                name: "Local-only sink".into(),
                provider_type: ProviderType::Webhook,
                credentials: json!({ "url": "http://127.0.0.1:9/unused" }),
                is_enabled: true,
            },
        )
        .await
        .unwrap()
        .id
    }

    async fn event(&self) {
        let event = json!({ "platform": "rust", "message": "boom", "fingerprint": ["one"] });
        digest_in_order(
            &self.db.pool,
            self.dir.path(),
            self.project.id,
            vec![(Utc::now(), event)],
        )
        .await;
    }

    async fn resolve(&self) {
        let issue = sqlx::query_scalar("SELECT id FROM issues WHERE project_id = $1")
            .bind(self.project.id)
            .fetch_one(&self.db.pool)
            .await
            .unwrap();
        let change = StatusChange::Set("resolved", None);
        IssueService::change_status(&self.db.pool, issue, change, None)
            .await
            .unwrap();
        AlertService::fire_resolved(&self.db.pool, "http://dashboard", &Default::default())
            .await
            .unwrap();
    }

    /// The trigger each alert went out for, oldest first.
    async fn alerts(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT alert_type FROM alert_history WHERE project_id = $1 ORDER BY id")
            .bind(self.project.id)
            .fetch_all(&self.db.pool)
            .await
            .unwrap()
    }
}

#[actix_web::test]
async fn one_rule_follows_an_issue_through_all_its_triggers() {
    let env = Env::new().await;
    let channel = env.channel().await;
    let (status, rule) = env
        .save(
            None,
            json!({
                "name": "All of it",
                "alert_types": ["new_issue", "regression", "resolved"],
                "channels": [{ "integration_id": channel }],
            }),
        )
        .await;
    assert_eq!(status, 201, "{rule}");

    env.event().await;
    env.event().await;
    env.resolve().await;
    env.event().await;
    assert_eq!(env.alerts().await, ["new_issue", "resolved", "regression"]);
}

/// An issue's first event is a new issue and an event too.
#[actix_web::test]
async fn an_event_that_meets_two_triggers_alerts_once() {
    let env = Env::new().await;
    let channel = env.channel().await;
    env.save(
        None,
        json!({
            "name": "Both",
            "alert_types": ["new_event", "new_issue"],
            "channels": [{ "integration_id": channel }],
        }),
    )
    .await;

    env.event().await;
    assert_eq!(env.alerts().await, ["new_issue"]);
    env.event().await;
    assert_eq!(env.alerts().await, ["new_issue", "new_event"]);
}

#[actix_web::test]
async fn triggers_are_saved_once_each_and_never_none() {
    let env = Env::new().await;
    let (status, rule) = env
        .save(
            None,
            json!({ "name": "r", "alert_types": ["resolved", "new_issue", "resolved"] }),
        )
        .await;
    assert_eq!(status, 201, "{rule}");
    assert_eq!(rule["alert_types"], json!(["resolved", "new_issue"]));
    let id = rule["id"].as_i64();

    for none in [
        json!({ "name": "r", "alert_types": [] }),
        json!({ "name": "r" }),
    ] {
        assert_eq!(env.save(None, none).await.0, 400);
    }
    assert_eq!(env.save(id, json!({ "alert_types": [] })).await.0, 400);

    // Left out, they stay; given, they are replaced.
    let (_, rule) = env.save(id, json!({ "name": "renamed" })).await;
    assert_eq!(rule["alert_types"], json!(["resolved", "new_issue"]));
    for key in ["alert_types", "alert_type"] {
        let (status, rule) = env.save(id, json!({ "name": key, key: null })).await;
        assert_eq!(status, 200, "a null {key} is left out");
        assert_eq!(rule["name"], key);
        assert_eq!(rule["alert_types"], json!(["resolved", "new_issue"]));
    }
    let (_, rule) = env.save(id, json!({ "alert_types": ["regression"] })).await;
    assert_eq!(rule["alert_types"], json!(["regression"]));
}

/// What scripts written before rules had several triggers send.
#[actix_web::test]
async fn a_single_alert_type_is_still_accepted() {
    let env = Env::new().await;
    let (status, rule) = env
        .save(None, json!({ "name": "r", "alert_type": "new_issue" }))
        .await;
    assert_eq!(status, 201, "{rule}");
    assert_eq!(rule["alert_types"], json!(["new_issue"]));
    let (_, rule) = env
        .save(rule["id"].as_i64(), json!({ "alert_type": "resolved" }))
        .await;
    assert_eq!(rule["alert_types"], json!(["resolved"]));
}
