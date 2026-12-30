//! Where an endpoint's time goes: database, outgoing HTTP, cache, templates
//! and its own code, from the spans of its transactions.

use crate::common::TestDb;
use chrono::Utc;
use rustrak::db::DbPool;
use rustrak::digest::processors::{ProcessorCtx, TransactionProcessor};
use rustrak::models::CreateProject;
use rustrak::services::transaction::StatsFilter;
use rustrak::services::{ProjectService, TransactionService};
use serde_json::json;
use uuid::Uuid;

async fn project(pool: &DbPool) -> i32 {
    ProjectService::create(
        pool,
        CreateProject {
            name: "Breakdown".to_string(),
            slug: None,
            platform: None,
        },
    )
    .await
    .unwrap()
    .id
}

/// A `GET /checkout` of `ms`, ending an hour ago, with one span per
/// `(op, from_ms, to_ms)` measured from its start.
async fn send(pool: &DbPool, project_id: i32, ms: f64, spans: &[(&str, f64, f64)]) {
    let start = (Utc::now().timestamp() - 3600) as f64;
    let spans: Vec<_> = spans
        .iter()
        .enumerate()
        .map(|(i, (op, from, to))| {
            json!({
                "span_id": format!("{:016x}", i + 1),
                "parent_span_id": "bbbbbbbbbbbbbbbb",
                "trace_id": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "op": op,
                "description": "x",
                "start_timestamp": start + from / 1000.0,
                "timestamp": start + to / 1000.0,
            })
        })
        .collect();
    let payload = json!({
        "event_id": Uuid::new_v4().simple().to_string(),
        "type": "transaction",
        "transaction": "GET /checkout",
        "start_timestamp": start,
        "timestamp": start + ms / 1000.0,
        "contexts": { "trace": {
            "trace_id": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "span_id": "bbbbbbbbbbbbbbbb",
            "op": "http.server",
        } },
        "spans": spans,
    });
    let ctx = ProcessorCtx {
        pool: pool.clone(),
        project_id,
        event_id: Uuid::new_v4(),
        ingested_at: Utc::now(),
        remote_addr: None,
        keep_ai_spans: true,
        scrub: Default::default(),
    };
    TransactionProcessor
        .process(
            bytes::Bytes::from(serde_json::to_vec(&payload).unwrap()),
            &ctx,
        )
        .await
        .unwrap();
}

fn window() -> StatsFilter {
    StatsFilter {
        period_hours: Some(24),
        ..Default::default()
    }
}

#[actix_web::test]
async fn an_endpoints_time_splits_by_what_its_spans_do() {
    let db = TestDb::new().await;
    let p = project(&db.pool).await;
    send(
        &db.pool,
        p,
        1000.0,
        &[
            // Two queries at once count their overlap once: 150 ms.
            ("db", 0.0, 100.0),
            ("db.sql.query", 50.0, 150.0),
            ("http.client", 200.0, 500.0),
            ("cache.get", 600.0, 610.0),
            ("template.render", 700.0, 800.0),
            // Its own code, under none of those: counted as the app's.
            ("function", 900.0, 950.0),
        ],
    )
    .await;
    // A second call with nothing but its own code.
    send(&db.pool, p, 200.0, &[]).await;

    let b =
        TransactionService::breakdown(&db.pool, p, "GET /checkout", Some("http.server"), &window())
            .await
            .unwrap();

    assert_eq!(b.sampled, 2);
    // Averages over both calls.
    assert_eq!(b.avg_ms, 600.0);
    assert_eq!(b.db_ms, 75.0);
    assert_eq!(b.http_ms, 150.0);
    assert_eq!(b.cache_ms, 5.0);
    assert_eq!(b.template_ms, 50.0);
    assert_eq!(b.app_ms, (440.0 + 200.0) / 2.0);
}

#[actix_web::test]
async fn a_controller_action_span_is_the_apps_own_time_not_rendering() {
    let db = TestDb::new().await;
    let p = project(&db.pool).await;
    // Rails names the whole action `view.process_action.action_controller`
    // and Django its view function `view.render`: neither is a template.
    send(
        &db.pool,
        p,
        1000.0,
        &[
            ("view.process_action.action_controller", 0.0, 1000.0),
            ("template.render", 100.0, 300.0),
        ],
    )
    .await;

    let b =
        TransactionService::breakdown(&db.pool, p, "GET /checkout", Some("http.server"), &window())
            .await
            .unwrap();

    assert_eq!((b.template_ms, b.app_ms), (200.0, 800.0));
}

#[actix_web::test]
async fn several_environments_each_count() {
    let db = TestDb::new().await;
    let p = project(&db.pool).await;
    send(&db.pool, p, 100.0, &[("db", 0.0, 40.0)]).await;
    sqlx::query("UPDATE transactions SET environment = 'staging'")
        .execute(&db.pool)
        .await
        .unwrap();
    send(&db.pool, p, 100.0, &[("db", 0.0, 20.0)]).await;
    sqlx::query(
        "UPDATE transactions SET environment = 'production' WHERE environment <> 'staging'",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    let only = |environment: &str| StatsFilter {
        environment: Some(environment.to_string()),
        ..window()
    };

    let both = TransactionService::breakdown(
        &db.pool,
        p,
        "GET /checkout",
        Some("http.server"),
        &only("staging,production"),
    )
    .await
    .unwrap();
    let staging = TransactionService::breakdown(
        &db.pool,
        p,
        "GET /checkout",
        Some("http.server"),
        &only("staging"),
    )
    .await
    .unwrap();

    assert_eq!((both.sampled, both.db_ms), (2, 30.0));
    assert_eq!((staging.sampled, staging.db_ms), (1, 40.0));
}

#[actix_web::test]
async fn an_endpoint_with_no_calls_in_the_window_has_nothing_sampled() {
    let db = TestDb::new().await;
    let p = project(&db.pool).await;
    let b = TransactionService::breakdown(&db.pool, p, "GET /nothing", None, &window())
        .await
        .unwrap();
    assert_eq!((b.sampled, b.avg_ms, b.app_ms), (0, 0.0, 0.0));
}

#[actix_web::test]
async fn the_breakdown_is_served_over_http() {
    use actix_web::test;
    let db = TestDb::new().await;
    let token = crate::common::create_test_token(&db.pool).await;
    let p = project(&db.pool).await;
    send(&db.pool, p, 100.0, &[("db", 0.0, 40.0)]).await;
    let app = crate::common::app(&db.pool).await;
    let req = test::TestRequest::get()
        .uri(&format!(
            "/api/projects/{p}/transactions/stats/group/breakdown?name=GET%20%2Fcheckout&op=http.server&period=24h"
        ))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = test::read_body_json(resp).await;
    assert_eq!(body["db_ms"].as_f64(), Some(40.0));
    // A transaction's own timestamps are kept to the microsecond, cut, not
    // rounded: `start + 0.1` reads back a microsecond short.
    assert!((body["app_ms"].as_f64().unwrap() - 60.0).abs() < 0.01);
}

/// Random ids scatter every insert over the primary-key index: a 50-span
/// transaction dirtied about 60 more pages than with ids that follow time.
#[actix_web::test]
async fn transactions_and_spans_get_time_ordered_ids() {
    let db = TestDb::new().await;
    let p = project(&db.pool).await;
    send(&db.pool, p, 100.0, &[("db", 0.0, 10.0), ("db", 10.0, 20.0)]).await;

    let ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM spans UNION ALL SELECT id FROM transactions")
            .fetch_all(&db.pool)
            .await
            .unwrap();
    assert_eq!(ids.len(), 3);
    for id in ids {
        assert_eq!(id.get_version_num(), 7, "{id}");
    }
}
