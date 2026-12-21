//! Integration tests for the Logs API
//!
//! Tests GET /api/projects/{id}/logs with a real database.

use crate::common::TestDb;
use crate::common::create_test_token;
use actix_web::test;
use chrono::Utc;
use rustrak::digest::processors::{LogsProcessor, ProcessorCtx};
use rustrak::models::CreateProject;
use rustrak::services::ProjectService;
use serde_json::Value;
use uuid::Uuid;

async fn store_sample_logs(pool: &rustrak::db::DbPool, project_id: i32) {
    let body = br#"{"items":[
        {"timestamp":1704801600.0,"trace_id":"aaaa","level":"error","body":"boom"},
        {"timestamp":1704801601.0,"trace_id":"bbbb","level":"info","body":"ok"}
    ]}"#
    .to_vec();
    let ctx = ProcessorCtx {
        pool: pool.clone(),
        project_id,
        event_id: Uuid::new_v4(),
        ingested_at: Utc::now(),
        remote_addr: None,
        keep_ai_spans: true,
        scrub: Default::default(),
    };
    LogsProcessor
        .process(bytes::Bytes::from(body), &ctx)
        .await
        .unwrap();
}

#[actix_web::test]
async fn test_list_logs_returns_stored_logs() {
    let db = TestDb::new().await;
    let pool = db.pool.clone();
    let config = crate::common::config();
    let token = create_test_token(&pool).await;
    let project = ProjectService::create(
        &pool,
        CreateProject {
            name: "Logs List Test".to_string(),
            slug: None,
            platform: None,
        },
    )
    .await
    .unwrap();

    store_sample_logs(&pool, project.id).await;

    let app = crate::common::app_with_config(&pool, config.clone()).await;

    let req = test::TestRequest::get()
        .uri(&format!("/api/projects/{}/logs", project.id))
        .insert_header(("Authorization", format!("Bearer {}", token)))
        .to_request();

    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["total_count"], 2);
    let items = body["items"].as_array().expect("items is array");
    assert_eq!(items.len(), 2);
    // Newest timestamp first.
    assert_eq!(items[0]["body"], "ok");
    assert_eq!(items[1]["body"], "boom");
}

#[actix_web::test]
async fn test_list_logs_filters_by_level() {
    let db = TestDb::new().await;
    let pool = db.pool.clone();
    let config = crate::common::config();
    let token = create_test_token(&pool).await;
    let project = ProjectService::create(
        &pool,
        CreateProject {
            name: "Logs Filter Test".to_string(),
            slug: None,
            platform: None,
        },
    )
    .await
    .unwrap();

    store_sample_logs(&pool, project.id).await;

    let app = crate::common::app_with_config(&pool, config.clone()).await;

    let req = test::TestRequest::get()
        .uri(&format!("/api/projects/{}/logs?level=error", project.id))
        .insert_header(("Authorization", format!("Bearer {}", token)))
        .to_request();

    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["total_count"], 1);
    let items = body["items"].as_array().expect("items is array");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["level"], "error");
}

/// Stores `items`, each given the trace id every SDK sends when it has none.
async fn store_logs(pool: &rustrak::db::DbPool, project_id: i32, mut items: Value) {
    for item in items.as_array_mut().expect("items is an array") {
        item.as_object_mut()
            .expect("a log is an object")
            .entry("trace_id")
            .or_insert("5b8efff798038103d269b633813fc60c".into());
    }
    let ctx = ProcessorCtx {
        pool: pool.clone(),
        project_id,
        event_id: Uuid::new_v4(),
        ingested_at: Utc::now(),
        remote_addr: None,
        keep_ai_spans: true,
        scrub: Default::default(),
    };
    let body = serde_json::to_vec(&serde_json::json!({ "items": items })).unwrap();
    LogsProcessor
        .process(bytes::Bytes::from(body), &ctx)
        .await
        .unwrap();
}

/// A project holding two logs from 2024 and three from the last hour.
async fn recent_and_old_logs() -> (TestDb, i32, String) {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project = ProjectService::create(
        &db.pool,
        CreateProject {
            name: "Logs Window Test".to_string(),
            slug: None,
            platform: None,
        },
    )
    .await
    .unwrap();
    store_sample_logs(&db.pool, project.id).await;
    let now = Utc::now().timestamp() as f64;
    store_logs(
        &db.pool,
        project.id,
        serde_json::json!([
            {"timestamp": now - 60.0, "level": "error", "body": "Payment FAILED for order 7"},
            {"timestamp": now - 30.0, "level": "warn", "body": "retrying payment"},
            {"timestamp": now - 10.0, "level": "info", "body": "100% done_ok"},
        ]),
    )
    .await;
    (db, project.id, token)
}

async fn get_json(pool: &rustrak::db::DbPool, uri: &str, token: &str) -> Value {
    let app = crate::common::app_with_config(pool, crate::common::config()).await;
    let req = test::TestRequest::get()
        .uri(uri)
        .insert_header(("Authorization", format!("Bearer {}", token)))
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    test::read_body_json(resp).await
}

#[actix_web::test]
async fn test_list_logs_searches_the_message_ignoring_case() {
    let (db, project, token) = recent_and_old_logs().await;

    let body = get_json(
        &db.pool,
        &format!("/api/projects/{project}/logs?query=payment"),
        &token,
    )
    .await;
    assert_eq!(body["total_count"], 2);

    // `%` and `_` are taken literally, not as LIKE wildcards.
    let body = get_json(
        &db.pool,
        &format!("/api/projects/{project}/logs?query=0%25%20done_"),
        &token,
    )
    .await;
    assert_eq!(body["total_count"], 1);
    let body = get_json(
        &db.pool,
        &format!("/api/projects/{project}/logs?query=_"),
        &token,
    )
    .await;
    assert_eq!(body["total_count"], 1);
}

/// One log per environment the SDK sent, and one sent with none.
async fn logs_by_environment() -> (TestDb, i32, String) {
    let (db, project, token) = recent_and_old_logs().await;
    let now = Utc::now().timestamp() as f64;
    let env =
        |name: &str| serde_json::json!({"sentry.environment": {"value": name, "type": "string"}});
    store_logs(
        &db.pool,
        project,
        serde_json::json!([
            {"timestamp": now - 5.0, "level": "error", "body": "prod boom", "attributes": env("production")},
            {"timestamp": now - 4.0, "level": "info", "body": "staging ok", "attributes": env("staging")},
        ]),
    )
    .await;
    (db, project, token)
}

#[actix_web::test]
async fn test_list_logs_filters_by_environment() {
    let (db, project, token) = logs_by_environment().await;

    let body = get_json(
        &db.pool,
        &format!("/api/projects/{project}/logs?environment=production"),
        &token,
    )
    .await;
    assert_eq!(body["total_count"], 1);
    assert_eq!(body["items"][0]["body"], "prod boom");
    assert_eq!(body["items"][0]["environment"], "production");

    let body = get_json(&db.pool, &format!("/api/projects/{project}/logs"), &token).await;
    assert_eq!(body["total_count"], 7);
    // A log sent without one has none, as Relay leaves it.
    assert_eq!(
        body["items"].as_array().unwrap().last().unwrap()["environment"],
        Value::Null
    );
}

#[actix_web::test]
async fn test_log_volume_filters_by_environment() {
    let (db, project, token) = logs_by_environment().await;

    let body = get_json(
        &db.pool,
        &format!("/api/projects/{project}/logs/volume?environment=staging&period=24h"),
        &token,
    )
    .await;
    assert_eq!(volume_total(&body), 1);
}

/// Logs carrying the attributes an app sends them with (#650), typed as
/// Sentry SDKs type them.
async fn logs_with_attributes() -> (TestDb, i32, String) {
    let (db, project, token) = recent_and_old_logs().await;
    let now = Utc::now().timestamp() as f64;
    let attrs = |service: &str, tenant: i64, module: &str| {
        serde_json::json!({
            "service": {"value": service, "type": "string"},
            "tenant_id": {"value": tenant, "type": "integer"},
            "module": {"value": module, "type": "string"},
            "user.email": {"value": "a@b.c", "type": "string"},
        })
    };
    store_logs(
        &db.pool,
        project,
        serde_json::json!([
            {"timestamp": now - 5.0, "level": "error", "body": "card declined", "attributes": attrs("payment-api", 12345, "billing")},
            {"timestamp": now - 4.0, "level": "info", "body": "login ok", "attributes": attrs("payment-api", 999, "authentication")},
            {"timestamp": now - 3.0, "level": "info", "body": "login ok", "attributes": attrs("auth api", 12345, "authentication")},
        ]),
    )
    .await;
    (db, project, token)
}

async fn count(db: &TestDb, project: i32, token: &str, query: &str) -> Value {
    let query = query
        .replace('%', "%25")
        .replace(' ', "%20")
        .replace('"', "%22")
        .replace('>', "%3E")
        .replace('<', "%3C")
        .replace('[', "%5B")
        .replace(']', "%5D")
        .replace(',', "%2C");
    let body = get_json(
        &db.pool,
        &format!("/api/projects/{project}/logs?query={query}"),
        token,
    )
    .await;
    body["total_count"].clone()
}

#[actix_web::test]
async fn test_list_logs_filters_by_attributes() {
    let (db, project, token) = logs_with_attributes().await;

    assert_eq!(count(&db, project, &token, "service:payment-api").await, 2);
    // An integer attribute matches the number as written.
    assert_eq!(count(&db, project, &token, "tenant_id:12345").await, 2);
    // Several filters all hold, and the rest still searches the message.
    assert_eq!(
        count(
            &db,
            project,
            &token,
            "service:payment-api module:authentication"
        )
        .await,
        1
    );
    assert_eq!(
        count(&db, project, &token, "tenant_id:12345 login").await,
        1
    );
    // A quoted value keeps its space; a dotted key is one attribute.
    assert_eq!(
        count(&db, project, &token, r#"service:"auth api""#).await,
        1
    );
    assert_eq!(count(&db, project, &token, "user.email:a@b.c").await, 3);
    // No such attribute, or another value, matches nothing.
    assert_eq!(count(&db, project, &token, "service:nope").await, 0);
    assert_eq!(count(&db, project, &token, "missing:x").await, 0);
    // A key with nothing after its colon is message text.
    assert_eq!(count(&db, project, &token, "declined:").await, 0);
}

#[actix_web::test]
async fn test_list_logs_matches_any_of_several_values() {
    let (db, project, token) = logs_with_attributes().await;

    // The query bar writes several picks as one comma list, quoted when a
    // value holds a space; Sentry writes `[a,b]`. Either is one OR.
    assert_eq!(
        count(&db, project, &token, r#"service:"auth api,payment-api""#).await,
        3
    );
    assert_eq!(
        count(&db, project, &token, "service:[payment-api,nope]").await,
        2
    );
    assert_eq!(
        count(&db, project, &token, "tenant_id:999,12345 module:billing").await,
        1
    );
}

#[actix_web::test]
async fn test_list_logs_compares_number_attributes() {
    let (db, project, token) = logs_with_attributes().await;
    // A string that reads as a number is still a string: `>` skips it.
    store_logs(
        &db.pool,
        project,
        serde_json::json!([{"timestamp": Utc::now().timestamp() as f64, "level": "info",
            "body": "text tenant", "attributes": {"tenant_id": {"value": "50000", "type": "string"}}}]),
    )
    .await;

    assert_eq!(count(&db, project, &token, "tenant_id:>1000").await, 2);
    assert_eq!(count(&db, project, &token, "tenant_id:<1000").await, 1);
    assert_eq!(count(&db, project, &token, "tenant_id:>=12345").await, 2);
    assert_eq!(count(&db, project, &token, "tenant_id:<=999").await, 1);
    // The query bar's range, either end open.
    assert_eq!(count(&db, project, &token, "tenant_id:500..13000").await, 3);
    assert_eq!(count(&db, project, &token, "tenant_id:..999").await, 1);
    assert_eq!(count(&db, project, &token, "tenant_id:1000..").await, 2);
    // A string attribute is never compared as a number.
    assert_eq!(count(&db, project, &token, "service:>1").await, 0);
}

#[actix_web::test]
async fn test_log_attributes_lists_each_key_with_its_type() {
    let (db, project, token) = logs_with_attributes().await;
    store_logs(
        &db.pool,
        project,
        serde_json::json!([{"timestamp": Utc::now().timestamp() as f64, "level": "info", "body": "x",
            "attributes": {
                "ratio": {"value": 0.5, "type": "double"},
                "is_retry": {"value": true, "type": "boolean"},
                "sentry.release": {"value": "1.0", "type": "string"},
            }}]),
    )
    .await;

    let body = get_json(
        &db.pool,
        &format!("/api/projects/{project}/logs/attributes"),
        &token,
    )
    .await;
    // Sorted by key; integer and double are both `number`, as in Sentry;
    // Sentry's own `sentry.*` attributes have filters of their own.
    assert_eq!(
        body,
        serde_json::json!([
            {"key": "is_retry", "type": "boolean"},
            {"key": "module", "type": "string"},
            {"key": "ratio", "type": "number"},
            {"key": "service", "type": "string"},
            {"key": "tenant_id", "type": "number"},
            {"key": "user.email", "type": "string"},
        ])
    );
}

#[actix_web::test]
async fn test_log_attribute_values_lists_the_most_common_first() {
    let (db, project, token) = logs_with_attributes().await;

    let body = get_json(
        &db.pool,
        &format!("/api/projects/{project}/logs/attributes/service/values"),
        &token,
    )
    .await;
    assert_eq!(body, serde_json::json!(["payment-api", "auth api"]));

    // A dotted key is one attribute; a number attribute has no values to offer.
    let body = get_json(
        &db.pool,
        &format!("/api/projects/{project}/logs/attributes/user.email/values"),
        &token,
    )
    .await;
    assert_eq!(body, serde_json::json!(["a@b.c"]));
    let body = get_json(
        &db.pool,
        &format!("/api/projects/{project}/logs/attributes/tenant_id/values"),
        &token,
    )
    .await;
    assert_eq!(body, serde_json::json!([]));
}

#[actix_web::test]
async fn test_log_volume_filters_by_attributes() {
    let (db, project, token) = logs_with_attributes().await;

    let body = get_json(
        &db.pool,
        &format!(
            "/api/projects/{project}/logs/volume?period=24h&query=tenant_id%3A12345%20level%3Aerror"
        ),
        &token,
    )
    .await;
    // `level` is an attribute here like any other: none of these logs has one.
    assert_eq!(volume_total(&body), 0);

    let body = get_json(
        &db.pool,
        &format!(
            "/api/projects/{project}/logs/volume?period=24h&query=tenant_id%3A12345&level=error"
        ),
        &token,
    )
    .await;
    assert_eq!(volume_total(&body), 1);
}

#[actix_web::test]
async fn test_environments_include_the_ones_logs_were_sent_from() {
    let (db, project, token) = logs_by_environment().await;

    let body = get_json(
        &db.pool,
        &format!("/api/projects/{project}/environments"),
        &token,
    )
    .await;
    assert_eq!(body, serde_json::json!(["production", "staging"]));
}

#[actix_web::test]
async fn test_list_logs_keeps_the_window() {
    let (db, project, token) = recent_and_old_logs().await;

    let body = get_json(
        &db.pool,
        &format!("/api/projects/{project}/logs?period=24h"),
        &token,
    )
    .await;
    assert_eq!(body["total_count"], 3);
    assert_eq!(body["items"][0]["body"], "100% done_ok");
}

#[actix_web::test]
async fn test_log_volume_counts_each_level_per_bucket() {
    let (db, project, token) = recent_and_old_logs().await;

    let body = get_json(
        &db.pool,
        &format!("/api/projects/{project}/logs/volume?period=24h"),
        &token,
    )
    .await;
    let points = body.as_array().expect("points is array");
    // Hourly over a day, with no gaps: the empty hours are there as zeros.
    assert!(points.len() >= 24, "{} buckets", points.len());
    let sum = |level: &str| -> i64 { points.iter().map(|p| p[level].as_i64().unwrap()).sum() };
    assert_eq!(sum("error"), 1);
    assert_eq!(sum("warn"), 1);
    assert_eq!(sum("info"), 1);
    assert_eq!(sum("debug"), 0);

    // The same filters as the list.
    let body = get_json(
        &db.pool,
        &format!("/api/projects/{project}/logs/volume?period=24h&query=payment&level=error"),
        &token,
    )
    .await;
    let total: i64 = body
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            ["trace", "debug", "info", "warn", "error", "fatal"]
                .iter()
                .map(|l| p[*l].as_i64().unwrap())
                .sum::<i64>()
        })
        .sum();
    assert_eq!(total, 1);
}

#[actix_web::test]
async fn test_log_volume_without_a_window_starts_at_the_oldest_log() {
    let (db, project, token) = recent_and_old_logs().await;

    let body = get_json(
        &db.pool,
        &format!("/api/projects/{project}/logs/volume"),
        &token,
    )
    .await;
    let points = body.as_array().unwrap();
    // Back to January 2024 in about sixty whole-day buckets, all five logs in them.
    assert!(
        (50..=62).contains(&points.len()),
        "{} buckets",
        points.len()
    );
    let total: i64 = points
        .iter()
        .map(|p| {
            ["trace", "debug", "info", "warn", "error", "fatal"]
                .iter()
                .map(|l| p[*l].as_i64().unwrap())
                .sum::<i64>()
        })
        .sum();
    assert_eq!(total, 5);
}

fn volume_total(body: &Value) -> i64 {
    body.as_array()
        .unwrap()
        .iter()
        .map(|p| {
            ["trace", "debug", "info", "warn", "error", "fatal"]
                .iter()
                .map(|l| p[*l].as_i64().unwrap())
                .sum::<i64>()
        })
        .sum()
}

#[actix_web::test]
async fn test_log_volume_counts_a_log_from_a_clock_ahead() {
    let (db, project, token) = recent_and_old_logs().await;
    let ahead = Utc::now().timestamp() as f64 + 3600.0;
    store_logs(
        &db.pool,
        project,
        serde_json::json!([{"timestamp": ahead, "level": "info", "body": "from tomorrow"}]),
    )
    .await;

    let body = get_json(
        &db.pool,
        &format!("/api/projects/{project}/logs/volume?period=24h"),
        &token,
    )
    .await;
    // The three recent logs and the one ahead, as the list counts them.
    assert_eq!(volume_total(&body), 4);
}

#[actix_web::test]
async fn test_list_logs_finds_an_accented_message() {
    let (db, project, token) = recent_and_old_logs().await;
    store_logs(
        &db.pool,
        project,
        serde_json::json!([{"timestamp": Utc::now().timestamp() as f64, "level": "error", "body": "Échec du paiement"}]),
    )
    .await;

    let body = get_json(
        &db.pool,
        &format!("/api/projects/{project}/logs?query=%C3%89chec"),
        &token,
    )
    .await;
    assert_eq!(body["total_count"], 1);
}

#[actix_web::test]
async fn test_get_log_answers_for_its_project_only() {
    let (db, project, token) = recent_and_old_logs().await;
    let list = get_json(&db.pool, &format!("/api/projects/{project}/logs"), &token).await;
    let id = list["items"][0]["id"].as_str().unwrap().to_string();

    let log = get_json(
        &db.pool,
        &format!("/api/projects/{project}/logs/{id}"),
        &token,
    )
    .await;
    assert_eq!(log["id"], id.as_str());
    assert_eq!(log["body"], list["items"][0]["body"]);

    let other = ProjectService::create(
        &db.pool,
        CreateProject {
            name: "Elsewhere".to_string(),
            slug: None,
            platform: None,
        },
    )
    .await
    .unwrap();
    let app = crate::common::app_with_config(&db.pool, crate::common::config()).await;
    for uri in [
        format!("/api/projects/{}/logs/{id}", other.id),
        format!("/api/projects/{project}/logs/{}", Uuid::new_v4()),
    ] {
        let req = test::TestRequest::get()
            .uri(&uri)
            .insert_header(("Authorization", format!("Bearer {}", token)))
            .to_request();
        assert_eq!(test::call_service(&app, req).await.status(), 404, "{uri}");
    }
}

/// Logs stored before environments had a column get theirs from the
/// `sentry.environment` attribute; one sent without it stays without.
#[cfg(feature = "sqlite")]
#[actix_web::test]
async fn the_migration_fills_in_the_environment_of_stored_logs() {
    use sqlx::migrate::Migrator;
    use std::borrow::Cow;

    const VERSION: i64 = 20261203000000;
    let dir = tempfile::tempdir().unwrap();
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(dir.path().join("m.sqlite"))
                .create_if_missing(true),
        )
        .await
        .unwrap();
    let all = sqlx::migrate!("./migrations/sqlite");
    let mut before = Migrator::new(std::path::Path::new("./migrations/sqlite"))
        .await
        .unwrap();
    before.migrations = Cow::Owned(
        all.migrations
            .iter()
            .filter(|m| m.version < VERSION)
            .cloned()
            .collect(),
    );
    before.run(&pool).await.unwrap();

    let project_id: i32 = sqlx::query_scalar(
        "INSERT INTO projects (name, slug, sentry_key) VALUES ('legacy', 'legacy', $1) RETURNING id",
    )
    .bind(Uuid::new_v4().to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    for (body, attributes) in [
        (
            "prod",
            r#"{"sentry.environment":{"value":"production","type":"string"}}"#,
        ),
        ("none", r#"{"other":{"value":"x","type":"string"}}"#),
        // Not a string: ingestion keeps no environment for it, so neither
        // does the backfill.
        (
            "number",
            r#"{"sentry.environment":{"value":42,"type":"integer"}}"#,
        ),
    ] {
        sqlx::query(
            "INSERT INTO logs (id, project_id, body, attributes, timestamp) \
             VALUES ($1, $2, $3, $4, datetime('now'))",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(project_id)
        .bind(body)
        .bind(attributes)
        .execute(&pool)
        .await
        .unwrap();
    }

    all.run(&pool).await.unwrap();

    let rows: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT body, environment FROM logs ORDER BY body")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        rows,
        [
            ("none".to_string(), None),
            ("number".to_string(), None),
            ("prod".to_string(), Some("production".to_string()))
        ]
    );
}

/// What a non-conforming SDK can store: a bare member, a typed one with no
/// value, a key the search grammar cannot name, one key typed two ways.
/// Discovery skips what search cannot use and never fails on it.
#[actix_web::test]
async fn test_log_attributes_skip_what_search_cannot_use() {
    let (db, project, token) = recent_and_old_logs().await;
    let now = Utc::now().timestamp() as f64;
    store_logs(
        &db.pool,
        project,
        serde_json::json!([
            {"timestamp": now, "level": "info", "body": "a", "attributes": {
                "legacy": "plain",
                "nothing": {"value": null, "type": "string"},
                "http/route": {"value": "/a", "type": "string"},
                "mixed": {"value": "x", "type": "string"},
                "kept": {"value": "yes", "type": "string"},
            }},
            {"timestamp": now, "level": "info", "body": "b", "attributes": {
                "mixed": {"value": 3, "type": "integer"},
                "nothing": {"type": "string"},
            }},
        ]),
    )
    .await;

    let body = get_json(
        &db.pool,
        &format!("/api/projects/{project}/logs/attributes"),
        &token,
    )
    .await;
    // One field per key: the string type, which equality reads for both.
    assert_eq!(
        body,
        serde_json::json!([
            {"key": "kept", "type": "string"},
            {"key": "mixed", "type": "string"},
            {"key": "nothing", "type": "string"},
        ])
    );

    for (key, values) in [
        ("nothing", serde_json::json!([])),
        ("legacy", serde_json::json!([])),
        ("mixed", serde_json::json!(["x"])),
    ] {
        let body = get_json(
            &db.pool,
            &format!("/api/projects/{project}/logs/attributes/{key}/values"),
            &token,
        )
        .await;
        assert_eq!(body, values, "{key}");
    }
}
