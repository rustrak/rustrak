//! The performance overview and the slow queries over HTTP, on transactions
//! stored the way an SDK's are: through the transaction processor, so a
//! statement is kept in its span's row on first sight and by reference after.

use crate::common::{create_test_project, create_test_token, TestDb};
use actix_web::test;
use chrono::{Duration, DurationRound, Utc};
use rustrak::db::DbPool;
use rustrak::digest::processors::{ProcessorCtx, TransactionProcessor};
use rustrak::models::rbac::{Action, Resource};
use rustrak::models::{Permission, UserRole};
use rustrak::services::performance::query_id;
use rustrak::services::RoleService;
use serde_json::{json, Value};
use uuid::Uuid;

/// Long enough to be stored apart from its span once seen twice.
const BY_AUTHOR: &str =
    r#"SELECT "posts".* FROM "posts" WHERE "posts"."author_id" = 42 AND "posts"."state" = 'draft'"#;
const BY_AUTHOR_SHAPE: &str =
    r#"SELECT "posts".* FROM "posts" WHERE "posts"."author_id" = ? AND "posts"."state" = ?"#;

/// A span of a transaction: (op, description, start and end in ms from the
/// transaction's start).
type Span<'a> = (&'a str, &'a str, f64, f64);

/// Stores a transaction of `duration_ms` that ended a minute ago.
async fn store(
    pool: &DbPool,
    project_id: i32,
    name: &str,
    op: &str,
    environment: &str,
    duration_ms: f64,
    spans: &[Span<'_>],
) {
    let end = Utc::now().timestamp_micros() as f64 / 1e6 - 60.0;
    let start = end - duration_ms / 1000.0;
    let trace_id = Uuid::new_v4().simple().to_string();
    let spans: Vec<Value> = spans
        .iter()
        .enumerate()
        .map(|(i, (op, description, from, to))| {
            json!({
                "span_id": format!("{:016x}", i + 1),
                "parent_span_id": "aaaaaaaaaaaaaaaa",
                "trace_id": trace_id,
                "op": op,
                "description": description,
                "start_timestamp": start + from / 1000.0,
                "timestamp": start + to / 1000.0,
            })
        })
        .collect();
    let payload = json!({
        "event_id": Uuid::new_v4().simple().to_string(),
        "type": "transaction",
        "transaction": name,
        "start_timestamp": start,
        "timestamp": end,
        "platform": "ruby",
        "environment": environment,
        "contexts": { "trace": {
            "trace_id": trace_id, "span_id": "aaaaaaaaaaaaaaaa", "op": op, "status": "ok"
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
    };
    TransactionProcessor
        .process(
            bytes::Bytes::from(serde_json::to_vec(&payload).unwrap()),
            &ctx,
        )
        .await
        .expect("transaction stored");
}

/// Three page views and a job running the same statement with other values,
/// a staging page, and a page with no database at all.
async fn seed(pool: &DbPool) -> i32 {
    let project = create_test_project(pool, "Performance").await.id;
    let other_value = BY_AUTHOR.replace("42", "-7");
    for (value, ms) in [
        (BY_AUTHOR, 10.0),
        (BY_AUTHOR, 30.0),
        (other_value.as_str(), 20.0),
    ] {
        store(
            pool,
            project,
            "GET /search",
            "http.server",
            "production",
            200.0,
            &[
                ("view.process_action.action_controller", "index", 0.0, 190.0),
                ("db.sql.active_record", value, 10.0, 10.0 + ms),
                ("db.sql.active_record", "SELECT 1", 50.0, 52.0),
                (
                    "template.render_template.action_view",
                    "index.html.erb",
                    60.0,
                    160.0,
                ),
            ],
        )
        .await;
    }
    store(
        pool,
        project,
        "ReportJob",
        "queue.active_job",
        "production",
        1000.0,
        &[
            ("db.sql.active_record", BY_AUTHOR, 0.0, 100.0),
            ("db.sql.active_record", BY_AUTHOR, 200.0, 240.0),
            ("http.client", "GET https://example.com", 300.0, 800.0),
        ],
    )
    .await;
    store(
        pool,
        project,
        "GET /search",
        "http.server",
        "staging",
        100.0,
        &[("db.sql.active_record", BY_AUTHOR, 0.0, 5.0)],
    )
    .await;
    store(
        pool,
        project,
        "GET /health",
        "http.server",
        "production",
        4.0,
        &[],
    )
    .await;
    project
}

async fn get(pool: &DbPool, uri: &str) -> (u16, Value) {
    let token = create_test_token(pool).await;
    get_as(pool, uri, &token).await
}

async fn get_as(pool: &DbPool, uri: &str, token: &str) -> (u16, Value) {
    let app = crate::common::app(pool).await;
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(uri)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .to_request(),
    )
    .await;
    let status = resp.status().as_u16();
    let body = test::read_body(resp).await;
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

fn close(actual: &Value, expected: f64) -> bool {
    actual.as_f64().is_some_and(|a| (a - expected).abs() < 0.01)
}

#[actix_web::test]
async fn statements_with_other_values_are_one_query_however_they_are_stored() {
    let db = TestDb::new().await;
    let p = seed(&db.pool).await;

    // The statement sent again is read from `span_descriptions`, the one
    // with other values from its own row: both forms are in play.
    let stored: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM spans WHERE project_id = $1 AND description_id IS NOT NULL",
    )
    .bind(p)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!(stored > 0, "no description was stored apart");

    let (status, body) = get(
        &db.pool,
        &format!("/api/projects/{p}/performance/queries?period=24h"),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["total_count"], 2);
    let top = &body["items"][0];
    assert_eq!(top["query"], BY_AUTHOR_SHAPE);
    assert_eq!(top["id"], query_id(BY_AUTHOR_SHAPE));
    assert_eq!(top["op"], "db.sql.active_record");
    // 3 page views, 2 calls in the job and 1 on staging.
    assert_eq!(top["calls"], 6);
    assert!(close(
        &top["total_ms"],
        10.0 + 30.0 + 20.0 + 100.0 + 40.0 + 5.0
    ));
    assert!(close(&top["max_ms"], 100.0));
    // Of 205 ms in that statement and 6 in `SELECT 1`.
    assert!(close(&top["impact"], 205.0 / 211.0));
    assert_eq!(body["items"][1]["query"], "SELECT ?");

    // By calls, then the one search narrows to.
    let (_, by_calls) = get(
        &db.pool,
        &format!("/api/projects/{p}/performance/queries?period=24h&sort=throughput&query=posts"),
    )
    .await;
    assert_eq!(by_calls["total_count"], 1);
    assert_eq!(by_calls["items"][0]["query"], BY_AUTHOR_SHAPE);
}

#[actix_web::test]
async fn the_environment_narrows_queries_through_their_transaction() {
    let db = TestDb::new().await;
    let p = seed(&db.pool).await;

    let (_, body) = get(
        &db.pool,
        &format!("/api/projects/{p}/performance/queries?period=24h&environment=staging"),
    )
    .await;
    assert_eq!(body["total_count"], 1);
    assert_eq!(body["items"][0]["calls"], 1);
    assert!(close(&body["items"][0]["impact"], 1.0));

    // Several, comma-separated, are any of them.
    let (_, both) = get(
        &db.pool,
        &format!("/api/projects/{p}/performance/queries?period=24h&environment=staging,production"),
    )
    .await;
    assert_eq!(both["items"][0]["calls"], 6);
}

#[actix_web::test]
async fn a_query_page_shows_where_it_runs_and_its_slowest_calls() {
    let db = TestDb::new().await;
    let p = seed(&db.pool).await;
    let id = query_id(BY_AUTHOR_SHAPE);

    let (status, body) = get(
        &db.pool,
        &format!("/api/projects/{p}/performance/queries/{id}?period=24h&environment=production"),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["summary"]["calls"], 5);
    assert!(close(&body["summary"]["total_ms"], 200.0));
    assert!(close(&body["p50_ms"], 30.0));
    // The slowest call's statement, values and all.
    assert_eq!(body["sample"], BY_AUTHOR);

    let endpoints = body["endpoints"].as_array().unwrap();
    assert_eq!(endpoints.len(), 2);
    assert_eq!(endpoints[0]["transaction_name"], "ReportJob");
    assert_eq!(endpoints[0]["op"], "queue.active_job");
    assert_eq!(endpoints[0]["calls"], 2);
    assert_eq!(endpoints[0]["transactions"], 1);
    assert!(close(&endpoints[0]["share"], 140.0 / 200.0));
    assert_eq!(endpoints[1]["transaction_name"], "GET /search");
    assert_eq!(endpoints[1]["transactions"], 3);

    let samples = body["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 5);
    assert!(close(&samples[0]["duration_ms"], 100.0));
    assert_eq!(samples[0]["transaction_name"], "ReportJob");
    assert!(samples[0]["transaction_id"].is_string());

    let calls: i64 = body["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["calls"].as_i64().unwrap())
        .sum();
    assert_eq!(calls, 5);

    let (status, _) = get(
        &db.pool,
        &format!("/api/projects/{p}/performance/queries/0000000000000000?period=24h"),
    )
    .await;
    assert_eq!(status, 404);

    // A statement that is only a comment has no shape: the list leaves it
    // out, and it has no page.
    let comment = [("db.sql.active_record", "/* ping */", 0.0, 10.0)];
    store(
        &db.pool,
        p,
        "GET /up",
        "http.server",
        "staging",
        20.0,
        &comment,
    )
    .await;
    let id = query_id("");
    let (status, _) = get(
        &db.pool,
        &format!("/api/projects/{p}/performance/queries/{id}?period=24h"),
    )
    .await;
    assert_eq!(status, 404);
}

#[actix_web::test]
async fn the_overview_counts_the_window_and_splits_web_from_jobs() {
    let db = TestDb::new().await;
    let p = seed(&db.pool).await;

    let (status, body) = get(
        &db.pool,
        &format!("/api/projects/{p}/performance?period=24h"),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["current"]["count"], 6);
    assert_eq!(body["current"]["failures"], 0);
    assert_eq!(body["previous"]["count"], 0);
    assert_eq!(body["points"].as_array().unwrap().len(), 25);

    let (_, jobs) = get(
        &db.pool,
        &format!("/api/projects/{p}/performance?period=24h&kind=background"),
    )
    .await;
    assert_eq!(jobs["current"]["count"], 1);
    assert!(close(&jobs["current"]["p50_ms"], 1000.0));

    let (_, web) = get(
        &db.pool,
        &format!("/api/projects/{p}/performance?period=24h&kind=web&environment=production"),
    )
    .await;
    assert_eq!(web["current"]["count"], 4);

    let (_, both) = get(
        &db.pool,
        &format!(
            "/api/projects/{p}/performance?period=24h&kind=web&environment=staging,production"
        ),
    )
    .await;
    assert_eq!(both["current"]["count"], 5);

    // 90 days have no window before them within the 90 days kept.
    let (_, wide) = get(
        &db.pool,
        &format!("/api/projects/{p}/performance?period=90d"),
    )
    .await;
    assert!(wide["previous"].is_null());

    // The endpoint list takes the same split.
    let (_, endpoints) = get(
        &db.pool,
        &format!("/api/projects/{p}/transactions/stats?period=24h&kind=background"),
    )
    .await;
    assert_eq!(endpoints["total_count"], 1);
    assert_eq!(endpoints["items"][0]["transaction_name"], "ReportJob");
    assert!(close(&endpoints["items"][0]["time_share"], 1.0));
}

/// The job: two queries (140 ms) and a request (500 ms) in 1000 ms. A page:
/// its query, `SELECT 1`, and the template around neither of them (100 ms).
#[actix_web::test]
async fn the_breakdown_splits_time_by_what_ran() {
    let db = TestDb::new().await;
    let p = seed(&db.pool).await;

    let (status, jobs) = get(
        &db.pool,
        &format!("/api/projects/{p}/performance/breakdown?period=24h&kind=background"),
    )
    .await;
    assert_eq!(status, 200, "{jobs}");
    assert_eq!(jobs["count"], 1);
    assert_eq!(jobs["sampled"], 1);
    let time = &jobs["time"];
    assert!(close(&time["database_ms"], 140.0), "{time}");
    assert!(close(&time["http_ms"], 500.0), "{time}");
    assert!(close(&time["other_ms"], 360.0), "{time}");

    let (_, pages) = get(
        &db.pool,
        &format!(
            "/api/projects/{p}/performance/breakdown?period=24h&kind=web&environment=production"
        ),
    )
    .await;
    assert_eq!(pages["count"], 4);
    let time = &pages["time"];
    // 10 + 30 + 20 for the statement and 3 × 2 for `SELECT 1`.
    assert!(close(&time["database_ms"], 66.0), "{time}");
    assert!(close(&time["view_ms"], 300.0), "{time}");
    // 3 × 200 + 4 ms in all.
    assert!(close(&time["other_ms"], 604.0 - 66.0 - 300.0), "{time}");
    let points: i64 = pages["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["count"].as_i64().unwrap())
        .sum();
    assert_eq!(points, 4);
}

/// A transaction from a clock running ahead counts in the current bucket,
/// as the overview and the endpoint page count it; one from hours ago stays
/// in its own.
#[actix_web::test]
async fn the_breakdown_counts_a_clock_running_ahead_in_the_current_bucket() {
    let db = TestDb::new().await;
    let p = create_test_project(&db.pool, "Ahead").await.id;
    let now = Utc::now();
    for (name, at) in [
        ("GET /ahead", now + Duration::hours(2)),
        ("GET /before", now - Duration::hours(3)),
    ] {
        store(&db.pool, p, name, "http.server", "production", 50.0, &[]).await;
        sqlx::query("UPDATE transactions SET timestamp = $1 WHERE transaction_name = $2")
            .bind(at)
            .bind(name)
            .execute(&db.pool)
            .await
            .unwrap();
    }

    let (_, overview) = get(
        &db.pool,
        &format!("/api/projects/{p}/performance?period=24h"),
    )
    .await;
    assert_eq!(overview["current"]["count"], 2);
    let (status, breakdown) = get(
        &db.pool,
        &format!("/api/projects/{p}/performance/breakdown?period=24h"),
    )
    .await;
    assert_eq!(status, 200, "{breakdown}");
    assert_eq!(breakdown["count"], 2, "{breakdown}");
    // Hourly buckets: the current one, and the older transaction's own,
    // found by its hour since the read's clock is later than the test's.
    let points = breakdown["points"].as_array().unwrap();
    assert_eq!(points[points.len() - 1]["count"], 1, "{points:?}");
    let hour = (now - Duration::hours(3))
        .duration_trunc(Duration::hours(1))
        .unwrap();
    let before = points
        .iter()
        .find(|p| p["bucket"].as_str().unwrap().parse() == Ok(hour))
        .unwrap();
    assert_eq!(before["count"], 1, "{points:?}");
}

/// Over 90 days a daily bucket reads 21 of its transactions (2000 / 91
/// buckets): 50 alike are split as the ones read are, sampled or not.
#[actix_web::test]
async fn the_breakdown_scales_a_buckets_sample_to_all_of_it() {
    let db = TestDb::new().await;
    let p = create_test_project(&db.pool, "Busy").await.id;
    for _ in 0..50 {
        store(
            &db.pool,
            p,
            "GET /busy",
            "http.server",
            "production",
            100.0,
            &[("db.sql.active_record", "SELECT 1", 0.0, 40.0)],
        )
        .await;
    }

    let (status, breakdown) = get(
        &db.pool,
        &format!("/api/projects/{p}/performance/breakdown?period=90d"),
    )
    .await;
    assert_eq!(status, 200, "{breakdown}");
    assert_eq!(breakdown["count"], 50);
    assert!(breakdown["sampled"].as_i64().unwrap() < 50, "{breakdown}");
    // Timestamps in seconds as floats: within a millisecond in all.
    let time = &breakdown["time"];
    let ms = |key: &str| time[key].as_f64().unwrap();
    assert!((ms("database_ms") - 2000.0).abs() < 1.0, "{time}");
    assert!((ms("other_ms") - 3000.0).abs() < 1.0, "{time}");
}

/// The same check as every other performance read: no permission on the
/// project, 403; not in it at all, 404.
#[actix_web::test]
async fn the_pages_need_performance_read_on_the_project() {
    let db = TestDb::new().await;
    let p = seed(&db.pool).await;

    let issues_only = RoleService::create(
        &db.pool,
        "Issues only",
        "",
        vec![Permission {
            resource: Resource::Issues,
            action: Action::Read,
        }],
        vec![],
    )
    .await
    .unwrap();
    let reader = crate::common::seed_user(&db.pool, "reader@example.com", UserRole::Member).await;
    RoleService::assign(&db.pool, reader.id, issues_only.id, Some(p))
        .await
        .unwrap();
    let reader = crate::common::token_for(&db.pool, reader.id).await;
    let stranger =
        crate::common::seed_user(&db.pool, "stranger@example.com", UserRole::Member).await;
    let stranger = crate::common::token_for(&db.pool, stranger.id).await;

    let id = query_id(BY_AUTHOR_SHAPE);
    for uri in [
        format!("/api/projects/{p}/performance"),
        format!("/api/projects/{p}/performance/breakdown"),
        format!("/api/projects/{p}/performance/queries"),
        format!("/api/projects/{p}/performance/queries/{id}"),
    ] {
        assert_eq!(get_as(&db.pool, &uri, &reader).await.0, 403, "{uri}");
        assert_eq!(get_as(&db.pool, &uri, &stranger).await.0, 404, "{uri}");
    }
}
