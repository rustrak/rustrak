//! Background jobs: a plugin queues work with `ctx.enqueue`, and Rustrak runs
//! its `#[job]` later, in the project it was queued from, retrying a failure
//! a few times before it drops it.

use actix_web::http::StatusCode;
use actix_web::test;
use chrono::{Duration, Utc};
use rustrak::app::AppState;
use rustrak::plugins::host::Source;
use serde_json::json;

use crate::common::{self, TestDb, plugins::hello_rtp};

struct Fixture {
    db: TestDb,
    state: AppState,
    project: i32,
    token: String,
}

async fn fixture() -> Fixture {
    let db = TestDb::new().await;
    let state = common::state(&db.pool, common::config()).await;
    let (project, _) = common::create_ingest_project(&db.pool, "web").await;
    state
        .plugins
        .install(&db.pool, hello_rtp(), Source::Upload)
        .await
        .unwrap();
    state
        .plugins
        .set_projects(&db.pool, "hello", true, None)
        .await
        .unwrap();
    let token = common::create_test_token(&db.pool).await;
    Fixture {
        db,
        state,
        project,
        token,
    }
}

impl Fixture {
    /// `POST /later`: hello queues `job` from a route.
    async fn later(&self, body: serde_json::Value) -> StatusCode {
        let app = common::app_with(&self.state).await;
        let req = test::TestRequest::post()
            .uri(&format!(
                "/api/projects/{}/plugins/hello/later",
                self.project
            ))
            .insert_header(("Authorization", format!("Bearer {}", self.token)))
            .set_json(body)
            .to_request();
        test::call_service(&app, req).await.status()
    }

    async fn count(&self) -> String {
        let app = common::app_with(&self.state).await;
        let req = test::TestRequest::get()
            .uri(&format!(
                "/api/projects/{}/plugins/hello/count",
                self.project
            ))
            .insert_header(("Authorization", format!("Bearer {}", self.token)))
            .to_request();
        String::from_utf8(
            test::read_body(test::call_service(&app, req).await)
                .await
                .to_vec(),
        )
        .unwrap()
    }

    async fn queued(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM plugin_jobs")
            .fetch_one(&self.db.pool)
            .await
            .unwrap()
    }

    async fn run(&self, now: chrono::DateTime<Utc>) -> usize {
        self.state
            .plugins
            .run_jobs(&self.db.pool, now)
            .await
            .unwrap()
    }
}

#[actix_web::test]
async fn a_queued_job_runs_later_in_the_project_it_was_queued_from() {
    let f = fixture().await;
    assert_eq!(
        f.later(json!({"job": "record", "path": "/later"})).await,
        StatusCode::NO_CONTENT
    );
    // Queued, not run: the request did not wait for it.
    assert_eq!(f.queued().await, 1);
    assert_eq!(f.count().await, "0");

    assert_eq!(f.run(Utc::now()).await, 1);
    assert_eq!(f.count().await, "1");
    assert_eq!(f.queued().await, 0, "a job that succeeds is done");
}

#[actix_web::test]
async fn a_delayed_job_waits_for_its_time() {
    let f = fixture().await;
    f.later(json!({"job": "record", "path": "/x", "delay": 60}))
        .await;
    assert_eq!(f.run(Utc::now()).await, 0);
    assert_eq!(f.run(Utc::now() + Duration::seconds(61)).await, 1);
    assert_eq!(f.count().await, "1");
}

#[actix_web::test]
async fn a_failing_job_is_retried_then_dropped() {
    let f = fixture().await;
    f.later(json!({"job": "flaky", "path": "/x"})).await;
    let mut now = Utc::now();
    assert_eq!(f.run(now).await, 1);
    assert_eq!(f.queued().await, 1, "kept for another try");
    // Not again at once: it backs off.
    assert_eq!(f.run(now).await, 0);
    for _ in 0..2 {
        now += Duration::hours(1);
        assert_eq!(f.run(now).await, 1);
    }
    assert_eq!(f.queued().await, 0, "dropped after its last attempt");
}

#[actix_web::test]
async fn a_job_the_plugin_does_not_declare_is_refused_when_queued() {
    let f = fixture().await;
    assert_eq!(
        f.later(json!({"job": "nope", "path": "/x"})).await,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(f.queued().await, 0);
}

#[actix_web::test]
async fn uninstalling_a_plugin_drops_its_queued_jobs() {
    let f = fixture().await;
    f.later(json!({"job": "record", "path": "/x"})).await;
    f.state
        .plugins
        .uninstall(&f.db.pool, "hello", false)
        .await
        .unwrap();
    assert_eq!(f.queued().await, 0);
}
