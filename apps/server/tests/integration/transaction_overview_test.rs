//! The performance overview: the whole project's figures over a window,
//! against the window just before it, and their trend.

use crate::common::TestDb;
use chrono::{Duration, Utc};
use rustrak::db::DbPool;
use rustrak::models::CreateProject;
use rustrak::services::transaction::{OverviewFilter, StatsFilter, TransactionKind};
use rustrak::services::{ProjectService, TransactionService};
use uuid::Uuid;

async fn project(pool: &DbPool) -> i32 {
    ProjectService::create(
        pool,
        CreateProject {
            name: "Perf".to_string(),
            slug: None,
            platform: None,
        },
    )
    .await
    .unwrap()
    .id
}

async fn txn(pool: &DbPool, project_id: i32, op: &str, ms: f64, status: &str, hours_ago: i64) {
    let at = Utc::now() - Duration::hours(hours_ago);
    sqlx::query(
        "INSERT INTO transactions (id, event_id, project_id, transaction_name, op, status, \
         start_timestamp, timestamp, duration_ms, environment, data) \
         VALUES ($1, $2, $3, 'name', $4, $5, $6, $6, $7, 'production', '{}')",
    )
    .bind(Uuid::new_v4())
    .bind(Uuid::new_v4())
    .bind(project_id)
    .bind(op)
    .bind(status)
    .bind(at)
    .bind(ms)
    .execute(pool)
    .await
    .unwrap();
}

fn last_day(kind: TransactionKind) -> OverviewFilter {
    OverviewFilter {
        environment: None,
        period_hours: 24,
        kind,
    }
}

#[actix_web::test]
async fn the_window_is_compared_with_the_one_before() {
    let db = TestDb::new().await;
    let p = project(&db.pool).await;
    // This window: four calls, one failed.
    for ms in [10.0, 20.0, 30.0] {
        txn(&db.pool, p, "http.server", ms, "ok", 1).await;
    }
    txn(&db.pool, p, "http.server", 40.0, "internal_error", 2).await;
    // The one before: two calls, both slow.
    txn(&db.pool, p, "http.server", 100.0, "ok", 30).await;
    txn(&db.pool, p, "http.server", 200.0, "ok", 40).await;
    // Older than both: not counted anywhere.
    txn(&db.pool, p, "http.server", 999.0, "ok", 60).await;

    let o = TransactionService::overview(&db.pool, p, &last_day(TransactionKind::All))
        .await
        .unwrap();

    assert_eq!(o.current.count, 4);
    assert_eq!(o.current.failure_rate, 0.25);
    assert_eq!(o.current.p50_ms, 25.0);
    assert_eq!(o.current.p95_ms, 38.5);
    assert_eq!(o.previous.count, 2);
    assert_eq!(o.previous.failure_rate, 0.0);
    assert_eq!(o.previous.p50_ms, 150.0);
}

#[actix_web::test]
async fn web_and_jobs_count_only_their_own_transactions() {
    let db = TestDb::new().await;
    let p = project(&db.pool).await;
    txn(&db.pool, p, "http.server", 10.0, "ok", 1).await;
    txn(&db.pool, p, "queue.process", 500.0, "ok", 1).await;
    txn(&db.pool, p, "queue.task.celery", 700.0, "internal_error", 1).await;
    txn(&db.pool, p, "ui.load", 50.0, "ok", 1).await;

    let count = |kind| {
        let pool = db.pool.clone();
        async move {
            TransactionService::overview(&pool, p, &last_day(kind))
                .await
                .unwrap()
                .current
        }
    };
    let web = count(TransactionKind::Web).await;
    assert_eq!((web.count, web.p50_ms), (1, 10.0));
    let jobs = count(TransactionKind::Jobs).await;
    assert_eq!((jobs.count, jobs.failure_rate), (2, 0.5));
    assert_eq!(count(TransactionKind::All).await.count, 4);
}

#[actix_web::test]
async fn the_trend_has_every_bucket_of_the_window_and_only_its_calls() {
    let db = TestDb::new().await;
    let p = project(&db.pool).await;
    txn(&db.pool, p, "http.server", 10.0, "ok", 1).await;
    txn(&db.pool, p, "http.server", 30.0, "internal_error", 1).await;
    txn(&db.pool, p, "http.server", 50.0, "ok", 5).await;
    // The window before: compared, never drawn.
    txn(&db.pool, p, "http.server", 99.0, "ok", 30).await;

    let o = TransactionService::overview(&db.pool, p, &last_day(TransactionKind::All))
        .await
        .unwrap();

    // Hourly buckets, from the hour 24 hours ago to the current one.
    assert_eq!(o.series.len(), 25);
    assert!(o.series.windows(2).all(|w| w[0].bucket < w[1].bucket));
    assert_eq!(o.series.iter().map(|b| b.count).sum::<i64>(), 3);
    assert_eq!(o.series.iter().map(|b| b.failures).sum::<i64>(), 1);
    let busiest = o.series.iter().max_by_key(|b| b.count).unwrap();
    assert_eq!((busiest.count, busiest.p50_ms), (2, 20.0));
}

#[actix_web::test]
async fn an_environment_counts_only_its_own_transactions() {
    let db = TestDb::new().await;
    let p = project(&db.pool).await;
    txn(&db.pool, p, "http.server", 10.0, "ok", 1).await;
    sqlx::query("UPDATE transactions SET environment = 'staging'")
        .execute(&db.pool)
        .await
        .unwrap();
    txn(&db.pool, p, "http.server", 20.0, "ok", 1).await;

    let filter = OverviewFilter {
        environment: Some("staging".to_string()),
        ..last_day(TransactionKind::All)
    };
    let o = TransactionService::overview(&db.pool, p, &filter)
        .await
        .unwrap();
    assert_eq!((o.current.count, o.current.p50_ms), (1, 10.0));

    sqlx::query("UPDATE transactions SET environment = 'production' WHERE environment IS NULL")
        .execute(&db.pool)
        .await
        .unwrap();
    let both = OverviewFilter {
        environment: Some("staging,production".to_string()),
        ..last_day(TransactionKind::All)
    };
    let o = TransactionService::overview(&db.pool, p, &both)
        .await
        .unwrap();
    assert_eq!(o.current.count, 2);
}

#[actix_web::test]
async fn the_endpoints_ranking_narrows_to_web_or_jobs() {
    let db = TestDb::new().await;
    let p = project(&db.pool).await;
    txn(&db.pool, p, "http.server", 10.0, "ok", 1).await;
    txn(&db.pool, p, "queue.process", 500.0, "ok", 1).await;

    let ops = |kind| {
        let pool = db.pool.clone();
        async move {
            let filter = StatsFilter {
                kind,
                ..Default::default()
            };
            let (rows, total) = TransactionService::stats(&pool, p, 1, 20, &filter)
                .await
                .unwrap();
            (total, rows.into_iter().map(|r| r.op).collect::<Vec<_>>())
        }
    };
    assert_eq!(
        ops(TransactionKind::Jobs).await,
        (1, vec![Some("queue.process".into())])
    );
    assert_eq!(
        ops(TransactionKind::Web).await,
        (1, vec![Some("http.server".into())])
    );
    assert_eq!(ops(TransactionKind::All).await.0, 2);
}

#[actix_web::test]
async fn the_overview_is_served_over_http_narrowed_as_asked() {
    use actix_web::test;
    let db = TestDb::new().await;
    let token = crate::common::create_test_token(&db.pool).await;
    let p = project(&db.pool).await;
    txn(&db.pool, p, "http.server", 10.0, "ok", 1).await;
    txn(&db.pool, p, "queue.process", 500.0, "ok", 30).await;
    let app = crate::common::app(&db.pool).await;

    let req = test::TestRequest::get()
        .uri(&format!(
            "/api/projects/{p}/transactions/overview?period=24h&kind=jobs"
        ))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = test::read_body_json(resp).await;
    assert_eq!(body["current"]["count"], 0);
    assert_eq!(body["previous"]["count"], 1);
    assert_eq!(body["series"].as_array().unwrap().len(), 25);
}
