//! Integration tests for the admin-only Storage API (`/api/storage/*`).
//!
//! These endpoints surface storage usage and run destructive cleanups, so the
//! primary concern under test is the admin gate: a non-admin actor must never
//! see usage or trigger a purge. Bearer tokens are user-scoped so the actor
//! inherits the user's global role.

use crate::common::TestDb;
use crate::common::create_test_project;
use crate::common::seed_user;
use crate::common::token_for;
use actix_web::{test, web};
use chrono::Utc;
use rustrak::db::DbPool;
use rustrak::models::{
    CleanupFilter, CreateProject, RetentionSettings, RetentionWindows, UserRole,
};
use rustrak::services::sourcemap_store::{LocalSourceMapStore, SourceMapStore};
use rustrak::services::{CleanupJob, ProjectService};
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

/// The app with its source maps in [`test_store`]'s directory and, when
/// given, `job` as the one cleanup.
async fn storage_app(
    pool: &DbPool,
    job: Option<web::Data<CleanupJob>>,
) -> impl actix_web::dev::Service<
    actix_http::Request,
    Response = actix_web::dev::ServiceResponse,
    Error = actix_web::Error,
> + use<> {
    let config = rustrak::config::Config {
        sourcemap_storage_path: std::env::temp_dir()
            .join("rustrak-storage-test")
            .display()
            .to_string(),
        ..crate::common::config()
    };
    let mut state = crate::common::state(pool, config).await;
    if let Some(job) = job {
        state.cleanup_job = job;
    }
    crate::common::app_with(&state).await
}

fn bearer(token: &str) -> (&'static str, String) {
    ("Authorization", format!("Bearer {token}"))
}

#[actix_web::test]
async fn summary_returns_totals_for_admin_and_403_for_non_admin() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let admin_token = token_for(&db.pool, admin.id).await;
    let member = seed_user(&db.pool, "member@x.com", UserRole::Member).await;
    let member_token = token_for(&db.pool, member.id).await;

    let app = storage_app(&db.pool, None).await;

    let (k, v) = bearer(&admin_token);
    let req = test::TestRequest::get()
        .uri("/api/storage/summary")
        .insert_header((k, v))
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200, "admin can read storage summary");
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["events_count"], 0);
    assert!(
        body["source_maps"].is_object(),
        "summary includes source-map weight"
    );

    let (k, v) = bearer(&member_token);
    let req = test::TestRequest::get()
        .uri("/api/storage/summary")
        .insert_header((k, v))
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 403, "non-admin is forbidden");
}

#[actix_web::test]
async fn projects_breakdown_requires_admin() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let admin_token = token_for(&db.pool, admin.id).await;

    let app = storage_app(&db.pool, None).await;

    let (k, v) = bearer(&admin_token);
    let req = test::TestRequest::get()
        .uri("/api/storage/projects")
        .insert_header((k, v))
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert!(body.is_array(), "per-project breakdown is a list");
}

#[actix_web::test]
async fn preview_cleanup_is_a_dry_run_returning_counts() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let admin_token = token_for(&db.pool, admin.id).await;

    let app = storage_app(&db.pool, None).await;

    let (k, v) = bearer(&admin_token);
    let req = test::TestRequest::post()
        .uri("/api/storage/cleanup/preview")
        .insert_header((k, v))
        .set_json(json!({ "older_than_days": 30 }))
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["events"], 0);
    assert_eq!(body["issues_removed"], 0);
}

#[actix_web::test]
async fn execute_cleanup_is_admin_only() {
    let db = TestDb::new().await;
    let member = seed_user(&db.pool, "member@x.com", UserRole::Member).await;
    let member_token = token_for(&db.pool, member.id).await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let admin_token = token_for(&db.pool, admin.id).await;

    let app = storage_app(&db.pool, None).await;

    // Non-admin must not be able to trigger a destructive purge.
    let (k, v) = bearer(&member_token);
    let req = test::TestRequest::post()
        .uri("/api/storage/cleanup")
        .insert_header((k, v))
        .set_json(json!({ "older_than_days": 30 }))
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 403, "non-admin cannot execute cleanup");

    let (k, v) = bearer(&admin_token);
    let req = test::TestRequest::post()
        .uri("/api/storage/cleanup")
        .insert_header((k, v))
        .set_json(json!({ "older_than_days": 30 }))
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 202, "admin can start a cleanup");
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["state"], "running", "the response is the started job");

    // Its progress is admin-only as well.
    let (k, v) = bearer(&member_token);
    let req = test::TestRequest::get()
        .uri("/api/storage/cleanup/status")
        .insert_header((k, v))
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 403, "non-admin cannot read cleanup status");
}

/// Polls `GET /api/storage/cleanup/status` until the job leaves `running`.
async fn wait_for_cleanup<S>(app: &S, token: &str) -> Value
where
    S: actix_web::dev::Service<
            actix_http::Request,
            Response = actix_web::dev::ServiceResponse,
            Error = actix_web::Error,
        >,
{
    crate::common::eventually(|| async {
        let req = test::TestRequest::get()
            .uri("/api/storage/cleanup/status")
            .insert_header(bearer(token))
            .to_request();
        let resp = test::call_service(app, req).await;
        assert_eq!(resp.status(), 200);
        let body: Value = test::read_body_json(resp).await;
        (body["state"] != "running").then_some(body)
    })
    .await
}

#[actix_web::test]
async fn execute_cleanup_refuses_a_second_run_while_one_is_running() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let admin_token = token_for(&db.pool, admin.id).await;

    // The running job gets a pool whose only connection the test holds, so
    // it cannot finish before the second request arrives, however fast the
    // database is.
    let blocked: DbPool = sqlx::pool::PoolOptions::new()
        .max_connections(1)
        .connect_with((*db.pool.connect_options()).clone())
        .await
        .unwrap();
    let held = blocked.acquire().await.unwrap();
    let job = web::Data::new(CleanupJob::default());
    job.start(
        blocked.clone(),
        30,
        None,
        CleanupFilter::all(),
        &[],
        test_store(),
    )
    .unwrap();
    let app = storage_app(&db.pool, Some(job.clone())).await;

    let (k, v) = bearer(&admin_token);
    let second = test::TestRequest::post()
        .uri("/api/storage/cleanup")
        .insert_header((k, v))
        .set_json(json!({ "older_than_days": 30 }))
        .to_request();
    let second = test::call_service(&app, second).await;
    assert_eq!(second.status(), 409, "one cleanup at a time");

    drop(held);
    let done = wait_for_cleanup(&app, &admin_token).await;
    assert_eq!(done["state"], "completed");
}

#[actix_web::test]
async fn execute_cleanup_honors_data_type_filter_from_request_body() {
    // The cleanup request can scope itself to specific data categories. A
    // logs-only purge sent over HTTP must delete the old log and spare the old
    // transaction — proving the request-body flags actually reach the service
    // instead of the route always wiping everything.
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let admin_token = token_for(&db.pool, admin.id).await;

    let project = ProjectService::create(
        &db.pool,
        CreateProject {
            name: "filter-http".to_string(),
            slug: None,
            platform: None,
        },
    )
    .await
    .expect("create project");

    let old = Utc::now() - chrono::Duration::days(60);

    sqlx::query(
        "INSERT INTO transactions (id, event_id, project_id, timestamp, ingested_at, data) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(Uuid::new_v4())
    .bind(Uuid::new_v4())
    .bind(project.id)
    .bind(old)
    .bind(old)
    .bind(json!({}))
    .execute(&db.pool)
    .await
    .expect("seed transaction");

    sqlx::query(
        "INSERT INTO logs (id, project_id, trace_id, span_id, level, severity_number, \
         body, attributes, timestamp, ingested_at) \
         VALUES ($1, $2, $3, NULL, $4, $5, $6, $7, $8, $9)",
    )
    .bind(Uuid::new_v4())
    .bind(project.id)
    .bind("trace")
    .bind("info")
    .bind(9_i16)
    .bind("hello")
    .bind(json!({}))
    .bind(old)
    .bind(old)
    .execute(&db.pool)
    .await
    .expect("seed log");

    let app = storage_app(&db.pool, None).await;

    let (k, v) = bearer(&admin_token);
    let req = test::TestRequest::post()
        .uri("/api/storage/cleanup")
        .insert_header((k, v))
        .set_json(json!({
            "older_than_days": 30,
            "include_events": false,
            "include_transactions": false,
            "include_logs": true,
        }))
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 202);
    let body = wait_for_cleanup(&app, &admin_token).await;
    assert_eq!(body["state"], "completed");
    let body = &body["removed"];
    assert_eq!(body["logs"], 1, "the old log is removed");
    assert_eq!(
        body["transactions"], 0,
        "transactions out of scope → untouched"
    );

    // The transaction really survived.
    let txns: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM transactions WHERE project_id = $1")
        .bind(project.id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(txns, 1, "logs-only purge left the transaction in place");
}

#[actix_web::test]
async fn source_map_gc_preview_is_admin_only() {
    let db = TestDb::new().await;
    let member = seed_user(&db.pool, "member@x.com", UserRole::Member).await;
    let member_token = token_for(&db.pool, member.id).await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let admin_token = token_for(&db.pool, admin.id).await;

    let app = storage_app(&db.pool, None).await;

    let (k, v) = bearer(&member_token);
    let req = test::TestRequest::post()
        .uri("/api/storage/source-maps/gc/preview")
        .insert_header((k, v))
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 403, "non-admin cannot preview gc");

    let (k, v) = bearer(&admin_token);
    let req = test::TestRequest::post()
        .uri("/api/storage/source-maps/gc/preview")
        .insert_header((k, v))
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200, "admin can preview gc");
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["files_removed"], 0, "no orphans on an empty instance");
}

#[actix_web::test]
async fn source_map_gc_is_admin_only() {
    let db = TestDb::new().await;
    let member = seed_user(&db.pool, "member@x.com", UserRole::Member).await;
    let member_token = token_for(&db.pool, member.id).await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let admin_token = token_for(&db.pool, admin.id).await;

    let app = storage_app(&db.pool, None).await;

    let (k, v) = bearer(&member_token);
    let req = test::TestRequest::post()
        .uri("/api/storage/source-maps/gc")
        .insert_header((k, v))
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 403, "non-admin cannot gc source maps");

    let (k, v) = bearer(&admin_token);
    let req = test::TestRequest::post()
        .uri("/api/storage/source-maps/gc")
        .insert_header((k, v))
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200, "admin can gc source maps");
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["files_removed"], 0, "no orphans on an empty instance");
}

async fn seed_old_log(pool: &DbPool, project_id: i32, days_ago: i64) {
    let old = Utc::now() - chrono::Duration::days(days_ago);
    sqlx::query(
        "INSERT INTO logs (id, project_id, trace_id, span_id, level, severity_number, \
         body, attributes, timestamp, ingested_at) \
         VALUES ($1, $2, $3, NULL, $4, $5, $6, $7, $8, $9)",
    )
    .bind(Uuid::new_v4())
    .bind(project_id)
    .bind("trace")
    .bind("info")
    .bind(9_i16)
    .bind("hello")
    .bind(json!({}))
    .bind(old)
    .bind(old)
    .execute(pool)
    .await
    .expect("seed log");
}

async fn seed_old_metric(pool: &DbPool, project_id: i32, days_ago: i64) {
    let old = Utc::now() - chrono::Duration::days(days_ago);
    sqlx::query(
        "INSERT INTO trace_metrics (id, project_id, trace_id, name, metric_type, value, \
         attributes, timestamp, ingested_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(Uuid::new_v4())
    .bind(project_id)
    .bind("5b8efff798038103d269b633813fc60c")
    .bind("jobs.processed")
    .bind("counter")
    .bind(1.0_f64)
    .bind(json!({"queue": {"value": "emails", "type": "string"}}))
    .bind(old)
    .bind(old)
    .execute(pool)
    .await
    .expect("seed metric");
}

async fn project_metric_count(pool: &DbPool, project_id: i32) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM trace_metrics WHERE project_id = $1")
        .bind(project_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn log_count(pool: &DbPool) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM logs")
        .fetch_one(pool)
        .await
        .unwrap()
}

fn test_store() -> Arc<dyn SourceMapStore> {
    Arc::new(LocalSourceMapStore::new(
        std::env::temp_dir().join("rustrak-storage-test"),
    ))
}

/// An orphaned source map: a `source_file` row no upload references.
async fn insert_orphan_source_file(pool: &DbPool, size: i64) {
    // 40 characters, a SHA-1 like production's: Postgres pads `CHAR(40)`.
    let checksum = format!("{}00000000", Uuid::new_v4().simple());
    sqlx::query(
        "INSERT INTO source_file (id, checksum, size, storage_path) VALUES ($1, $2, $3, $4)",
    )
    .bind(Uuid::new_v4())
    .bind(&checksum)
    .bind(size)
    .bind(&checksum)
    .execute(pool)
    .await
    .unwrap();
}

async fn project_log_count(pool: &DbPool, project_id: i32) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM logs WHERE project_id = $1")
        .bind(project_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Runs the scheduled retention job twice, a day apart: the first tick only
/// schedules it, the second runs it.
async fn run_retention_job(pool: &DbPool, cleanup: web::Data<CleanupJob>) {
    use rustrak::scheduler::engine::Scheduler;
    use rustrak::scheduler::jobs::StorageCleanupJob;

    let scheduler = Scheduler::new(vec![Arc::new(StorageCleanupJob::new(
        cleanup.into_inner(),
        test_store(),
    ))]);
    let now = Utc::now();
    for tick in [now, now + chrono::Duration::days(8)] {
        for handle in scheduler.tick(pool, tick).await.unwrap() {
            handle.await.unwrap();
        }
    }
}

async fn put_retention<S>(app: &S, token: &str, settings: &Value) -> actix_web::dev::ServiceResponse
where
    S: actix_web::dev::Service<
            actix_http::Request,
            Response = actix_web::dev::ServiceResponse,
            Error = actix_web::Error,
        >,
{
    let req = test::TestRequest::put()
        .uri("/api/storage/retention")
        .insert_header(bearer(token))
        .set_json(settings)
        .to_request();
    test::call_service(app, req).await
}

#[actix_web::test]
async fn retention_keeps_everything_forever_by_default() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    let app = storage_app(&db.pool, None).await;

    let req = test::TestRequest::get()
        .uri("/api/storage/retention")
        .insert_header(bearer(&token))
        .to_request();
    let body: Value = test::call_and_read_body_json(&app, req).await;

    assert_eq!(
        body["settings"],
        json!({
            "defaults": {"events_days": null, "transactions_days": null, "logs_days": null, "metrics_days": null, "uptime_days": null, "crons_days": null, "replays_days": null, "debug_files_days": null},
            "overrides": [],
            "frequency": "daily",
            "hour": 3,
            "weekday": 0,
            "plugins": {},
        })
    );
    assert_eq!(body["next_run_at"], Value::Null);
    assert_eq!(body["last_run"], Value::Null);
}

#[actix_web::test]
async fn retention_settings_are_saved() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    let project = create_test_project(&db.pool, "keep-longer").await.id;
    let app = storage_app(&db.pool, None).await;

    let settings = json!({
        "defaults": {"events_days": 90, "transactions_days": 30, "logs_days": null, "metrics_days": 14},
        "overrides": [
            {"project_id": project, "events_days": 365, "transactions_days": null, "logs_days": 7, "metrics_days": null}
        ],
        "frequency": "weekly",
        "hour": 4,
        "weekday": 6,
        "plugins": {},
    });
    assert_eq!(put_retention(&app, &token, &settings).await.status(), 200);

    let req = test::TestRequest::get()
        .uri("/api/storage/retention")
        .insert_header(bearer(&token))
        .to_request();
    let body: Value = test::call_and_read_body_json(&app, req).await;
    // A client from before uptime monitors leaves `uptime_days` out: forever.
    let mut saved = settings.clone();
    for kind in [
        "uptime_days",
        "crons_days",
        "replays_days",
        "debug_files_days",
    ] {
        saved["defaults"][kind] = Value::Null;
        saved["overrides"][0][kind] = Value::Null;
    }
    assert_eq!(body["settings"], saved);
    // Scheduled on save, not on the scheduler's next tick: Saturday 04:00.
    let next: chrono::DateTime<chrono::Utc> =
        serde_json::from_value(body["next_run_at"].clone()).expect("next_run_at is set");
    assert!(next > chrono::Utc::now());
    assert_eq!(next.format("%u %H:%M").to_string(), "6 04:00");

    // Keeping everything forever runs nothing.
    let forever = json!({
        "defaults": {"events_days": null, "transactions_days": null, "logs_days": null},
        "overrides": [],
        "frequency": "daily",
        "hour": 3,
        "weekday": 0,
    });
    let resp = put_retention(&app, &token, &forever).await;
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["next_run_at"], Value::Null);
}

#[actix_web::test]
async fn retention_rejects_settings_that_cannot_run() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    let project = create_test_project(&db.pool, "twice").await.id;
    let app = storage_app(&db.pool, None).await;

    let base = json!({
        "defaults": {"events_days": 30, "transactions_days": 30, "logs_days": 30},
        "overrides": [],
        "frequency": "daily",
        "hour": 3,
        "weekday": 0,
    });
    let twice = json!([
        {"project_id": project, "events_days": 1, "transactions_days": 1, "logs_days": 1},
        {"project_id": project, "events_days": 2, "transactions_days": 2, "logs_days": 2},
    ]);
    let cases = [
        ("events_days", json!({"defaults": {"events_days": 0}})),
        ("logs_days", json!({"defaults": {"logs_days": i64::MAX}})),
        ("metrics_days", json!({"defaults": {"metrics_days": 0}})),
        ("hour", json!({"hour": 24})),
        ("weekday", json!({"weekday": 7})),
        ("overrides", json!({"overrides": twice})),
    ];
    for (field, patch) in cases {
        let mut body = base.clone();
        for (k, v) in patch.as_object().unwrap() {
            if k == "defaults" {
                for (dk, dv) in v.as_object().unwrap() {
                    body["defaults"][dk] = dv.clone();
                }
            } else {
                body[k] = v.clone();
            }
        }
        let resp = put_retention(&app, &token, &body).await;
        assert_eq!(resp.status(), 400, "{field}");
        let err: Value = test::read_body_json(resp).await;
        assert_eq!(err["error"]["fields"][0]["field"], field);
    }
}

#[actix_web::test]
async fn retention_is_admin_only() {
    let db = TestDb::new().await;
    let member = seed_user(&db.pool, "member@x.com", UserRole::Member).await;
    let token = token_for(&db.pool, member.id).await;
    let app = storage_app(&db.pool, None).await;

    for req in [
        test::TestRequest::get().uri("/api/storage/retention"),
        test::TestRequest::put()
            .uri("/api/storage/retention")
            .set_json(json!({})),
        test::TestRequest::post()
            .uri("/api/storage/retention/preview")
            .set_json(json!({})),
    ] {
        let req = req.insert_header(bearer(&token)).to_request();
        assert_eq!(test::call_service(&app, req).await.status(), 403);
    }
}

#[actix_web::test]
async fn retention_preview_counts_what_each_project_would_lose_without_deleting() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    let default_project = create_test_project(&db.pool, "default").await.id;
    let custom = create_test_project(&db.pool, "custom").await.id;
    for project in [default_project, custom] {
        seed_old_log(&db.pool, project, 40).await;
        seed_old_log(&db.pool, project, 5).await;
    }
    let app = storage_app(&db.pool, None).await;

    let req = test::TestRequest::post()
        .uri("/api/storage/retention/preview")
        .insert_header(bearer(&token))
        .set_json(json!({
            "defaults": {"events_days": null, "transactions_days": null, "logs_days": 30},
            "overrides": [
                {"project_id": custom, "events_days": null, "transactions_days": null, "logs_days": 1}
            ],
        }))
        .to_request();
    let body: Value = test::call_and_read_body_json(&app, req).await;

    // The default project loses its 40-day-old log; the custom one both.
    assert_eq!(body["logs"], 3);
    assert_eq!(body["events"], 0);
    assert_eq!(log_count(&db.pool).await, 4, "a preview deletes nothing");
}

#[actix_web::test]
async fn the_retention_job_applies_each_projects_own_windows() {
    let db = TestDb::new().await;
    let default_project = create_test_project(&db.pool, "default").await.id;
    let custom = create_test_project(&db.pool, "custom").await.id;
    let forever = create_test_project(&db.pool, "forever").await.id;
    for project in [default_project, custom, forever] {
        seed_old_log(&db.pool, project, 40).await;
        seed_old_log(&db.pool, project, 5).await;
    }
    rustrak::scheduler::engine::Scheduler::update_settings(
        &db.pool,
        rustrak::scheduler::jobs::StorageCleanupJob::KEY,
        json!({
            "defaults": {"events_days": null, "transactions_days": null, "logs_days": 30},
            "overrides": [
                {"project_id": custom, "events_days": null, "transactions_days": null, "logs_days": 1},
                {"project_id": forever, "events_days": null, "transactions_days": null, "logs_days": null}
            ],
        }),
    )
    .await
    .unwrap();
    let cleanup = web::Data::new(CleanupJob::default());

    run_retention_job(&db.pool, cleanup.clone()).await;

    assert_eq!(project_log_count(&db.pool, default_project).await, 1);
    assert_eq!(project_log_count(&db.pool, custom).await, 0);
    assert_eq!(project_log_count(&db.pool, forever).await, 2);
    // It ran through the manual cleanup's job, so the two never overlap.
    let status = cleanup.status();
    assert_eq!(status.state, rustrak::models::CleanupState::Completed);
    assert_eq!(status.removed.logs, 3);
}

#[actix_web::test]
async fn metrics_keep_their_own_retention_window() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    let default_project = create_test_project(&db.pool, "default").await.id;
    let custom = create_test_project(&db.pool, "custom").await.id;
    let forever = create_test_project(&db.pool, "forever").await.id;
    for project in [default_project, custom, forever] {
        seed_old_metric(&db.pool, project, 40).await;
        seed_old_metric(&db.pool, project, 5).await;
        seed_old_log(&db.pool, project, 40).await;
    }
    // Logs are kept forever: the metrics window must not reach them.
    let settings = json!({
        "defaults": {"events_days": null, "transactions_days": null, "logs_days": null, "metrics_days": 30},
        "overrides": [
            {"project_id": custom, "events_days": null, "transactions_days": null, "logs_days": null, "metrics_days": 1},
            {"project_id": forever, "events_days": null, "transactions_days": null, "logs_days": null, "metrics_days": null}
        ],
    });
    let app = storage_app(&db.pool, None).await;

    let req = test::TestRequest::post()
        .uri("/api/storage/retention/preview")
        .insert_header(bearer(&token))
        .set_json(&settings)
        .to_request();
    let preview: Value = test::call_and_read_body_json(&app, req).await;
    assert_eq!(preview["metrics"], 3, "the preview counts what would go");
    assert_eq!(preview["logs"], 0);
    assert_eq!(
        project_metric_count(&db.pool, custom).await,
        2,
        "and deletes nothing"
    );

    rustrak::scheduler::engine::Scheduler::update_settings(
        &db.pool,
        rustrak::scheduler::jobs::StorageCleanupJob::KEY,
        settings,
    )
    .await
    .unwrap();
    let cleanup = web::Data::new(CleanupJob::default());

    run_retention_job(&db.pool, cleanup.clone()).await;

    assert_eq!(project_metric_count(&db.pool, default_project).await, 1);
    assert_eq!(project_metric_count(&db.pool, custom).await, 0);
    assert_eq!(project_metric_count(&db.pool, forever).await, 2);
    assert_eq!(log_count(&db.pool).await, 3, "logs untouched");
    assert_eq!(cleanup.status().removed.metrics, 3);
}

#[actix_web::test]
async fn a_cleanup_now_deletes_metrics_only_when_asked() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    let project = create_test_project(&db.pool, "metrics-now").await.id;
    seed_old_metric(&db.pool, project, 60).await;
    seed_old_log(&db.pool, project, 60).await;
    let app = storage_app(&db.pool, None).await;

    for (include_metrics, metrics_left, logs_left) in [(false, 1, 0), (true, 0, 0)] {
        let req = test::TestRequest::post()
            .uri("/api/storage/cleanup")
            .insert_header(bearer(&token))
            .set_json(json!({
                "older_than_days": 30,
                "include_events": false,
                "include_transactions": false,
                "include_logs": true,
                "include_metrics": include_metrics,
            }))
            .to_request();
        assert_eq!(test::call_service(&app, req).await.status(), 202);
        let body = wait_for_cleanup(&app, &token).await;
        assert_eq!(body["state"], "completed");
        assert_eq!(body["removed"]["metrics"], 1 - metrics_left);
        assert_eq!(project_metric_count(&db.pool, project).await, metrics_left);
        assert_eq!(project_log_count(&db.pool, project).await, logs_left);
    }
}

#[actix_web::test]
async fn the_storage_figures_count_metrics() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    let project = create_test_project(&db.pool, "metrics-only").await.id;
    for days in [5, 40] {
        seed_old_metric(&db.pool, project, days).await;
    }
    let app = storage_app(&db.pool, None).await;
    let get = |uri: &'static str| {
        test::TestRequest::get()
            .uri(uri)
            .insert_header(bearer(&token))
            .to_request()
    };

    let summary: Value = test::call_and_read_body_json(&app, get("/api/storage/summary")).await;
    assert_eq!(summary["metrics_count"], 2);

    let projects: Value = test::call_and_read_body_json(&app, get("/api/storage/projects")).await;
    let row = projects
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["project_id"] == project)
        .unwrap();
    assert_eq!(row["metrics_count"], 2);
    assert!(row["metrics_bytes"].as_i64().unwrap() > 0);
    assert_eq!(row["estimated_bytes"], row["metrics_bytes"]);

    let age: Value = test::call_and_read_body_json(&app, get("/api/storage/age")).await;
    let row = age["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["project_id"] == project)
        .unwrap();
    assert_eq!(row["metrics"]["counts"], json!([1, 0, 0, 1, 0, 0, 0]));
}

#[actix_web::test]
async fn keeping_everything_forever_never_runs_the_job() {
    let db = TestDb::new().await;
    let project = create_test_project(&db.pool, "forever").await.id;
    seed_old_log(&db.pool, project, 400).await;

    run_retention_job(&db.pool, web::Data::new(CleanupJob::default())).await;

    assert_eq!(log_count(&db.pool).await, 1);
    let state = rustrak::scheduler::engine::Scheduler::job(
        &db.pool,
        rustrak::scheduler::jobs::StorageCleanupJob::KEY,
    )
    .await
    .unwrap();
    assert_eq!(state.next_run_at, None);
}

#[actix_web::test]
async fn a_cleanup_cut_short_by_a_restart_is_not_shown_as_running() {
    use rustrak::scheduler::engine::Scheduler;
    use rustrak::scheduler::jobs::StorageCleanupJob;

    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    Scheduler::update_settings(
        &db.pool,
        StorageCleanupJob::KEY,
        json!({"defaults": {"logs_days": 30}}),
    )
    .await
    .unwrap();
    // Started before a restart, never finished, and no task survives it.
    sqlx::query(if cfg!(feature = "postgres") {
        "UPDATE scheduled_jobs SET last_started_at = $1 WHERE key = $2"
    } else {
        "UPDATE scheduled_jobs SET last_started_at = ? WHERE key = ?"
    })
    .bind(Utc::now())
    .bind(StorageCleanupJob::KEY)
    .execute(&db.pool)
    .await
    .unwrap();
    let app = storage_app(&db.pool, None).await;

    let req = test::TestRequest::get()
        .uri("/api/storage/retention")
        .insert_header(bearer(&token))
        .to_request();
    let body: Value = test::read_body_json(test::call_service(&app, req).await).await;
    assert_eq!(body["last_run"]["status"], "error");
    assert!(
        body["last_run"]["error"]
            .as_str()
            .unwrap()
            .contains("restart")
    );
}

#[actix_web::test]
async fn the_projects_breakdown_splits_its_size_by_kind() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    let project = create_test_project(&db.pool, "logs-only").await.id;
    seed_old_log(&db.pool, project, 5).await;
    let app = storage_app(&db.pool, None).await;

    let req = test::TestRequest::get()
        .uri("/api/storage/projects")
        .insert_header(bearer(&token))
        .to_request();
    let body: Value = test::call_and_read_body_json(&app, req).await;
    let row = body
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["project_id"] == project)
        .unwrap();

    assert_eq!(row["events_bytes"], 0);
    assert_eq!(row["transactions_bytes"], 0);
    assert!(row["logs_bytes"].as_i64().unwrap() > 0);
    assert_eq!(row["estimated_bytes"], row["logs_bytes"]);
}

#[actix_web::test]
async fn the_age_breakdown_buckets_each_kind_by_how_long_ago_it_arrived() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    let project = create_test_project(&db.pool, "aged").await.id;
    for days in [5, 40, 400] {
        seed_old_log(&db.pool, project, days).await;
    }
    let app = storage_app(&db.pool, None).await;

    let req = test::TestRequest::get()
        .uri("/api/storage/age")
        .insert_header(bearer(&token))
        .to_request();
    let body: Value = test::call_and_read_body_json(&app, req).await;

    assert_eq!(body["bucket_days"], json!([7, 14, 30, 90, 180, 365]));
    let row = body["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["project_id"] == project)
        .unwrap();
    // Under 7 days, 30–90 and over a year.
    assert_eq!(row["logs"]["counts"], json!([1, 0, 0, 1, 0, 0, 1]));
    assert_eq!(row["events"]["counts"], json!([0, 0, 0, 0, 0, 0, 0]));
    assert_eq!(row["events"]["oldest"], Value::Null);
    let oldest = chrono::DateTime::parse_from_rfc3339(row["logs"]["oldest"].as_str().unwrap())
        .unwrap()
        .with_timezone(&Utc);
    assert!(Utc::now() - oldest > chrono::Duration::days(399));
}

/// The figures read at startup are not served once they are old: new data
/// arrived since, and a quick read is waited for instead of answering with
/// the startup figures (an empty instance showed 0 B).
#[actix_web::test]
async fn old_figures_are_read_again_before_answering() {
    let db = TestDb::new().await;
    let project = create_test_project(&db.pool, "fresh").await.id;
    let job = CleanupJob::default();
    job.warm_snapshot(&db.pool).await;
    seed_old_log(&db.pool, project, 5).await;

    let later = Utc::now() + chrono::Duration::minutes(10);
    let snapshot = job.snapshot_at(&db.pool, later).await.unwrap();
    assert_eq!(snapshot.summary.logs_count, 1);
}

/// The page's three requests arrive together. One starts the read of old
/// figures; the others wait for that same read instead of answering with the
/// startup figures (the projects and age tabs showed "no data yet").
#[actix_web::test]
async fn concurrent_requests_for_old_figures_share_the_fresh_read() {
    let db = TestDb::new().await;
    let project = create_test_project(&db.pool, "fresh").await.id;
    let job = CleanupJob::default();
    job.warm_snapshot(&db.pool).await;
    seed_old_log(&db.pool, project, 5).await;

    let later = Utc::now() + chrono::Duration::minutes(10);
    let (a, b, c) = tokio::join!(
        job.snapshot_at(&db.pool, later),
        job.snapshot_at(&db.pool, later),
        job.snapshot_at(&db.pool, later),
    );
    for snapshot in [a, b, c] {
        assert_eq!(snapshot.unwrap().summary.logs_count, 1);
    }
}

/// The storage page reads summary, projects and age at once. They come from
/// one read of the tables, kept until a cleanup changes what is stored:
/// reading each table once per endpoint and per load took over 30s on a
/// large instance.
#[actix_web::test]
async fn the_storage_figures_are_read_once_and_kept_until_a_cleanup() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    let project = create_test_project(&db.pool, "kept").await.id;
    seed_old_log(&db.pool, project, 40).await;
    let app = storage_app(&db.pool, None).await;
    let get = |uri: &'static str| {
        test::TestRequest::get()
            .uri(uri)
            .insert_header(bearer(&token))
            .to_request()
    };
    let logs_in = |projects: &Value| {
        projects
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["project_id"] == project)
            .unwrap()["logs_count"]
            .clone()
    };

    let summary: Value = test::call_and_read_body_json(&app, get("/api/storage/summary")).await;
    assert_eq!(summary["logs_count"], 1);

    seed_old_log(&db.pool, project, 5).await;
    let summary: Value = test::call_and_read_body_json(&app, get("/api/storage/summary")).await;
    let projects: Value = test::call_and_read_body_json(&app, get("/api/storage/projects")).await;
    let age: Value = test::call_and_read_body_json(&app, get("/api/storage/age")).await;
    assert_eq!(summary["logs_count"], 1, "the figures read a moment ago");
    assert_eq!(logs_in(&projects), 1, "the same read as the summary");
    assert_eq!(
        age["projects"][0]["logs"]["counts"],
        json!([0, 0, 0, 1, 0, 0, 0])
    );

    // A cleanup changes what is stored, even one that deletes nothing.
    let req = test::TestRequest::post()
        .uri("/api/storage/cleanup")
        .insert_header(bearer(&token))
        .set_json(json!({ "older_than_days": 365 }))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 202);
    wait_for_cleanup(&app, &token).await;
    let summary: Value = test::call_and_read_body_json(&app, get("/api/storage/summary")).await;
    let projects: Value = test::call_and_read_body_json(&app, get("/api/storage/projects")).await;
    let age: Value = test::call_and_read_body_json(&app, get("/api/storage/age")).await;
    assert_eq!(summary["logs_count"], 2);
    assert_eq!(logs_in(&projects), 2);
    assert_eq!(
        age["projects"][0]["logs"]["counts"],
        json!([1, 0, 0, 1, 0, 0, 0])
    );
}

/// Collecting unused source maps changes what is stored too, without a
/// cleanup job: the next read of the figures must not be the one from before.
#[actix_web::test]
async fn collecting_source_maps_drops_the_kept_figures() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    insert_orphan_source_file(&db.pool, 2_048).await;
    let app = storage_app(&db.pool, None).await;
    let files = || async {
        let req = test::TestRequest::get()
            .uri("/api/storage/summary")
            .insert_header(bearer(&token))
            .to_request();
        let body: Value = test::call_and_read_body_json(&app, req).await;
        body["source_maps"]["file_count"].clone()
    };

    assert_eq!(files().await, 1);
    let req = test::TestRequest::post()
        .uri("/api/storage/source-maps/gc")
        .insert_header(bearer(&token))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 200);
    assert_eq!(files().await, 0);
}

#[actix_web::test]
async fn the_age_breakdown_is_admin_only() {
    let db = TestDb::new().await;
    let member = seed_user(&db.pool, "member@x.com", UserRole::Member).await;
    let token = token_for(&db.pool, member.id).await;
    let app = storage_app(&db.pool, None).await;

    let req = test::TestRequest::get()
        .uri("/api/storage/age")
        .insert_header(bearer(&token))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 403);
}

#[actix_web::test]
async fn cleaning_up_now_enforces_the_saved_retention_in_the_background() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    let project = create_test_project(&db.pool, "now").await.id;
    seed_old_log(&db.pool, project, 40).await;
    seed_old_log(&db.pool, project, 5).await;
    insert_orphan_source_file(&db.pool, 2_048).await;
    let app = storage_app(&db.pool, None).await;
    let settings =
        json!({"defaults": {"events_days": null, "transactions_days": null, "logs_days": 30}});
    assert_eq!(put_retention(&app, &token, &settings).await.status(), 200);

    let req = test::TestRequest::post()
        .uri("/api/storage/retention/run")
        .insert_header(bearer(&token))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 202);
    let status = wait_for_cleanup(&app, &token).await;

    assert_eq!(status["state"], "completed");
    assert_eq!(status["removed"]["logs"], 1);
    // Unused source maps go with every cleanup.
    assert_eq!(status["removed"]["source_maps"], 1);
    assert_eq!(project_log_count(&db.pool, project).await, 1);

    // It is the last cleanup, as a scheduled one would be. Recorded just
    // after the job finishes, so wait for it.
    let last_run = crate::common::eventually(|| async {
        let req = test::TestRequest::get()
            .uri("/api/storage/retention")
            .insert_header(bearer(&token))
            .to_request();
        let body: Value = test::call_and_read_body_json(&app, req).await;
        let last_run = body["last_run"].clone();
        (last_run["status"] != "running" && !last_run.is_null()).then_some(last_run)
    })
    .await;
    assert_eq!(last_run["status"], "ok");
    assert_eq!(last_run["removed"]["logs"], 1);
}

#[actix_web::test]
async fn cleaning_up_now_refuses_while_everything_is_kept_forever() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    let app = storage_app(&db.pool, None).await;

    let req = test::TestRequest::post()
        .uri("/api/storage/retention/run")
        .insert_header(bearer(&token))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 400);
}

#[actix_web::test]
async fn the_retention_preview_counts_the_unused_source_maps_it_would_delete() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    insert_orphan_source_file(&db.pool, 2_048).await;
    let app = storage_app(&db.pool, None).await;

    let req = test::TestRequest::post()
        .uri("/api/storage/retention/preview")
        .insert_header(bearer(&token))
        .set_json(json!({"defaults": {"logs_days": 30}}))
        .to_request();
    let body: Value = test::call_and_read_body_json(&app, req).await;

    assert_eq!(body["source_maps"], 1);
}

#[actix_web::test]
async fn keeping_everything_forever_previews_no_source_maps_since_no_cleanup_runs() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    insert_orphan_source_file(&db.pool, 2_048).await;
    let app = storage_app(&db.pool, None).await;

    let req = test::TestRequest::post()
        .uri("/api/storage/retention/preview")
        .insert_header(bearer(&token))
        .set_json(json!({}))
        .to_request();
    let body: Value = test::call_and_read_body_json(&app, req).await;

    assert_eq!(body["source_maps"], 0);
}

/// A database built the way the server builds one (`db::create_pool`), so it
/// has the `auto_vacuum` mode a new deployment gets.
#[cfg(feature = "sqlite")]
async fn production_sqlite(path: &std::path::Path) -> DbPool {
    let pool = rustrak::db::create_pool(&rustrak::config::DatabaseConfig {
        url: format!("sqlite://{}?mode=rwc", path.display()),
        max_connections: 1,
        min_connections: 1,
        acquire_timeout: std::time::Duration::from_secs(5),
        idle_timeout: std::time::Duration::from_secs(60),
        max_lifetime: std::time::Duration::from_secs(300),
    })
    .await
    .expect("create the SQLite pool");
    rustrak::db::run_migrations(&pool)
        .await
        .expect("run migrations");
    pool
}

/// `count` logs ingested `days_ago` days back, each with a `body_bytes` body.
#[cfg(feature = "sqlite")]
async fn seed_old_logs(
    pool: &DbPool,
    project_id: i32,
    days_ago: i64,
    count: usize,
    body_bytes: usize,
) {
    let old = Utc::now() - chrono::Duration::days(days_ago);
    let body = "x".repeat(body_bytes);
    let mut tx = pool.begin().await.unwrap();
    for _ in 0..count {
        sqlx::query(
            "INSERT INTO logs (id, project_id, trace_id, span_id, level, severity_number, \
             body, attributes, timestamp, ingested_at) \
             VALUES ($1, $2, $3, NULL, $4, $5, $6, $7, $8, $9)",
        )
        .bind(Uuid::new_v4())
        .bind(project_id)
        .bind("trace")
        .bind("info")
        .bind(9_i16)
        .bind(&body)
        .bind(json!({}))
        .bind(old)
        .bind(old)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
}

/// `(page_count, freelist_count)`.
#[cfg(feature = "sqlite")]
async fn pages(pool: &DbPool) -> (i64, i64) {
    let total: i64 = sqlx::query_scalar("PRAGMA page_count")
        .fetch_one(pool)
        .await
        .unwrap();
    let free: i64 = sqlx::query_scalar("PRAGMA freelist_count")
        .fetch_one(pool)
        .await
        .unwrap();
    (total, free)
}

#[cfg(feature = "sqlite")]
fn logs_retention(days: i64) -> rustrak::models::RetentionSettings {
    serde_json::from_value(json!({"defaults": {"logs_days": days}})).unwrap()
}

#[cfg(feature = "sqlite")]
#[actix_web::test]
async fn a_new_sqlite_database_can_give_space_back() {
    let dir = tempfile::tempdir().unwrap();
    let pool = production_sqlite(&dir.path().join("rustrak.db")).await;

    let auto_vacuum: i64 = sqlx::query_scalar("PRAGMA auto_vacuum")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        auto_vacuum, 2,
        "new databases are created with auto_vacuum = INCREMENTAL"
    );
}

#[cfg(feature = "sqlite")]
#[actix_web::test]
async fn a_cleanup_gives_the_space_it_freed_back_to_the_filesystem() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rustrak.db");
    let pool = production_sqlite(&path).await;
    let project = create_test_project(&pool, "reclaim").await.id;
    // About 8 MiB of logs, all older than the window.
    seed_old_logs(&pool, project, 10, 2_000, 4_096).await;
    // Pool connections never checkpoint; the digest's timer would have
    // copied the seeded logs into the file by now.
    sqlx::query("PRAGMA wal_checkpoint(PASSIVE)")
        .execute(&pool)
        .await
        .unwrap();
    let (before, _) = pages(&pool).await;
    let file_before = std::fs::metadata(&path).unwrap().len();

    let cleanup = CleanupJob::default();
    cleanup
        .run_retention(pool.clone(), logs_retention(1), test_store())
        .await
        .unwrap();

    assert_eq!(log_count(&pool).await, 0);
    let (after, free) = pages(&pool).await;
    assert_eq!(free, 0, "every freed page went back to the filesystem");
    assert!(
        after * 4 < before,
        "the database shrank: {before} pages before, {after} after"
    );
    let file_after = std::fs::metadata(&path).unwrap().len();
    assert!(
        file_after * 4 < file_before,
        "the file shrank: {file_before} bytes before, {file_after} after"
    );
}

#[cfg(feature = "sqlite")]
#[actix_web::test]
async fn a_reader_blocking_the_checkpoint_means_nothing_has_left_the_file_yet() {
    use sqlx::Connection;
    let dir = tempfile::tempdir().unwrap();
    // Incremental, WAL and the shipped pool's busy timeout: a checkpoint that
    // waited on the reader would hold every writer back for those 5 seconds.
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(dir.path().join("rustrak.db"))
        .create_if_missing(true)
        .auto_vacuum(sqlx::sqlite::SqliteAutoVacuum::Incremental)
        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
        .busy_timeout(std::time::Duration::from_secs(5));
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone())
        .await
        .unwrap();
    rustrak::db::run_migrations(&pool).await.unwrap();
    let project = create_test_project(&pool, "busy").await.id;
    seed_old_logs(&pool, project, 10, 500, 4_096).await;

    // A reader on the snapshot before the delete, open across the reclaim.
    let mut reader = sqlx::SqliteConnection::connect_with(&options)
        .await
        .unwrap();
    let mut read = reader.begin().await.unwrap();
    let _: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM logs")
        .fetch_one(&mut *read)
        .await
        .unwrap();
    sqlx::query("DELETE FROM logs")
        .execute(&pool)
        .await
        .unwrap();

    let started = std::time::Instant::now();
    let released = rustrak::db::maintenance::reclaim_free_space(&pool)
        .await
        .unwrap();

    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "the checkpoint does not wait on the reader: {:?}",
        started.elapsed()
    );
    assert_eq!(released, 0, "the checkpoint could not shrink the file yet");
    let (_, free) = pages(&pool).await;
    assert_eq!(free, 0, "the pages were freed all the same");
    read.rollback().await.unwrap();
}

#[cfg(feature = "sqlite")]
#[actix_web::test]
async fn a_database_created_before_incremental_mode_keeps_its_freed_pages() {
    // TestDb's file is created without auto_vacuum, like a database a server
    // created before this mode existed: freed pages stay on the freelist for
    // reuse, and releasing them needs a one-off VACUUM.
    let db = TestDb::new().await;
    let project = create_test_project(&db.pool, "legacy").await.id;
    seed_old_logs(&db.pool, project, 10, 500, 4_096).await;

    let cleanup = CleanupJob::default();
    cleanup
        .run_retention(db.pool.clone(), logs_retention(1), test_store())
        .await
        .unwrap();

    assert_eq!(log_count(&db.pool).await, 0);
    assert_eq!(
        rustrak::db::maintenance::reclaim_free_space(&db.pool)
            .await
            .unwrap(),
        0
    );
    let (_, free) = pages(&db.pool).await;
    assert!(free > 0, "the freed pages stay on the freelist");
}

/// `GET /api/storage/compaction` as `token`.
async fn get_compaction<S>(app: &S, token: &str) -> actix_web::dev::ServiceResponse
where
    S: actix_web::dev::Service<
            actix_http::Request,
            Response = actix_web::dev::ServiceResponse,
            Error = actix_web::Error,
        >,
{
    let (k, v) = bearer(token);
    let req = test::TestRequest::get()
        .uri("/api/storage/compaction")
        .insert_header((k, v))
        .to_request();
    test::call_service(app, req).await
}

/// `POST /api/storage/compaction` as `token`.
async fn post_compaction<S>(app: &S, token: &str) -> actix_web::dev::ServiceResponse
where
    S: actix_web::dev::Service<
            actix_http::Request,
            Response = actix_web::dev::ServiceResponse,
            Error = actix_web::Error,
        >,
{
    let (k, v) = bearer(token);
    let req = test::TestRequest::post()
        .uri("/api/storage/compaction")
        .insert_header((k, v))
        .to_request();
    test::call_service(app, req).await
}

#[cfg(feature = "sqlite")]
#[actix_web::test]
async fn an_old_database_reports_the_space_a_compaction_gives_back() {
    // TestDb's file has SQLite's default, auto_vacuum = NONE.
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    let project = create_test_project(&db.pool, "legacy").await.id;
    seed_old_logs(&db.pool, project, 10, 500, 4_096).await;
    CleanupJob::default()
        .run_retention(db.pool.clone(), logs_retention(1), test_store())
        .await
        .unwrap();
    let app = storage_app(&db.pool, None).await;

    let resp = get_compaction(&app, &token).await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["needed"], true, "the file never shrinks on its own");
    let reclaimable = body["reclaimable_bytes"].as_i64().unwrap();
    let live = body["live_bytes"].as_i64().unwrap();
    assert!(reclaimable > 1024 * 1024, "the deleted logs: {reclaimable}");
    assert_eq!(body["file_bytes"].as_i64().unwrap(), live + reclaimable);
    assert_eq!(body["required_disk_bytes"].as_i64().unwrap(), 2 * live);
    assert!(body["free_disk_bytes"].as_i64().unwrap() > 0);
}

#[cfg(feature = "sqlite")]
#[actix_web::test]
async fn compacting_an_old_database_lets_it_give_space_back_from_then_on() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    let project = create_test_project(&db.pool, "legacy").await.id;
    seed_old_logs(&db.pool, project, 10, 1_000, 4_096).await;
    CleanupJob::default()
        .run_retention(db.pool.clone(), logs_retention(1), test_store())
        .await
        .unwrap();
    let (before, _) = pages(&db.pool).await;
    let app = storage_app(&db.pool, None).await;

    let resp = post_compaction(&app, &token).await;
    assert_eq!(
        resp.status(),
        202,
        "the compaction starts in the background"
    );
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["state"], "running");
    assert_eq!(body["kind"], "compaction");

    let done = wait_for_cleanup(&app, &token).await;
    assert_eq!(done["state"], "completed", "{done}");
    assert_eq!(done["kind"], "compaction");
    let auto_vacuum: i64 = sqlx::query_scalar("PRAGMA auto_vacuum")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(auto_vacuum, 2, "now in incremental mode");
    let (after, free) = pages(&db.pool).await;
    assert_eq!(free, 0, "the freed pages left the file");
    assert!(after * 4 < before, "{before} pages before, {after} after");

    let body: Value = test::read_body_json(get_compaction(&app, &token).await).await;
    assert_eq!(
        body["needed"], false,
        "a second compaction is never offered"
    );
}

#[cfg(feature = "sqlite")]
#[actix_web::test]
async fn a_new_database_is_never_compacted() {
    let dir = tempfile::tempdir().unwrap();
    let pool = production_sqlite(&dir.path().join("rustrak.db")).await;
    let admin = seed_user(&pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&pool, admin.id).await;
    let app = storage_app(&pool, None).await;

    let body: Value = test::read_body_json(get_compaction(&app, &token).await).await;
    assert_eq!(body["needed"], false, "it already gives space back");
    assert_eq!(post_compaction(&app, &token).await.status(), 400);
}

/// A relation's whole size on disk: heap, TOAST and indexes.
#[cfg(feature = "postgres")]
async fn total_size(pool: &DbPool, table: &str) -> i64 {
    sqlx::query_scalar("SELECT pg_total_relation_size($1::regclass)")
        .bind(table)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// The entry for `table` in a list of per-table objects.
#[cfg(feature = "postgres")]
fn entry<'a>(list: &'a Value, table: &str) -> &'a Value {
    list.as_array()
        .and_then(|l| l.iter().find(|t| t["table"] == table))
        .unwrap_or_else(|| panic!("no {table} in {list}"))
}

/// What retention leaves on Postgres: most of `events` deleted and vacuumed,
/// so the space is free inside the table but still on disk. Compacting gives
/// it back, reports the sizes it measured, and every row left reads back,
/// including the ones compressed with a dictionary.
#[cfg(feature = "postgres")]
#[actix_web::test]
async fn compacting_postgres_gives_the_space_of_deleted_rows_back() {
    use super::payload_storage_test::{event, insert_events, issue};
    use rustrak::db::payload;

    let db = TestDb::new().await;
    let pool = &db.pool;
    let admin = seed_user(pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(pool, admin.id).await;
    let project = create_test_project(pool, "bloated").await.id;
    let (issue, grouping) = issue(pool, project).await;
    insert_events(pool, project, (issue.id, grouping), 0, 500).await;
    sqlx::query("ANALYZE events").execute(pool).await.unwrap();
    assert_eq!(payload::train_due(pool).await.unwrap().len(), 1);
    insert_events(pool, project, (issue.id, grouping), 500, 4_500).await;
    // Random ids, so the rows kept are spread over the whole table, as the
    // newest rows retention keeps are among the free space it leaves.
    sqlx::query("DELETE FROM events WHERE id NOT IN (SELECT id FROM events ORDER BY id LIMIT 200)")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("VACUUM events").execute(pool).await.unwrap();
    let before = total_size(pool, "events").await;
    let app = storage_app(pool, None).await;

    let body: Value = test::read_body_json(get_compaction(&app, &token).await).await;
    assert_eq!(body["needed"], true, "{body}");
    assert_eq!(
        body["reclaimable_bytes"],
        Value::Null,
        "no estimate: {body}"
    );
    let listed = entry(&body["tables"], "events");
    assert_eq!(
        listed["table_bytes"].as_i64().unwrap() + listed["index_bytes"].as_i64().unwrap(),
        before
    );

    assert_eq!(post_compaction(&app, &token).await.status(), 202);
    let done = wait_for_cleanup(&app, &token).await;
    assert_eq!(done["state"], "completed", "{done}");
    assert_eq!(done["kind"], "compaction");
    let after = total_size(pool, "events").await;
    assert!(after * 4 < before, "{before} bytes before, {after} after");
    let reported = entry(&done["compacted"], "events");
    assert_eq!(reported["bytes_before"], before, "{done}");
    assert_eq!(reported["bytes_after"], after, "{done}");

    payload::forget_dictionaries();
    let kept: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM events")
        .fetch_all(pool)
        .await
        .unwrap();
    assert_eq!(kept.len(), 200);
    let mut with_dictionary = 0;
    for id in kept {
        let (stored, _) = crate::common::stored_payload(pool, "events", id).await;
        if payload::dictionary_id(&stored.unwrap()).unwrap().is_some() {
            with_dictionary += 1;
        }
        let req = test::TestRequest::get()
            .uri(&format!(
                "/api/projects/{project}/issues/{}/events/{id}",
                issue.id
            ))
            .insert_header(bearer(&token))
            .to_request();
        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), 200);
        let body: Value = test::read_body_json(resp).await;
        let i = usize::from_str_radix(body["data"]["event_id"].as_str().unwrap(), 16).unwrap();
        assert_eq!(body["data"], event(i));
    }
    assert!(
        with_dictionary > 100,
        "{with_dictionary} rows used the dictionary"
    );
}

/// A pooled session gives up on a locked table instead of holding its
/// connection for the whole rewrite: more reads of the table than the pool
/// has connections all fail as transient, and the pool still serves the
/// rest of the database meanwhile.
#[cfg(feature = "postgres")]
#[actix_web::test]
async fn a_pooled_session_does_not_wait_out_a_table_lock() {
    let db = TestDb::new().await;
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .acquire_timeout(std::time::Duration::from_secs(20))
        .after_connect(|conn, _| Box::pin(rustrak::db::prepare_session(conn)))
        .connect_with((*db.pool.connect_options()).clone())
        .await
        .unwrap();
    let mut rewrite = db.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE events IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *rewrite)
        .await
        .unwrap();

    let reads = futures_util::future::join_all(
        (0..6)
            .map(|_| sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM events").fetch_one(&pool)),
    );
    let reads = tokio::time::timeout(std::time::Duration::from_secs(15), reads)
        .await
        .expect("the reads waited on the lock");
    for read in reads {
        let error = rustrak::error::AppError::from(read.unwrap_err());
        assert!(error.is_transient(), "{error}");
    }
    let other: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM projects")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(other, 0);
    rewrite.rollback().await.unwrap();
}

/// A table another session is reading cannot be rewritten: the compaction
/// waits at most its lock timeout, fails saying why, and leaves the table as
/// it was. Meanwhile a second compaction is refused.
#[cfg(feature = "postgres")]
#[actix_web::test]
async fn a_compaction_that_cannot_lock_a_table_fails_and_changes_nothing() {
    let db = TestDb::new().await;
    let pool = &db.pool;
    let admin = seed_user(pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(pool, admin.id).await;
    let tables = [
        "logs",
        "events",
        "transactions",
        "spans",
        "trace_metrics",
        "uptime_checks",
        "monitor_checkins",
        "replays",
        "replay_segments",
        "replay_errors",
        "replay_clicks",
        "replay_traces",
        "replay_tags",
        "replay_urls",
    ];
    let mut before = Vec::new();
    for table in tables {
        before.push(total_size(pool, table).await);
    }
    let mut reader = pool.begin().await.unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "LOCK TABLE {} IN ACCESS SHARE MODE",
        tables.join(", ")
    )))
    .execute(&mut *reader)
    .await
    .unwrap();
    let app = storage_app(pool, None).await;

    assert_eq!(post_compaction(&app, &token).await.status(), 202);
    assert_eq!(
        post_compaction(&app, &token).await.status(),
        409,
        "one at a time"
    );
    let done = wait_for_cleanup(&app, &token).await;
    reader.rollback().await.unwrap();

    assert_eq!(done["state"], "failed", "{done}");
    let error = done["error"].as_str().unwrap();
    assert!(error.contains("lock"), "{error}");
    assert_eq!(done["compacted"], json!([]), "{done}");
    for (table, size) in tables.into_iter().zip(before) {
        assert_eq!(total_size(pool, table).await, size, "{table}");
    }
}

/// An envelope with `event_id` in its header and one item per `(type, payload)`.
#[cfg(feature = "postgres")]
fn envelope(event_id: &str, items: &[(&str, String)]) -> Vec<u8> {
    let mut out = format!("{}\n", json!({ "event_id": event_id }));
    for (ty, payload) in items {
        let mut header = json!({ "type": ty, "length": payload.len() });
        if *ty == "log" {
            header["content_type"] = json!("application/vnd.sentry.items.log+json");
        }
        out.push_str(&format!("{header}\n{payload}\n"));
    }
    out.into_bytes()
}

#[cfg(feature = "postgres")]
fn error_item(id: &str) -> (&'static str, String) {
    let event = json!({
        "event_id": id, "timestamp": 1704801600.0_f64, "platform": "python", "level": "error",
        "exception": { "values": [{ "type": "ValueError", "value": "boom" }] }
    });
    ("event", event.to_string())
}

#[cfg(feature = "postgres")]
fn transaction_item(id: &str) -> (&'static str, String) {
    let txn = json!({
        "event_id": id, "type": "transaction", "transaction": "/api/test",
        "start_timestamp": 1704801590.0_f64, "timestamp": 1704801600.0_f64,
        "spans": [{ "op": "db", "description": "SELECT 1" }]
    });
    ("transaction", txn.to_string())
}

#[cfg(feature = "postgres")]
fn span_item() -> (&'static str, String) {
    let span = json!({
        "span_id": &Uuid::new_v4().simple().to_string()[..16],
        "trace_id": Uuid::new_v4().simple().to_string(), "op": "http.client",
        "start_timestamp": 1704801590.0_f64, "timestamp": 1704801590.5_f64
    });
    ("span", span.to_string())
}

#[cfg(feature = "postgres")]
fn log_item() -> (&'static str, String) {
    let logs = json!({ "items": [{
        "timestamp": 1704801600.0_f64, "trace_id": "5b8efff798038103d269b633813fc60c",
        "level": "error", "body": "boom"
    }]});
    ("log", logs.to_string())
}

/// What an SDK gets for `body`, and how long it waited.
#[cfg(feature = "postgres")]
async fn send<S>(
    app: &S,
    project: i32,
    key: &str,
    body: Vec<u8>,
) -> (
    actix_web::http::StatusCode,
    Option<String>,
    Option<String>,
    std::time::Duration,
)
where
    S: actix_web::dev::Service<
            actix_http::Request,
            Response = actix_web::dev::ServiceResponse,
            Error = actix_web::Error,
        >,
{
    let started = std::time::Instant::now();
    let req = test::TestRequest::post()
        .uri(&format!("/api/{project}/envelope/"))
        .insert_header(("X-Sentry-Auth", format!("Sentry sentry_key={key}")))
        .insert_header(("Content-Type", "application/x-sentry-envelope"))
        .set_payload(body)
        .to_request();
    let resp = test::call_service(app, req).await;
    let header = |name| {
        resp.headers()
            .get(name)
            .map(|v| v.to_str().unwrap().to_string())
    };
    (
        resp.status(),
        header("Retry-After"),
        header("X-Sentry-Rate-Limits"),
        started.elapsed(),
    )
}

/// Starts a compaction that stops at `table`: another session reads it, so
/// the compaction queues for its lock and, queued, blocks every later query
/// on the table exactly as the rewrite itself would. Returns once it waits
/// there; committing the returned session lets it go on.
#[cfg(feature = "postgres")]
async fn compaction_stopped_at<S>(
    pool: &DbPool,
    app: &S,
    token: &str,
    table: &str,
) -> sqlx::PgConnection
where
    S: actix_web::dev::Service<
            actix_http::Request,
            Response = actix_web::dev::ServiceResponse,
            Error = actix_web::Error,
        >,
{
    use sqlx::Connection;
    let mut reader = sqlx::PgConnection::connect_with(&pool.connect_options())
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut reader).await.unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "LOCK TABLE {table} IN ACCESS SHARE MODE"
    )))
    .execute(&mut reader)
    .await
    .unwrap();
    assert_eq!(post_compaction(app, token).await.status(), 202);
    crate::common::eventually(|| async {
        let queued: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE relation = $1::regclass \
             AND mode = 'AccessExclusiveLock' AND NOT granted)",
        )
        .bind(table)
        .fetch_one(pool)
        .await
        .unwrap();
        queued.then_some(())
    })
    .await;
    reader
}

/// While the compaction rewrites `spans`, what would be written into it on
/// the request path (transactions and standalone spans) is turned away at
/// once with Relay's per-category 429, so it never queues on the lock and
/// holds the pool. Errors are spooled and stored, an envelope mixing both
/// keeps its error, logs (another table) are kept, the dashboard still
/// reads, and once the compaction is over everything is taken again.
#[cfg(feature = "postgres")]
#[actix_web::test]
async fn a_compaction_turns_away_only_what_the_table_it_rewrites_would_block() {
    let db = TestDb::new().await;
    let pool = &db.pool;
    let admin = seed_user(pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(pool, admin.id).await;
    let (project, key) = crate::common::create_ingest_project(pool, "compacting").await;
    let dir = tempfile::TempDir::new().unwrap();
    let state = crate::common::state(pool, crate::common::config_with_ingest_dir(dir.path())).await;
    let app = crate::common::app_with(&state).await;
    let mut reader = compaction_stopped_at(pool, &app, &token, "spans").await;
    // Refused at once, not after waiting on the lock to read the sizes.
    assert_eq!(post_compaction(&app, &token).await.status(), 409);

    let shed = |(status, retry_after, limits, waited): (_, Option<String>, Option<String>, _)| {
        assert_eq!(status, 429);
        assert_eq!(retry_after.as_deref(), Some("10"));
        assert_eq!(limits.as_deref(), Some("10:transaction;span:organization"));
        assert!(waited < std::time::Duration::from_secs(1), "{waited:?}");
    };
    let error = Uuid::new_v4().simple().to_string();
    let accepted = send(&app, project, &key, envelope(&error, &[error_item(&error)])).await;
    assert_eq!(accepted.0, 200);
    assert_eq!(accepted.2, None, "an error is not limited");
    let tx = Uuid::new_v4().simple().to_string();
    shed(send(&app, project, &key, envelope(&tx, &[transaction_item(&tx)])).await);
    shed(send(&app, project, &key, envelope(&tx, &[span_item()])).await);
    let mixed = Uuid::new_v4().simple().to_string();
    shed(
        send(
            &app,
            project,
            &key,
            envelope(&mixed, &[error_item(&mixed), transaction_item(&mixed)]),
        )
        .await,
    );
    let log = Uuid::new_v4().simple().to_string();
    assert_eq!(
        send(&app, project, &key, envelope(&log, &[log_item()]))
            .await
            .0,
        200,
        "logs is not being rewritten"
    );

    // Many SDKs at once: none waits on the lock, so the pool stays free for
    // a dashboard read of a table nobody rewrites.
    let started = std::time::Instant::now();
    let senders = (0..20).map(|_| {
        let id = Uuid::new_v4().simple().to_string();
        let body = envelope(&id, &[transaction_item(&id)]);
        send(&app, project, &key, body)
    });
    let read = async {
        let req = test::TestRequest::get()
            .uri(&format!("/api/projects/{project}/issues"))
            .insert_header(bearer(&token))
            .to_request();
        test::call_service(&app, req).await.status()
    };
    let (sent, read) = tokio::join!(futures_util::future::join_all(senders), read);
    assert_eq!(read, 200);
    for response in sent {
        shed(response);
    }
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );

    sqlx::query("COMMIT").execute(&mut reader).await.unwrap();
    let done = wait_for_cleanup(&app, &token).await;
    assert_eq!(done["state"], "completed", "{done}");
    entry(&done["compacted"], "spans");
    let after = Uuid::new_v4().simple().to_string();
    let accepted = send(
        &app,
        project,
        &key,
        envelope(&after, &[transaction_item(&after)]),
    )
    .await;
    assert_eq!((accepted.0.as_u16(), accepted.2), (200, None));

    crate::common::eventually(|| async {
        let events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events")
            .fetch_one(pool)
            .await
            .unwrap();
        (events == 2).then_some(())
    })
    .await;
    let stored: (Vec<Uuid>, i64) = sqlx::query_as(
        "SELECT (SELECT array_agg(event_id) FROM transactions), (SELECT COUNT(*) FROM logs)",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(stored, (vec![Uuid::parse_str(&after).unwrap()], 1));
}

/// Rewriting `logs` turns away logs only: transactions are kept.
#[cfg(feature = "postgres")]
#[actix_web::test]
async fn a_compaction_of_logs_turns_away_logs_only() {
    let db = TestDb::new().await;
    let pool = &db.pool;
    let admin = seed_user(pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(pool, admin.id).await;
    let (project, key) = crate::common::create_ingest_project(pool, "compacting").await;
    let dir = tempfile::TempDir::new().unwrap();
    let state = crate::common::state(pool, crate::common::config_with_ingest_dir(dir.path())).await;
    let app = crate::common::app_with(&state).await;
    let mut reader = compaction_stopped_at(pool, &app, &token, "logs").await;

    let id = Uuid::new_v4().simple().to_string();
    let (status, retry_after, limits, waited) =
        send(&app, project, &key, envelope(&id, &[log_item()])).await;
    assert_eq!(status, 429);
    assert_eq!(retry_after.as_deref(), Some("10"));
    assert_eq!(limits.as_deref(), Some("10:log_item:organization"));
    assert!(waited < std::time::Duration::from_secs(1), "{waited:?}");
    let tx = Uuid::new_v4().simple().to_string();
    assert_eq!(
        send(&app, project, &key, envelope(&tx, &[transaction_item(&tx)]))
            .await
            .0,
        200
    );

    sqlx::query("COMMIT").execute(&mut reader).await.unwrap();
    assert_eq!(wait_for_cleanup(&app, &token).await["state"], "completed");
    assert_eq!(
        send(&app, project, &key, envelope(&id, &[log_item()]))
            .await
            .0,
        200
    );
    let logs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM logs")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(logs, 1);
}

#[actix_web::test]
async fn compaction_is_admin_only() {
    let db = TestDb::new().await;
    let member = seed_user(&db.pool, "member@x.com", UserRole::Member).await;
    let token = token_for(&db.pool, member.id).await;
    let app = storage_app(&db.pool, None).await;

    assert_eq!(get_compaction(&app, &token).await.status(), 403);
    assert_eq!(post_compaction(&app, &token).await.status(), 403);
}

#[actix_web::test]
async fn a_compaction_needs_twice_the_live_data_free() {
    let compaction = |free| rustrak::models::Compaction {
        needed: true,
        file_bytes: 300,
        live_bytes: Some(100),
        reclaimable_bytes: Some(200),
        required_disk_bytes: 200,
        free_disk_bytes: free,
        tables: Vec::new(),
    };
    assert!(compaction(Some(200)).has_room());
    assert!(
        !compaction(Some(199)).has_room(),
        "VACUUM would fill the disk"
    );
    assert!(compaction(None).has_room(), "unmeasurable: SQLite decides");
}

/// A debug file (source map, dSYM, ProGuard...) of `project_id` last used
/// `unused_days` ago, in its own stored file. Returns its metadata id.
async fn seed_debug_file(pool: &DbPool, project_id: i32, unused_days: i64) -> Uuid {
    let checksum = format!("{}00000000", Uuid::new_v4().simple());
    let file_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO source_file (id, checksum, size, storage_path) VALUES ($1, $2, $3, $4)",
    )
    .bind(file_id)
    .bind(&checksum)
    .bind(1_024)
    .bind(&checksum)
    .execute(pool)
    .await
    .unwrap();
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO source_file_metadata (id, project_id, debug_id, file_type, file_id, last_used_at) \
         VALUES ($1, $2, $3, 'source_map', $4, $5)",
    )
    .bind(id)
    .bind(project_id)
    .bind(Uuid::new_v4())
    .bind(file_id)
    .bind(Utc::now() - chrono::Duration::days(unused_days))
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn debug_file_count(pool: &DbPool, project_id: i32) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM source_file_metadata WHERE project_id = $1")
        .bind(project_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Sentry's `sentry cleanup` deletes debug files and artifact bundles not
/// used within the window (`runner/commands/cleanup.py`); the files they
/// leave unused go with the same run.
#[actix_web::test]
async fn debug_files_unused_past_their_window_go_with_their_files() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    let default_project = create_test_project(&db.pool, "default").await.id;
    let forever = create_test_project(&db.pool, "forever").await.id;
    for project in [default_project, forever] {
        seed_debug_file(&db.pool, project, 40).await;
        seed_debug_file(&db.pool, project, 5).await;
    }
    let settings = json!({
        "defaults": {"debug_files_days": 30},
        "overrides": [
            {"project_id": forever, "events_days": null, "transactions_days": null, "logs_days": null, "debug_files_days": null}
        ],
    });
    let app = storage_app(&db.pool, None).await;

    let req = test::TestRequest::post()
        .uri("/api/storage/retention/preview")
        .insert_header(bearer(&token))
        .set_json(&settings)
        .to_request();
    let preview: Value = test::call_and_read_body_json(&app, req).await;
    assert_eq!(
        preview["debug_files"], 1,
        "the preview counts what would go"
    );
    assert_eq!(preview["debug_files_bytes"], 1_024);
    assert_eq!(
        debug_file_count(&db.pool, default_project).await,
        2,
        "and deletes nothing"
    );

    rustrak::scheduler::engine::Scheduler::update_settings(
        &db.pool,
        rustrak::scheduler::jobs::StorageCleanupJob::KEY,
        settings,
    )
    .await
    .unwrap();
    let cleanup = web::Data::new(CleanupJob::default());
    run_retention_job(&db.pool, cleanup.clone()).await;

    assert_eq!(debug_file_count(&db.pool, default_project).await, 1);
    assert_eq!(debug_file_count(&db.pool, forever).await, 2);
    assert_eq!(cleanup.status().removed.debug_files, 1);
    assert_eq!(cleanup.status().removed.source_maps, 1, "its file goes too");
}

/// Sentry renews a debug file on every lookup (`maybe_renew_artifact_bundles`):
/// one still symbolicating events never expires.
#[actix_web::test]
async fn a_lookup_keeps_a_debug_file_alive() {
    use rustrak::services::sourcemap::{DbSourceMapProvider, SourceMapProvider};

    let db = TestDb::new().await;
    let project = create_test_project(&db.pool, "used").await.id;
    let id = seed_debug_file(&db.pool, project, 40).await;
    let debug_id: Uuid =
        sqlx::query_scalar("SELECT debug_id FROM source_file_metadata WHERE id = $1")
            .bind(id)
            .fetch_one(&db.pool)
            .await
            .unwrap();

    DbSourceMapProvider::new(db.pool.clone(), test_store())
        .fetch_sourcemap(project, &debug_id.to_string(), "source_map")
        .await
        .unwrap();

    let settings = RetentionSettings {
        defaults: RetentionWindows {
            debug_files_days: Some(30),
            ..Default::default()
        },
        ..Default::default()
    };
    let removed = rustrak::services::StorageService::apply_retention_in_batches(
        &db.pool,
        &settings,
        100,
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(removed.debug_files, 0);
    assert_eq!(debug_file_count(&db.pool, project).await, 1);
}

/// Deleting now reaches debug files only when asked, with the rule the
/// scheduled cleanup uses: unused within the window, counted from the last
/// upload or use (`sentry cleanup --days N` run by hand).
#[actix_web::test]
async fn a_cleanup_now_deletes_unused_debug_files_only_when_asked() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    let project = create_test_project(&db.pool, "maps-now").await.id;
    seed_debug_file(&db.pool, project, 40).await;
    seed_debug_file(&db.pool, project, 5).await;
    let app = storage_app(&db.pool, None).await;

    for (include_debug_files, left) in [(None, 2), (Some(true), 1)] {
        let mut body = json!({
            "older_than_days": 30,
            "include_events": false,
            "include_transactions": false,
            "include_logs": false,
        });
        if let Some(include) = include_debug_files {
            body["include_debug_files"] = json!(include);
        }
        let req = test::TestRequest::post()
            .uri("/api/storage/cleanup/preview")
            .insert_header(bearer(&token))
            .set_json(&body)
            .to_request();
        let preview: Value = test::call_and_read_body_json(&app, req).await;
        assert_eq!(preview["debug_files"], 2 - left);
        assert_eq!(
            preview["debug_files_bytes"],
            1_024 * (2 - left),
            "what its file weighs"
        );

        let req = test::TestRequest::post()
            .uri("/api/storage/cleanup")
            .insert_header(bearer(&token))
            .set_json(&body)
            .to_request();
        assert_eq!(test::call_service(&app, req).await.status(), 202);
        let status = wait_for_cleanup(&app, &token).await;
        assert_eq!(status["state"], "completed");
        assert_eq!(status["removed"]["debug_files"], 2 - left);
        assert_eq!(
            status["removed"]["source_maps"],
            2 - left,
            "its file goes too"
        );
        assert_eq!(debug_file_count(&db.pool, project).await, left);
    }
}

/// A file two projects share goes once both stop using it; the retention
/// preview prices it then.
#[actix_web::test]
async fn the_retention_preview_prices_a_file_projects_share() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    let one = create_test_project(&db.pool, "one").await.id;
    let two = create_test_project(&db.pool, "two").await.id;
    let first = seed_debug_file(&db.pool, one, 40).await;
    sqlx::query(
        "INSERT INTO source_file_metadata (id, project_id, debug_id, file_type, file_id, last_used_at) \
         SELECT $1, $2, debug_id, file_type, file_id, last_used_at FROM source_file_metadata WHERE id = $3",
    )
    .bind(Uuid::new_v4())
    .bind(two)
    .bind(first)
    .execute(&db.pool)
    .await
    .unwrap();
    let app = storage_app(&db.pool, None).await;

    let req = test::TestRequest::post()
        .uri("/api/storage/retention/preview")
        .insert_header(bearer(&token))
        .set_json(json!({"defaults": {"debug_files_days": 30}, "overrides": []}))
        .to_request();
    let preview: Value = test::call_and_read_body_json(&app, req).await;

    assert_eq!(preview["debug_files"], 2);
    assert_eq!(preview["debug_files_bytes"], 1_024);
}

/// Each project's files are priced against its own window.
#[actix_web::test]
async fn the_retention_preview_prices_each_project_against_its_window() {
    let db = TestDb::new().await;
    let admin = seed_user(&db.pool, "admin@x.com", UserRole::Admin).await;
    let token = token_for(&db.pool, admin.id).await;
    let short = create_test_project(&db.pool, "short").await.id;
    let long = create_test_project(&db.pool, "long").await.id;
    seed_debug_file(&db.pool, short, 40).await;
    seed_debug_file(&db.pool, long, 40).await;
    seed_debug_file(&db.pool, long, 70).await;
    let app = storage_app(&db.pool, None).await;

    let req = test::TestRequest::post()
        .uri("/api/storage/retention/preview")
        .insert_header(bearer(&token))
        .set_json(json!({
            "defaults": {"debug_files_days": 30},
            "overrides": [{"project_id": long, "events_days": null, "transactions_days": null,
                "logs_days": null, "debug_files_days": 60}],
        }))
        .to_request();
    let preview: Value = test::call_and_read_body_json(&app, req).await;

    assert_eq!(preview["debug_files"], 2);
    assert_eq!(preview["debug_files_bytes"], 2 * 1_024);
}
