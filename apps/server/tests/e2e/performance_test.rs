//! The performance overview and the slow queries over real HTTP, on both
//! backends: transactions sent as an SDK sends them, then each page's read.

use crate::common::server::{count_rows, post_items, TestServer};
use crate::common::{create_test_project, create_test_token, TestDb};
use chrono::{Duration, Utc};
use rustrak::services::performance::query_id;
use serde_json::{json, Value};

const BY_AUTHOR: &str =
    r#"SELECT "posts".* FROM "posts" WHERE "posts"."author_id" = 42 AND "posts"."state" = 'draft'"#;
const BY_AUTHOR_SHAPE: &str =
    r#"SELECT "posts".* FROM "posts" WHERE "posts"."author_id" = ? AND "posts"."state" = ?"#;

/// A transaction that ended a minute ago and took 200 ms: a query, a
/// template and the time around them.
fn transaction(name: &str, op: &str, environment: &str, statement: &str) -> Value {
    let end = Utc::now().timestamp_micros() as f64 / 1e6 - 60.0;
    let start = end - 0.2;
    json!({
        "type": "transaction",
        "transaction": name,
        "start_timestamp": start,
        "timestamp": end,
        "platform": "ruby",
        "environment": environment,
        "contexts": { "trace": {
            "trace_id": uuid::Uuid::new_v4().simple().to_string(),
            "span_id": "aaaaaaaaaaaaaaaa", "op": op, "status": "ok"
        } },
        "spans": [
            { "span_id": "bbbbbbbbbbbbbbb1", "parent_span_id": "aaaaaaaaaaaaaaaa",
              "op": "db.sql.active_record", "description": statement,
              "start_timestamp": start + 0.01, "timestamp": start + 0.03 },
            { "span_id": "bbbbbbbbbbbbbbb2", "parent_span_id": "aaaaaaaaaaaaaaaa",
              "op": "template.render_template.action_view", "description": "index.html.erb",
              "start_timestamp": start + 0.1, "timestamp": start + 0.15 },
        ],
    })
}

async fn read(server: &TestServer, token: &str, uri: &str) -> Value {
    let response = reqwest::Client::new()
        .get(format!("http://127.0.0.1:{}{uri}", server.port))
        .bearer_auth(token)
        .send()
        .await
        .expect("read request failed");
    assert_eq!(response.status(), 200, "{uri}");
    response.json().await.expect("a JSON body")
}

#[actix_web::test]
async fn the_overview_and_the_slow_queries_answer_from_what_was_sent() {
    let db = TestDb::new().await;
    let server = TestServer::new(&db).await;
    let project = create_test_project(&db.pool, "Performance e2e").await;
    let token = create_test_token(&db.pool).await;

    let other_value = BY_AUTHOR.replace("42", "-7");
    for (name, op, environment, statement) in [
        ("GET /search", "http.server", "production", BY_AUTHOR),
        ("GET /search", "http.server", "production", BY_AUTHOR),
        (
            "ReportJob",
            "queue.active_job",
            "production",
            other_value.as_str(),
        ),
        ("GET /search", "http.server", "staging", BY_AUTHOR),
    ] {
        let status = post_items(
            &server,
            &project,
            &[(
                json!({ "type": "transaction" }),
                transaction(name, op, environment, statement),
            )],
        )
        .await;
        assert_eq!(status, 200);
    }
    // A failed request of the day before, without spans so that the
    // window's queries stay as they are.
    let mut old = transaction("GET /old", "http.server", "production", "");
    old["spans"] = json!([]);
    old["contexts"]["trace"]["status"] = json!("internal_error");
    let status = post_items(
        &server,
        &project,
        &[(json!({ "type": "transaction" }), old)],
    )
    .await;
    assert_eq!(status, 200);
    crate::common::eventually(|| async {
        (count_rows(&db.pool, "transactions", project.id).await == 5
            && !crate::common::has_files(server.ingest_dir.path()))
        .then_some(())
    })
    .await;

    sqlx::query("UPDATE transactions SET timestamp = $1 WHERE transaction_name = 'GET /old'")
        .bind(Utc::now() - Duration::hours(30))
        .execute(&db.pool)
        .await
        .unwrap();
    // The staging request comes from a clock two hours ahead.
    sqlx::query("UPDATE transactions SET timestamp = $1 WHERE environment = 'staging'")
        .bind(Utc::now() + Duration::hours(2))
        .execute(&db.pool)
        .await
        .unwrap();

    let p = project.id;
    let overview = read(
        &server,
        &token,
        &format!("/api/projects/{p}/performance?period=24h"),
    )
    .await;
    assert_eq!(overview["current"]["count"], 4);
    assert_eq!(overview["current"]["failures"], 0);
    assert_eq!(overview["previous"]["count"], 1);
    assert_eq!(overview["previous"]["failures"], 1);
    let p50 = overview["previous"]["p50_ms"].as_f64().unwrap();
    assert!((p50 - 200.0).abs() < 0.01, "{overview}");
    let points = overview["points"].as_array().unwrap();
    assert_eq!(points.len(), 25);
    // The clock ahead counts in the current bucket.
    let counted: i64 = points.iter().map(|p| p["count"].as_i64().unwrap()).sum();
    assert_eq!(counted, 4);
    let jobs = read(
        &server,
        &token,
        &format!("/api/projects/{p}/performance?period=7d&kind=background"),
    )
    .await;
    assert_eq!(jobs["current"]["count"], 1);

    let breakdown = read(
        &server,
        &token,
        &format!("/api/projects/{p}/performance/breakdown?period=24h&environment=production"),
    )
    .await;
    assert_eq!(breakdown["count"], 3);
    assert_eq!(breakdown["sampled"], 3);
    let time = &breakdown["time"];
    let ms = |key: &str| time[key].as_f64().unwrap();
    assert!((ms("database_ms") - 60.0).abs() < 0.01, "{time}");
    assert!((ms("view_ms") - 150.0).abs() < 0.01, "{time}");
    assert!((ms("other_ms") - 390.0).abs() < 0.01, "{time}");

    let queries = read(
        &server,
        &token,
        &format!("/api/projects/{p}/performance/queries?period=24h&environment=production"),
    )
    .await;
    assert_eq!(queries["total_count"], 1);
    assert_eq!(queries["items"][0]["query"], BY_AUTHOR_SHAPE);
    assert_eq!(queries["items"][0]["calls"], 3);

    let id = query_id(BY_AUTHOR_SHAPE);
    let query = read(
        &server,
        &token,
        &format!("/api/projects/{p}/performance/queries/{id}?period=24h"),
    )
    .await;
    assert_eq!(query["summary"]["calls"], 4);
    let endpoints = query["endpoints"].as_array().unwrap();
    assert_eq!(endpoints.len(), 2);
    assert_eq!(endpoints[0]["transaction_name"], "GET /search");
    assert_eq!(endpoints[0]["transactions"], 3);
    assert_eq!(query["samples"].as_array().unwrap().len(), 4);

    let stats = read(
        &server,
        &token,
        &format!("/api/projects/{p}/transactions/stats?period=24h&kind=web"),
    )
    .await;
    assert_eq!(stats["total_count"], 1);

    server.shutdown();
}
