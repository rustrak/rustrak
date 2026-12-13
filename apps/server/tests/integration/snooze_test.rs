//! Archived until a condition is met (GH #170): for a while, until it occurs
//! again so many times, or until it affects so many more users, as Sentry's
//! `GroupSnooze` (`models/groupsnooze.py`, `tasks/post_process.py`
//! `process_snoozes`, `tasks/clear_expired_snoozes.py`).

use super::digest_test::digest_in_order;
use crate::common::{TestDb, create_test_project, create_test_token};
use actix_web::test;
use chrono::{DateTime, Duration, Utc};
use rustrak::db::DbPool;
use rustrak::models::{Issue, Project};
use rustrak::services::snooze::SnoozeService;
use rustrak::services::{IssueService, IssueSocialService};
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

const CONDITION_MET: (&str, Option<&str>) = ("ignored", Some("archived_until_condition_met"));

struct Env {
    db: TestDb,
    project: Project,
    token: String,
    dir: TempDir,
}

impl Env {
    /// A project with one issue of `events` events, a day old.
    async fn new(name: &str, events: usize) -> Self {
        let db = TestDb::new().await;
        let project = create_test_project(&db.pool, name).await;
        let token = create_test_token(&db.pool).await;
        let env = Self {
            db,
            project,
            token,
            dir: TempDir::new().unwrap(),
        };
        env.events(Utc::now() - Duration::days(1), events, None)
            .await;
        env
    }

    fn pool(&self) -> &DbPool {
        &self.db.pool
    }

    /// `count` events at `at`, in one batch, from `user` when given.
    async fn events(&self, at: DateTime<Utc>, count: usize, user: Option<&str>) {
        let event = match user {
            Some(id) => {
                json!({ "platform": "rust", "message": "boom", "fingerprint": ["snooze"], "user": { "id": id } })
            }
            None => json!({ "platform": "rust", "message": "boom", "fingerprint": ["snooze"] }),
        };
        digest_in_order(
            self.pool(),
            self.dir.path(),
            self.project.id,
            (0..count).map(|_| (at, event.clone())).collect(),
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

    /// Archives the issue with Sentry's `statusDetails`; the response's.
    async fn archive(&self, details: Value) -> Value {
        let issue = self.issue().await;
        let app = crate::common::app(self.pool()).await;
        let req = test::TestRequest::patch()
            .uri(&format!(
                "/api/projects/{}/issues/{}",
                self.project.id, issue.id
            ))
            .insert_header(("Authorization", format!("Bearer {}", self.token)))
            .set_json(json!({ "status": "ignored", "statusDetails": details }))
            .to_request();
        let res = test::call_service(&app, req).await;
        assert_eq!(res.status().as_u16(), 200);
        let body: Value = test::read_body_json(res).await;
        body["status_details"].clone()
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

fn pair(status: &(String, Option<String>)) -> (&str, Option<&str>) {
    (status.0.as_str(), status.1.as_deref())
}

/// Archived for 30 minutes: the issue says until when, stays archived, and
/// Sentry's `clear_expired_snoozes` brings it back as ongoing once it ends.
#[actix_web::test]
async fn an_issue_archived_for_a_while_comes_back_when_it_ends() {
    let env = Env::new("For a while", 1).await;
    let details = env.archive(json!({ "ignoreDuration": 30 })).await;
    assert_eq!(pair(&env.status().await), CONDITION_MET);
    let until: DateTime<Utc> = details["ignoreUntil"].as_str().unwrap().parse().unwrap();
    assert!(
        (until - Utc::now() - Duration::minutes(30))
            .num_seconds()
            .abs()
            < 60
    );

    assert_eq!(
        SnoozeService::clear_expired(env.pool(), Utc::now())
            .await
            .unwrap(),
        0
    );
    assert_eq!(pair(&env.status().await), CONDITION_MET);

    let later = Utc::now() + Duration::minutes(31);
    assert_eq!(
        SnoozeService::clear_expired(env.pool(), later)
            .await
            .unwrap(),
        1
    );
    assert_eq!(pair(&env.status().await), ("unresolved", Some("ongoing")));
    assert_eq!(env.issue().await.status_details, "{}");
}

/// An event after the end brings it back as ongoing at once, without waiting
/// for the job (Sentry's `process_snoozes`: `until` lifts to ongoing).
#[actix_web::test]
async fn an_event_after_the_end_brings_it_back_as_ongoing() {
    let env = Env::new("Event after", 1).await;
    env.archive(json!({ "ignoreDuration": 30 })).await;
    sqlx::query("UPDATE issue_snoozes SET until_at = $1")
        .bind(Utc::now() - Duration::minutes(1))
        .execute(env.pool())
        .await
        .unwrap();

    env.events(Utc::now(), 1, None).await;

    assert_eq!(pair(&env.status().await), ("unresolved", Some("ongoing")));
    assert_eq!(env.issue().await.status_details, "{}");
}

/// Until it occurs 10 more times: the ninth keeps it archived, the tenth
/// escalates it, recording the condition as Sentry's `SnoozeDetails`.
#[actix_web::test]
async fn ten_more_events_escalate_an_issue_archived_until_it_occurs_ten_times() {
    let env = Env::new("Count", 3).await;
    env.archive(json!({ "ignoreCount": 10 })).await;

    env.events(Utc::now(), 9, None).await;
    assert_eq!(pair(&env.status().await), CONDITION_MET);

    env.events(Utc::now(), 1, None).await;
    assert_eq!(
        pair(&env.status().await),
        ("unresolved", Some("escalating"))
    );
    assert_eq!(
        env.activity("set_escalating").await,
        vec![
            json!({ "expired_snooze": { "until": null, "count": 10, "window": null, "user_count": null, "user_window": null } })
        ]
    );
}

/// Until it occurs 5 times in an hour: events older than the hour do not count.
#[actix_web::test]
async fn only_the_events_of_the_window_count() {
    let env = Env::new("Window", 1).await;
    env.archive(json!({ "ignoreCount": 5, "ignoreWindow": 60 }))
        .await;

    env.events(Utc::now() - Duration::hours(2), 4, None).await;
    env.events(Utc::now(), 4, None).await;
    assert_eq!(pair(&env.status().await), CONDITION_MET);

    env.events(Utc::now(), 1, None).await;
    assert_eq!(
        pair(&env.status().await),
        ("unresolved", Some("escalating"))
    );
}

/// Until it affects 2 more users: one it already had does not count, nor
/// does the same new one twice.
#[actix_web::test]
async fn two_more_users_escalate_an_issue_archived_until_it_affects_two_more() {
    let env = Env::new("Users", 0).await;
    env.events(Utc::now() - Duration::days(1), 1, Some("ana"))
        .await;
    env.archive(json!({ "ignoreUserCount": 2 })).await;

    env.events(Utc::now(), 3, Some("ana")).await;
    env.events(Utc::now(), 2, Some("bo")).await;
    assert_eq!(pair(&env.status().await), CONDITION_MET);

    env.events(Utc::now(), 1, Some("cy")).await;
    assert_eq!(
        pair(&env.status().await),
        ("unresolved", Some("escalating"))
    );
}

/// Until it affects 2 users in an hour: a user from before the hour is new
/// again inside it.
#[actix_web::test]
async fn only_the_users_of_the_window_count() {
    let env = Env::new("User window", 0).await;
    env.events(Utc::now() - Duration::days(1), 1, Some("ana"))
        .await;
    env.archive(json!({ "ignoreUserCount": 2, "ignoreUserWindow": 60 }))
        .await;

    env.events(Utc::now() - Duration::hours(2), 1, Some("bo"))
        .await;
    env.events(Utc::now(), 1, Some("ana")).await;
    assert_eq!(pair(&env.status().await), CONDITION_MET);

    env.events(Utc::now(), 1, Some("bo")).await;
    assert_eq!(
        pair(&env.status().await),
        ("unresolved", Some("escalating"))
    );
}

/// Retention takes old events off the issue's count; the count it was
/// archived at follows, so the new events still lift it (Sentry's
/// `times_seen` never drops).
#[actix_web::test]
async fn retention_does_not_hold_an_issue_archived_until_it_occurs_again() {
    let env = Env::new("Retention", 0).await;
    env.events(Utc::now() - Duration::days(40), 5, None).await;
    env.events(Utc::now() - Duration::hours(1), 2, None).await;
    env.archive(json!({ "ignoreCount": 3 })).await;
    rustrak::services::StorageService::execute_cleanup(
        env.pool(),
        30,
        None,
        rustrak::models::CleanupFilter::all(),
    )
    .await
    .unwrap();

    env.events(Utc::now(), 3, None).await;
    assert_eq!(
        pair(&env.status().await),
        ("unresolved", Some("escalating"))
    );
}

/// A duration no date can hold is refused, never a panic on the request.
#[actix_web::test]
async fn a_duration_past_any_date_is_refused() {
    let env = Env::new("Overflow", 1).await;
    let issue = env.issue().await;
    let app = crate::common::app(env.pool()).await;
    let req = test::TestRequest::patch()
        .uri(&format!(
            "/api/projects/{}/issues/{}",
            env.project.id, issue.id
        ))
        .insert_header(("Authorization", format!("Bearer {}", env.token)))
        .set_json(json!({
            "status": "ignored",
            "statusDetails": { "ignoreDuration": i64::MAX },
        }))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status().as_u16(), 400);
}
