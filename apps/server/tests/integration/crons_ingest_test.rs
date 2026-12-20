//! Check-ins arriving from SDKs: the `check_in` envelope item and Relay's
//! HTTP check-in endpoint (`/api/{project_id}/cron/{slug}/{sentry_key}/`),
//! through to the issue a failure opens and the recovery that resolves it.

use crate::common::TestDb;
use actix_web::test;
use base64::Engine as _;
use rustrak::config::Config;
use rustrak::db::DbPool;
use rustrak::models::monitor::CheckInStatus;
use rustrak::services::ProjectService;
use rustrak::services::monitor::MonitorService;
use uuid::Uuid;

fn config(ingest_dir: &std::path::Path) -> Config {
    crate::common::config_with_ingest_dir(ingest_dir)
}

struct Setup {
    db: TestDb,
    project_id: i32,
    key: String,
    _ingest: tempfile::TempDir,
}

async fn setup() -> Setup {
    let db = TestDb::new().await;
    let project = ProjectService::create(
        &db.pool,
        rustrak::models::CreateProject {
            name: "Crons".to_string(),
            slug: None,
            platform: None,
        },
    )
    .await
    .unwrap();
    Setup {
        db,
        project_id: project.id,
        key: project.sentry_key.simple().to_string(),
        _ingest: tempfile::tempdir().unwrap(),
    }
}

fn envelope(check_in: &str) -> Vec<u8> {
    format!(
        "{{}}\n{{\"type\":\"check_in\",\"length\":{}}}\n{}",
        check_in.len(),
        check_in
    )
    .into_bytes()
}

fn post_envelope(s: &Setup, body: Vec<u8>) -> actix_http::Request {
    test::TestRequest::post()
        .uri(&format!("/api/{}/envelope/", s.project_id))
        .insert_header((
            "X-Sentry-Auth",
            format!("Sentry sentry_key={}, sentry_version=7", s.key),
        ))
        .set_payload(body)
        .to_request()
}

const UPSERT: &str = r#"{"monitor_slug":"nightly","status":"ok","monitor_config":{"schedule":{"type":"crontab","value":"0 3 * * *"}}}"#;

async fn issue_status(pool: &DbPool, project_id: i32) -> Vec<String> {
    const Q: &str = "SELECT status FROM issues WHERE project_id = $1";
    sqlx::query_scalar(Q)
        .bind(project_id)
        .fetch_all(pool)
        .await
        .unwrap()
}

#[actix_web::test]
async fn check_in_envelope_upserts_the_monitor() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, config(s._ingest.path())).await;

    let resp = test::call_service(&app, post_envelope(&s, envelope(UPSERT))).await;
    assert_eq!(resp.status(), 200);

    let monitor = MonitorService::get_by_slug(&s.db.pool, s.project_id, "nightly")
        .await
        .unwrap();
    assert_eq!(
        monitor.environments[0].recent_checkins[0].status,
        CheckInStatus::Ok
    );
}

#[actix_web::test]
async fn malformed_check_in_is_dropped_without_failing_the_envelope() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, config(s._ingest.path())).await;

    // No status: Relay rejects the item as invalid JSON, not the envelope.
    let resp = test::call_service(
        &app,
        post_envelope(&s, envelope(r#"{"monitor_slug":"nightly"}"#)),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert!(
        MonitorService::list(&s.db.pool, s.project_id)
            .await
            .unwrap()
            .is_empty()
    );
}

#[actix_web::test]
async fn failed_check_in_opens_an_issue_and_recovery_resolves_it() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, config(s._ingest.path())).await;
    test::call_service(&app, post_envelope(&s, envelope(UPSERT))).await;

    let failed = r#"{"monitor_slug":"nightly","status":"error"}"#;
    let resp = test::call_service(&app, post_envelope(&s, envelope(failed))).await;
    assert_eq!(resp.status(), 200);
    assert_eq!(issue_status(&s.db.pool, s.project_id).await, ["unresolved"]);

    let title: (String, String) = sqlx::query_as(if cfg!(feature = "postgres") {
        "SELECT calculated_type, calculated_value FROM issues WHERE project_id = $1"
    } else {
        "SELECT calculated_type, calculated_value FROM issues WHERE project_id = ?"
    })
    .bind(s.project_id)
    .fetch_one(&s.db.pool)
    .await
    .unwrap();
    assert_eq!(title.0, "Cron failure: nightly");
    assert_eq!(title.1, "A failed check-in was detected");

    let ok = r#"{"monitor_slug":"nightly","status":"ok"}"#;
    test::call_service(&app, post_envelope(&s, envelope(ok))).await;
    assert_eq!(issue_status(&s.db.pool, s.project_id).await, ["resolved"]);
}

#[actix_web::test]
async fn http_get_check_in_with_key_in_path() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, config(s._ingest.path())).await;
    test::call_service(&app, post_envelope(&s, envelope(UPSERT))).await;

    let req = test::TestRequest::get()
        .uri(&format!(
            "/api/{}/cron/nightly/{}/?status=in_progress&environment=prod",
            s.project_id, s.key
        ))
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 202);

    let (rows, _) =
        MonitorService::list_checkins(&s.db.pool, s.project_id, "nightly", Some("prod"), 1, 10)
            .await
            .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, CheckInStatus::InProgress);
}

#[actix_web::test]
async fn http_post_json_upserts_with_slug_from_path() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, config(s._ingest.path())).await;

    let body = r#"{"monitor_slug":"ignored","status":"in_progress","monitor_config":{"schedule":{"type":"interval","value":2,"unit":"hour"},"checkin_margin":5}}"#;
    let req = test::TestRequest::post()
        .uri(&format!("/api/{}/cron/from-path/{}/", s.project_id, s.key))
        .insert_header(("Content-Type", "application/json"))
        .set_payload(body)
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 202);

    let monitor = MonitorService::get_by_slug(&s.db.pool, s.project_id, "from-path")
        .await
        .unwrap();
    assert_eq!(monitor.config.checkin_margin, 5);
}

#[actix_web::test]
async fn http_check_in_accepts_basic_auth_without_key_in_path() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, config(s._ingest.path())).await;
    test::call_service(&app, post_envelope(&s, envelope(UPSERT))).await;

    let basic = base64::engine::general_purpose::STANDARD.encode(format!("{}:", s.key));
    let req = test::TestRequest::get()
        .uri(&format!("/api/{}/cron/nightly?status=ok", s.project_id))
        .insert_header(("Authorization", format!("Basic {basic}")))
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 202);
}

#[actix_web::test]
async fn http_check_in_with_wrong_key_is_unauthorized() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, config(s._ingest.path())).await;

    let req = test::TestRequest::get()
        .uri(&format!(
            "/api/{}/cron/nightly/{}/?status=ok",
            s.project_id,
            Uuid::new_v4().simple()
        ))
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
async fn http_check_in_for_unknown_monitor_says_why() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, config(s._ingest.path())).await;

    let req = test::TestRequest::get()
        .uri(&format!(
            "/api/{}/cron/nobody/{}/?status=ok",
            s.project_id, s.key
        ))
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 404);
}

#[actix_web::test]
async fn sweep_failures_open_an_issue() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, config(s._ingest.path())).await;
    test::call_service(&app, post_envelope(&s, envelope(UPSERT))).await;

    let processors = crate::common::processors_with_config(
        &s.db.pool,
        &rustrak::config::Config {
            ingest_dir: s._ingest.path().to_path_buf(),
            rate_limit: config(s._ingest.path()).rate_limit,
            ..crate::common::config()
        },
    );
    // Two days on, the 03:00 run has certainly been missed.
    let later = chrono::Utc::now() + chrono::Duration::days(2);
    rustrak::ingest::pipeline::run_monitor_sweep(&processors, &s.db.pool, later)
        .await
        .unwrap();

    assert_eq!(issue_status(&s.db.pool, s.project_id).await, ["unresolved"]);
}

#[actix_web::test]
async fn a_result_racing_ahead_of_the_upsert_on_the_first_run_is_kept() {
    // `Sentry.withMonitor` sends in_progress (with monitor_config) and the
    // result (without it) as two concurrent requests. On a job's first run
    // the result can reach the server before the monitor exists.
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, config(s._ingest.path())).await;
    let id = Uuid::new_v4().simple().to_string();
    let start = format!(
        r#"{{"check_in_id":"{id}","monitor_slug":"racy","status":"in_progress","monitor_config":{{"schedule":{{"type":"crontab","value":"0 * * * *"}}}}}}"#
    );
    let failed = format!(r#"{{"check_in_id":"{id}","monitor_slug":"racy","status":"error"}}"#);

    let late_upsert = async {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        test::call_service(&app, post_envelope(&s, envelope(&start))).await
    };
    let early_result = test::call_service(&app, post_envelope(&s, envelope(&failed)));
    let (a, b) = tokio::join!(late_upsert, early_result);
    assert_eq!(a.status(), 200);
    assert_eq!(b.status(), 200);

    let (rows, _) = MonitorService::list_checkins(&s.db.pool, s.project_id, "racy", None, 1, 10)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, CheckInStatus::Error);
}

#[actix_web::test]
async fn the_monitor_sweep_runs_as_a_scheduled_job() {
    use rustrak::scheduler::engine::Scheduler;
    use rustrak::scheduler::jobs::MonitorSweepJob;

    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, config(s._ingest.path())).await;
    test::call_service(&app, post_envelope(&s, envelope(UPSERT))).await;

    let processors = std::sync::Arc::new(crate::common::processors_with_config(
        &s.db.pool,
        &rustrak::config::Config {
            ingest_dir: s._ingest.path().to_path_buf(),
            rate_limit: config(s._ingest.path()).rate_limit,
            ..crate::common::config()
        },
    ));
    let scheduler = Scheduler::new(vec![std::sync::Arc::new(MonitorSweepJob::new(processors))]);
    let later = chrono::Utc::now() + chrono::Duration::days(2);
    for now in [later, later + chrono::Duration::minutes(1)] {
        for handle in scheduler.tick(&s.db.pool, now).await.unwrap() {
            handle.await.unwrap();
        }
    }

    let state = Scheduler::job(&s.db.pool, MonitorSweepJob::KEY)
        .await
        .unwrap();
    assert_eq!(state.last_result, Some(serde_json::json!({"failures": 1})));
    assert_eq!(issue_status(&s.db.pool, s.project_id).await, ["unresolved"]);
}

#[actix_web::test]
async fn an_ok_check_in_resolves_an_issue_left_open_on_a_healthy_monitor() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, config(s._ingest.path())).await;
    test::call_service(&app, post_envelope(&s, envelope(UPSERT))).await;
    let failed = r#"{"monitor_slug":"nightly","status":"error"}"#;
    test::call_service(&app, post_envelope(&s, envelope(failed))).await;
    let ok = r#"{"monitor_slug":"nightly","status":"ok"}"#;
    test::call_service(&app, post_envelope(&s, envelope(ok))).await;

    // A failure digested after the recovery (a replay) reopens the issue.
    sqlx::query(if cfg!(feature = "postgres") {
        "UPDATE issues SET status = 'unresolved' WHERE project_id = $1"
    } else {
        "UPDATE issues SET status = 'unresolved' WHERE project_id = ?"
    })
    .bind(s.project_id)
    .execute(&s.db.pool)
    .await
    .unwrap();

    test::call_service(&app, post_envelope(&s, envelope(ok))).await;
    assert_eq!(issue_status(&s.db.pool, s.project_id).await, ["resolved"]);
}

/// A valid check-in padded past the `check_in` item's 100 KiB ceiling.
fn oversized_check_in() -> Vec<u8> {
    let padding = "0,".repeat(60 * 1024);
    format!(
        r#"{{"status":"ok","monitor_config":{{"schedule":{{"type":"interval","value":2,"unit":"hour"}}}},"extra":[{padding}0]}}"#
    )
    .into_bytes()
}

/// The envelope's `check_in` item is held to 100 KiB, as Relay's
/// `max_check_in_size`: the HTTP endpoint is the same check-in.
#[actix_web::test]
async fn http_check_in_over_the_item_limit_is_refused() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, config(s._ingest.path())).await;

    let req = test::TestRequest::post()
        .uri(&format!("/api/{}/cron/huge/{}/", s.project_id, s.key))
        .insert_header(("Content-Type", "application/json"))
        .set_payload(oversized_check_in())
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 413);
}

/// The limit is on the decoded body: a few hundred compressed bytes must not
/// be inflated past it.
#[actix_web::test]
async fn http_check_in_that_decodes_over_the_item_limit_is_refused() {
    use std::io::Write as _;
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, config(s._ingest.path())).await;

    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gzip.write_all(&oversized_check_in()).unwrap();
    let body = gzip.finish().unwrap();
    assert!(body.len() < 4096, "the bomb is small on the wire");

    let req = test::TestRequest::post()
        .uri(&format!("/api/{}/cron/huge/{}/", s.project_id, s.key))
        .insert_header(("Content-Type", "application/json"))
        .insert_header(("Content-Encoding", "gzip"))
        .set_payload(body)
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 413);
}
