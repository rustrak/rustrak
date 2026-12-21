//! The Queries tab: the database spans of a window grouped by the shape of
//! their query, ranked by their share of the time spent in the database.

use crate::common::TestDb;
use chrono::{Duration, Utc};
use rustrak::db::DbPool;
use rustrak::digest::processors::{ProcessorCtx, TransactionProcessor};
use rustrak::models::CreateProject;
use rustrak::pagination::SortOrder;
use rustrak::services::ProjectService;
use rustrak::services::queries::{QueriesFilter, QueryService, QuerySort};
use serde_json::json;
use uuid::Uuid;

async fn project(pool: &DbPool) -> i32 {
    ProjectService::create(
        pool,
        CreateProject {
            name: "Queries".to_string(),
            slug: None,
            platform: None,
        },
    )
    .await
    .unwrap()
    .id
}

/// A transaction `hours_ago`, with one span per `(op, description, ms)`.
async fn send(
    pool: &DbPool,
    project_id: i32,
    name: &str,
    hours_ago: i64,
    spans: &[(&str, &str, f64)],
) {
    send_in(pool, project_id, name, "production", hours_ago, spans).await
}

async fn send_in(
    pool: &DbPool,
    project_id: i32,
    name: &str,
    environment: &str,
    hours_ago: i64,
    spans: &[(&str, &str, f64)],
) {
    let end = (Utc::now() - Duration::hours(hours_ago)).timestamp_millis() as f64 / 1000.0;
    let start = end - 1.0;
    let spans: Vec<_> = spans
        .iter()
        .enumerate()
        .map(|(i, (op, description, ms))| {
            json!({
                "span_id": format!("{:016x}", i + 1),
                "parent_span_id": "bbbbbbbbbbbbbbbb",
                "trace_id": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "op": op,
                "description": description,
                "start_timestamp": start,
                "timestamp": start + ms / 1000.0,
            })
        })
        .collect();
    let payload = json!({
        "event_id": Uuid::new_v4().simple().to_string(),
        "type": "transaction",
        "transaction": name,
        "start_timestamp": start,
        "timestamp": end,
        "environment": environment,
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

fn last_day() -> QueriesFilter {
    QueriesFilter {
        environment: None,
        period_hours: 24,
        query: None,
        sort: QuerySort::default(),
        order: SortOrder::Desc,
    }
}

#[actix_web::test]
async fn database_spans_group_by_shape_most_database_time_first() {
    let db = TestDb::new().await;
    let p = project(&db.pool).await;
    send(
        &db.pool,
        p,
        "GET /users",
        1,
        &[
            ("db", "SELECT * FROM users WHERE id = 1", 10.0),
            ("db", "SELECT * FROM users WHERE id = 2", 30.0),
            ("db.sql.query", "SELECT * FROM orders WHERE id = $1", 100.0),
            // Not a database query, and not SQL.
            (
                "http.client",
                "GET https://api.example.com/users?id=1",
                500.0,
            ),
            ("db.redis", "GET session:42", 5.0),
            ("db", "BEGIN", 1.0),
        ],
    )
    .await;

    let (rows, total) = QueryService::list(&db.pool, p, 1, 20, &last_day())
        .await
        .unwrap();

    assert_eq!(total, 3);
    let shapes: Vec<_> = rows.iter().map(|r| r.shape.as_str()).collect();
    assert_eq!(
        shapes,
        [
            "SELECT * FROM orders WHERE id = %s",
            "SELECT * FROM users WHERE id = %s",
            "BEGIN",
        ]
    );
    let users = &rows[1];
    assert_eq!(
        (users.count, users.total_ms, users.avg_ms, users.max_ms),
        (2, 40.0, 20.0, 30.0)
    );
    assert!((rows[0].time_share - 100.0 / 141.0).abs() < 1e-9);
    assert_ne!(rows[0].group, rows[1].group);
}

#[actix_web::test]
async fn the_window_environment_and_search_narrow_the_queries() {
    let db = TestDb::new().await;
    let p = project(&db.pool).await;
    let users = ("db", "SELECT * FROM users WHERE id = 1", 10.0);
    let orders = ("db", "SELECT * FROM orders WHERE id = 1", 10.0);
    send(&db.pool, p, "GET /a", 1, &[users]).await;
    send(&db.pool, p, "GET /b", 30, &[orders]).await;
    send_in(&db.pool, p, "GET /c", "staging", 1, &[orders]).await;

    let shapes = |filter: QueriesFilter| {
        let pool = db.pool.clone();
        async move {
            let (rows, _) = QueryService::list(&pool, p, 1, 20, &filter).await.unwrap();
            rows.into_iter().map(|r| r.shape).collect::<Vec<_>>()
        }
    };
    // Last day: the orders query ran in staging only.
    assert_eq!(shapes(last_day()).await.len(), 2);
    let production = QueriesFilter {
        environment: Some("production".into()),
        ..last_day()
    };
    assert_eq!(
        shapes(production).await,
        ["SELECT * FROM users WHERE id = %s"]
    );
    let both = QueriesFilter {
        environment: Some("staging,production".into()),
        ..last_day()
    };
    assert_eq!(shapes(both).await.len(), 2);
    let searched = QueriesFilter {
        query: Some("ORDERS".into()),
        ..last_day()
    };
    assert_eq!(
        shapes(searched).await,
        ["SELECT * FROM orders WHERE id = %s"]
    );
}

/// A transaction with database spans that carry span data.
async fn send_with_data(pool: &DbPool, project_id: i32, data: serde_json::Value, queries: &[&str]) {
    let end = Utc::now().timestamp_millis() as f64 / 1000.0 - 60.0;
    let spans: Vec<_> = queries
        .iter()
        .enumerate()
        .map(|(i, q)| {
            json!({
                "span_id": format!("{:016x}", i + 1),
                "parent_span_id": "bbbbbbbbbbbbbbbb",
                "trace_id": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "op": "db",
                "description": q,
                "start_timestamp": end - 0.5,
                "timestamp": end - 0.4,
                "data": data,
            })
        })
        .collect();
    let payload = json!({
        "event_id": Uuid::new_v4().simple().to_string(),
        "type": "transaction",
        "transaction": "GET /data",
        "start_timestamp": end - 1.0,
        "timestamp": end,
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

#[actix_web::test]
async fn a_span_with_no_duration_is_left_out_of_the_list() {
    let db = TestDb::new().await;
    let p = project(&db.pool).await;
    send(
        &db.pool,
        p,
        "GET /a",
        1,
        &[
            ("db", "SELECT * FROM users WHERE id = 1", 10.0),
            ("db", "SELECT * FROM orders WHERE id = 1", 10.0),
        ],
    )
    .await;
    // A span stored with no end has no duration; its query alone in its group.
    sqlx::query("UPDATE spans SET duration_ms = NULL WHERE description LIKE '%orders%'")
        .execute(&db.pool)
        .await
        .unwrap();

    let (rows, total) = QueryService::list(&db.pool, p, 1, 20, &last_day())
        .await
        .unwrap();

    assert_eq!(total, 1);
    assert_eq!(rows[0].shape, "SELECT * FROM users WHERE id = %s");
}

#[actix_web::test]
async fn the_newer_db_system_name_reads_as_db_system() {
    let db = TestDb::new().await;
    let p = project(&db.pool).await;
    // A double-quoted string is a value in MySQL only.
    send_with_data(
        &db.pool,
        p,
        json!({ "db.system.name": "mysql" }),
        &[
            r#"SELECT * FROM users WHERE name = "alice""#,
            r#"SELECT * FROM users WHERE name = "bob""#,
        ],
    )
    .await;

    let (_, total) = QueryService::list(&db.pool, p, 1, 20, &last_day())
        .await
        .unwrap();

    assert_eq!(total, 1);
}

#[actix_web::test]
async fn a_transaction_of_many_new_shapes_is_stored_whole() {
    let db = TestDb::new().await;
    let p = project(&db.pool).await;
    // More shapes than one statement can bind on SQLite.
    let queries: Vec<String> = (0..11_000)
        .map(|i| format!("SELECT * FROM t{i} WHERE id = 1"))
        .collect();
    let queries: Vec<&str> = queries.iter().map(String::as_str).collect();
    send_with_data(&db.pool, p, json!({}), &queries).await;

    let (_, total) = QueryService::list(&db.pool, p, 1, 20, &last_day())
        .await
        .unwrap();

    assert_eq!(total, 11_000);
}

#[actix_web::test]
async fn the_queries_rank_by_the_sort_asked_for() {
    let db = TestDb::new().await;
    let p = project(&db.pool).await;
    // Often and fast against once and slow.
    let often = ("db", "SELECT * FROM users WHERE id = 1", 30.0);
    send(&db.pool, p, "GET /a", 1, &[often, often, often, often]).await;
    send(
        &db.pool,
        p,
        "GET /b",
        1,
        &[("db", "SELECT * FROM orders WHERE id = 1", 100.0)],
    )
    .await;
    let first = |sort: QuerySort, order: SortOrder| {
        let pool = db.pool.clone();
        async move {
            let filter = QueriesFilter {
                sort,
                order,
                ..last_day()
            };
            let (rows, _) = QueryService::list(&pool, p, 1, 20, &filter).await.unwrap();
            rows[0].shape.clone()
        }
    };
    let users = "SELECT * FROM users WHERE id = %s";
    let orders = "SELECT * FROM orders WHERE id = %s";

    assert_eq!(first(QuerySort::TimeSpent, SortOrder::Desc).await, users);
    assert_eq!(first(QuerySort::Count, SortOrder::Desc).await, users);
    assert_eq!(first(QuerySort::Avg, SortOrder::Desc).await, orders);
    assert_eq!(first(QuerySort::Max, SortOrder::Desc).await, orders);
    // Ascending turns each ranking round.
    assert_eq!(first(QuerySort::TimeSpent, SortOrder::Asc).await, orders);
    assert_eq!(first(QuerySort::Count, SortOrder::Asc).await, orders);
    assert_eq!(first(QuerySort::Avg, SortOrder::Asc).await, users);
    assert_eq!(first(QuerySort::Max, SortOrder::Asc).await, users);
}

#[actix_web::test]
async fn a_query_shows_its_trend_where_it_runs_and_its_slowest_calls() {
    let db = TestDb::new().await;
    let p = project(&db.pool).await;
    let users = |ms| ("db", "SELECT * FROM users WHERE id = 7", ms);
    send(&db.pool, p, "GET /users", 1, &[users(10.0), users(20.0)]).await;
    send(&db.pool, p, "GET /me", 2, &[users(90.0)]).await;
    send(&db.pool, p, "GET /old", 50, &[users(999.0)]).await;
    let (rows, _) = QueryService::list(&db.pool, p, 1, 20, &last_day())
        .await
        .unwrap();

    let q = QueryService::detail(&db.pool, p, &rows[0].group, &last_day())
        .await
        .unwrap()
        .unwrap();

    assert_eq!(q.shape, "SELECT * FROM users WHERE id = %s");
    assert_eq!((q.count, q.total_ms, q.avg_ms), (3, 120.0, 40.0));
    assert_eq!(q.series.len(), 25);
    assert_eq!(q.series.iter().map(|b| b.count).sum::<i64>(), 3);
    // Where it runs, the most time it takes there first.
    let runs: Vec<_> = q
        .transactions
        .iter()
        .map(|t| (t.transaction_name.as_str(), t.count, t.total_ms))
        .collect();
    assert_eq!(runs, [("GET /me", 1, 90.0), ("GET /users", 2, 30.0)]);
    // Its slowest calls, each with the query as it ran and its transaction.
    let slowest: Vec<_> = q
        .slowest
        .iter()
        .map(|c| {
            (
                c.duration_ms,
                c.transaction_name.as_deref().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        slowest,
        [
            (90.0, "GET /me"),
            (20.0, "GET /users"),
            (10.0, "GET /users")
        ]
    );
    assert_eq!(q.slowest[0].description, "SELECT * FROM users WHERE id = 7");
    assert_eq!(q.series.iter().map(|b| b.failures).sum::<i64>(), 0);
    // Each call is its own span, even two alike.
    let mut ids: Vec<_> = q.slowest.iter().map(|c| c.span_id).collect();
    ids.dedup();
    assert_eq!(ids.len(), 3);

    // Narrowed to environments, the calls of the others drop out.
    send_in(&db.pool, p, "GET /s", "staging", 1, &[users(5.0)]).await;
    let only = |environment: &str| QueriesFilter {
        environment: Some(environment.into()),
        ..last_day()
    };
    let count = |filter: QueriesFilter| {
        let (pool, group) = (db.pool.clone(), rows[0].group.clone());
        async move {
            let q = QueryService::detail(&pool, p, &group, &filter)
                .await
                .unwrap();
            q.map_or(0, |q| q.count)
        }
    };
    assert_eq!(count(only("staging")).await, 1);

    // A failed run shows in the trend as one.
    sqlx::query("UPDATE spans SET status = 'internal_error' WHERE duration_ms = 90")
        .execute(&db.pool)
        .await
        .unwrap();
    let q = QueryService::detail(&db.pool, p, &rows[0].group, &last_day())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(q.series.iter().map(|b| b.failures).sum::<i64>(), 1);
    assert_eq!(count(only("staging,production")).await, 4);
}

#[actix_web::test]
async fn an_unknown_query_is_none() {
    let db = TestDb::new().await;
    let p = project(&db.pool).await;
    let q = QueryService::detail(&db.pool, p, "00000000000000aa", &last_day())
        .await
        .unwrap();
    assert!(q.is_none());
}

#[actix_web::test]
async fn the_queries_are_served_over_http() {
    use actix_web::test;
    let db = TestDb::new().await;
    let token = crate::common::create_test_token(&db.pool).await;
    let p = project(&db.pool).await;
    send(
        &db.pool,
        p,
        "GET /users",
        1,
        &[("db", "SELECT * FROM users WHERE id = 7", 12.0)],
    )
    .await;
    let app = crate::common::app(&db.pool).await;
    let get = |uri: String| {
        test::TestRequest::get()
            .uri(&uri)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .to_request()
    };

    let resp = test::call_service(
        &app,
        get(format!(
            "/api/projects/{p}/transactions/queries?period=24h&query=users"
        )),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let list: serde_json::Value = test::read_body_json(resp).await;
    assert_eq!(list["total_count"], 1);
    let group = list["items"][0]["group"].as_str().unwrap().to_string();

    let resp = test::call_service(
        &app,
        get(format!(
            "/api/projects/{p}/transactions/queries/{group}?period=24h"
        )),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let detail: serde_json::Value = test::read_body_json(resp).await;
    assert_eq!(detail["shape"], "SELECT * FROM users WHERE id = %s");
    assert_eq!(detail["slowest"][0]["transaction_name"], "GET /users");

    let resp = test::call_service(
        &app,
        get(format!(
            "/api/projects/{p}/transactions/queries/ffffffffffffffff"
        )),
    )
    .await;
    assert_eq!(resp.status(), 404);
}

/// A query streamed as span v2 items (`traceLifecycle: "stream"`, the
/// JavaScript SDK 11 default) is of its segment's root, even when the
/// children are flushed before the root ends and arrives (#695).
#[tokio::test]
async fn a_streamed_query_names_the_transaction_it_ran_in() {
    use rustrak::digest::processors::SpanV2Processor;
    let db = TestDb::new().await;
    let p = project(&db.pool).await;
    let ctx = ProcessorCtx {
        pool: db.pool.clone(),
        project_id: p,
        event_id: Uuid::new_v4(),
        ingested_at: Utc::now(),
        remote_addr: None,
        keep_ai_spans: true,
        scrub: Default::default(),
    };
    let now = Utc::now().timestamp_millis() as f64 / 1000.0;
    let trace = "0123456789abcdef0123456789abcdef";
    let root = "a1b2c3d4e5f60718";
    let text = |value: &str| json!({ "type": "string", "value": value });
    let query = |span_id: &str, ms: f64| {
        json!({
            "trace_id": trace,
            "span_id": span_id,
            "parent_span_id": root,
            "name": "SELECT * FROM users WHERE id = $1",
            "start_timestamp": now - 0.5,
            "end_timestamp": now - 0.5 + ms / 1000.0,
            "is_segment": false,
            "status": "ok",
            "attributes": {
                "sentry.op": text("db"),
                "db.system": text("postgresql"),
                "db.query.text": text("SELECT * FROM users WHERE id = $1"),
                "sentry.segment.id": text(root),
            },
        })
    };
    let segment_root = json!({
        "trace_id": trace,
        "span_id": root,
        "name": "GET /users",
        "start_timestamp": now - 1.0,
        "end_timestamp": now,
        "is_segment": true,
        "status": "ok",
        "attributes": { "sentry.op": text("http.server"), "sentry.segment.id": text(root) },
    });
    for items in [
        json!([
            query("b000000000000001", 12.0),
            query("b000000000000002", 8.0)
        ]),
        json!([segment_root]),
    ] {
        let container = json!({ "version": 2, "items": items });
        SpanV2Processor
            .process(
                bytes::Bytes::from(serde_json::to_vec(&container).unwrap()),
                &ctx,
            )
            .await
            .unwrap();
    }

    let (queries, _) = QueryService::list(&db.pool, p, 1, 25, &last_day())
        .await
        .unwrap();
    let detail = QueryService::detail(&db.pool, p, &queries[0].group, &last_day())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        detail
            .transactions
            .iter()
            .map(|t| (t.transaction_name.as_str(), t.op.as_deref(), t.count))
            .collect::<Vec<_>>(),
        [("GET /users", Some("http.server"), 2)]
    );
    assert_eq!(
        detail
            .slowest
            .iter()
            .map(|call| call.transaction_name.as_deref())
            .collect::<Vec<_>>(),
        [Some("GET /users"), Some("GET /users")]
    );
}

/// A streamed span v2's query is its `db.query.text`, or else its
/// `sentry.description` attribute, never its name, as Relay normalizes it.
/// A `db.transaction` wrapper with neither is no query; one carrying
/// `BEGIN` is, as Sentry's Queries page lists it.
#[tokio::test]
async fn a_streamed_v2_query_shape_comes_from_db_query_text() {
    use rustrak::digest::processors::SpanV2Processor;
    let db = TestDb::new().await;
    let p = project(&db.pool).await;
    let ctx = ProcessorCtx {
        pool: db.pool.clone(),
        project_id: p,
        event_id: Uuid::new_v4(),
        ingested_at: Utc::now(),
        remote_addr: None,
        keep_ai_spans: true,
        scrub: Default::default(),
    };
    let now = Utc::now().timestamp_millis() as f64 / 1000.0;
    let trace = "0123456789abcdef0123456789abcdef";
    let root = "a1b2c3d4e5f60718";
    let text = |value: &str| json!({ "type": "string", "value": value });
    let segment_root = json!({
        "trace_id": trace,
        "span_id": root,
        "name": "GET /users",
        "start_timestamp": now - 1.0,
        "end_timestamp": now,
        "is_segment": true,
        "status": "ok",
        "attributes": {
            "sentry.op": text("http.server"),
            "sentry.segment.id": text(root),
        },
    });
    let wrapper = json!({
        "trace_id": trace,
        "span_id": "b000000000000001",
        "parent_span_id": root,
        "name": "db.transaction",
        "start_timestamp": now - 0.8,
        "end_timestamp": now - 0.2,
        "is_segment": false,
        "status": "ok",
        "attributes": {
            "sentry.op": text("db.transaction"),
            "sentry.origin": text("manual"),
            "db.system": text("postgresql"),
            "sentry.segment.id": text(root),
        },
    });
    let wrapper_with_text = json!({
        "trace_id": trace,
        "span_id": "b000000000000003",
        "parent_span_id": root,
        "name": "BEGIN",
        "start_timestamp": now - 0.8,
        "end_timestamp": now - 0.2,
        "is_segment": false,
        "status": "ok",
        "attributes": {
            "sentry.op": text("db.transaction"),
            "sentry.origin": text("manual"),
            "db.system": text("postgresql"),
            "db.query.text": text("BEGIN"),
            "sentry.segment.id": text(root),
        },
    });
    let sql = json!({
        "trace_id": trace,
        "span_id": "b000000000000002",
        "parent_span_id": root,
        "name": "SELECT users",
        "start_timestamp": now - 0.7,
        "end_timestamp": now - 0.3,
        "is_segment": false,
        "status": "ok",
        "attributes": {
            "sentry.op": text("db.query"),
            "db.system": text("postgresql"),
            "db.query.text": text("SELECT * FROM users WHERE id = $1"),
            "sentry.segment.id": text(root),
        },
    });
    let sql_by_name_only = json!({
        "trace_id": trace,
        "span_id": "b000000000000004",
        "parent_span_id": root,
        "name": "SELECT * FROM users WHERE id = $1",
        "start_timestamp": now - 0.7,
        "end_timestamp": now - 0.5,
        "is_segment": false,
        "status": "ok",
        "attributes": {
            "sentry.op": text("db.query"),
            "db.system": text("postgresql"),
            "sentry.segment.id": text(root),
        },
    });
    let sql_by_description = json!({
        "trace_id": trace,
        "span_id": "b000000000000005",
        "parent_span_id": root,
        "name": "load orders",
        "start_timestamp": now - 0.5,
        "end_timestamp": now - 0.4,
        "is_segment": false,
        "status": "ok",
        "attributes": {
            "sentry.op": text("db"),
            "db.system": text("postgresql"),
            "sentry.description": text("SELECT * FROM orders WHERE id = 7"),
            "sentry.segment.id": text(root),
        },
    });
    for items in [
        json!([
            wrapper,
            wrapper_with_text,
            sql,
            sql_by_name_only,
            sql_by_description
        ]),
        json!([segment_root]),
    ] {
        let container = json!({ "version": 2, "items": items });
        SpanV2Processor
            .process(
                bytes::Bytes::from(serde_json::to_vec(&container).unwrap()),
                &ctx,
            )
            .await
            .unwrap();
    }

    let stored: Vec<(String, Option<i64>)> = sqlx::query_as(
        "SELECT span_id, query_group FROM spans WHERE project_id = $1 \
         AND span_id IN ('b000000000000001', 'b000000000000002', 'b000000000000003', \
         'b000000000000004', 'b000000000000005')",
    )
    .bind(p)
    .fetch_all(&db.pool)
    .await
    .unwrap();
    let group_of = |span_id: &str| {
        stored
            .iter()
            .find(|(id, _)| id == span_id)
            .unwrap_or_else(|| panic!("no span stored as {span_id}"))
            .1
    };
    assert_eq!(group_of("b000000000000001"), None);
    assert_eq!(group_of("b000000000000004"), None);

    let (rows, total) = QueryService::list(&db.pool, p, 1, 25, &last_day())
        .await
        .unwrap();
    assert_eq!(total, 3);
    let mut shapes: Vec<(&str, i64)> = rows.iter().map(|r| (r.shape.as_str(), r.count)).collect();
    shapes.sort();
    assert_eq!(
        shapes,
        [
            ("BEGIN", 1),
            ("SELECT * FROM orders WHERE id = %s", 1),
            ("SELECT * FROM users WHERE id = %s", 1),
        ]
    );
    let users = rows
        .iter()
        .find(|r| r.shape == "SELECT * FROM users WHERE id = %s")
        .unwrap();
    let detail = QueryService::detail(&db.pool, p, &users.group, &last_day())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.count, 1);
    assert_eq!(
        detail
            .transactions
            .iter()
            .map(|t| (t.transaction_name.as_str(), t.count))
            .collect::<Vec<_>>(),
        [("GET /users", 1)]
    );
}
