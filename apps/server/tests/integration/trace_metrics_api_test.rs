//! Integration tests for the application metrics read API (#613):
//! `/api/projects/{id}/metrics`, its timeseries, samples and attributes.
//! Aggregations follow Sentry's Explore → Metrics per metric type.

use crate::common::TestDb;
use crate::common::create_test_token;
use actix_web::test;
use chrono::Utc;
use rustrak::digest::processors::{ProcessorCtx, TraceMetricsProcessor};
use rustrak::models::CreateProject;
use rustrak::services::ProjectService;
use serde_json::{Value, json};
use uuid::Uuid;

const HOUR: i64 = 3600;

/// One envelope's metrics, each with a trace id unless it brings its own.
async fn store(pool: &rustrak::db::DbPool, project_id: i32, mut items: Value) {
    for item in items.as_array_mut().unwrap() {
        item.as_object_mut()
            .unwrap()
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
    let body = serde_json::to_vec(&json!({ "items": items })).unwrap();
    TraceMetricsProcessor
        .process(bytes::Bytes::from(body), &ctx)
        .await
        .unwrap();
}

/// The start of the hour bucket two hours ago, plus a minute: every sample
/// placed at it falls in that one bucket.
fn two_hours_ago() -> i64 {
    let now = Utc::now().timestamp();
    (now - 2 * HOUR).div_euclid(HOUR) * HOUR + 60
}

fn attr(value: Value) -> Value {
    let ty = match &value {
        Value::String(_) => "string",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() => "integer",
        _ => "double",
    };
    json!({ "value": value, "type": ty })
}

async fn project(db: &TestDb) -> i32 {
    ProjectService::create(
        &db.pool,
        CreateProject {
            name: format!("Metrics {}", Uuid::new_v4()),
            slug: None,
            platform: None,
        },
    )
    .await
    .unwrap()
    .id
}

async fn get(pool: &rustrak::db::DbPool, uri: &str, token: &str) -> (u16, Value) {
    let app = crate::common::app_with_config(pool, crate::common::config()).await;
    let req = test::TestRequest::get()
        .uri(uri)
        .insert_header(("Authorization", format!("Bearer {token}")))
        .to_request();
    let resp = test::call_service(&app, req).await;
    let status = resp.status().as_u16();
    (status, test::read_body_json(resp).await)
}

async fn ok(pool: &rustrak::db::DbPool, uri: &str, token: &str) -> Value {
    let (status, body) = get(pool, uri, token).await;
    assert_eq!(status, 200, "{uri}: {body}");
    body
}

/// The value of the point at `at` (epoch seconds) in `series`.
fn value_at(series: &Value, at: i64) -> Value {
    let bucket = chrono::DateTime::from_timestamp(at.div_euclid(HOUR) * HOUR, 0).unwrap();
    series["points"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| {
            chrono::DateTime::parse_from_rfc3339(p["bucket"].as_str().unwrap()).unwrap() == bucket
        })
        .unwrap_or_else(|| panic!("no bucket {bucket} in {series}"))["value"]
        .clone()
}

/// The single series' value at `at` for `aggregate` over metric `name`.
async fn aggregate(
    db: &TestDb,
    project_id: i32,
    token: &str,
    name: &str,
    ty: &str,
    aggregate: &str,
    at: i64,
) -> Value {
    let body = ok(
        &db.pool,
        &format!(
            "/api/projects/{project_id}/metrics/timeseries?name={name}&type={ty}&aggregate={aggregate}&period=24h"
        ),
        token,
    )
    .await;
    let series = body["series"].as_array().unwrap();
    assert_eq!(series.len(), 1, "{body}");
    value_at(&series[0], at)
}

#[actix_web::test]
async fn the_list_names_each_metric_with_its_type_unit_and_count() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    let at = two_hours_ago() as f64;
    let prod = json!({"sentry.environment": attr(json!("production"))});
    store(
        &db.pool,
        project_id,
        json!([
            {"timestamp": at, "name": "jobs.processed", "type": "counter", "value": 1, "attributes": prod},
            {"timestamp": at, "name": "jobs.processed", "type": "counter", "value": 1},
            {"timestamp": at + 1.0, "name": "jobs.processed", "type": "counter", "value": 1},
            {"timestamp": at, "name": "api.latency", "type": "distribution", "value": 120, "unit": "ms", "attributes": prod},
            {"timestamp": at, "name": "api.latency", "type": "distribution", "value": 80, "unit": "ms"},
            // Out of the window.
            {"timestamp": at - 48.0 * HOUR as f64, "name": "old.metric", "type": "gauge", "value": 1},
        ]),
    )
    .await;

    let body = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics?period=24h"),
        &token,
    )
    .await;

    let rows: Vec<(Value, Value, Value, Value)> = body
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["name"].clone(),
                m["metric_type"].clone(),
                m["unit"].clone(),
                m["count"].clone(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            (
                json!("api.latency"),
                json!("distribution"),
                json!("millisecond"),
                json!(2)
            ),
            (
                json!("jobs.processed"),
                json!("counter"),
                Value::Null,
                json!(3)
            ),
        ]
    );
    let last_seen = body[1]["last_seen"].as_str().unwrap();
    assert_eq!(
        chrono::DateTime::parse_from_rfc3339(last_seen)
            .unwrap()
            .timestamp(),
        at as i64 + 1
    );

    let production = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics?period=24h&environment=production"),
        &token,
    )
    .await;
    let counts: Vec<&Value> = production
        .as_array()
        .unwrap()
        .iter()
        .map(|m| &m["count"])
        .collect();
    assert_eq!(counts, [&json!(1), &json!(1)]);
}

#[actix_web::test]
async fn a_counter_sums_per_bucket_and_reads_as_a_rate() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    let at = two_hours_ago();
    store(
        &db.pool,
        project_id,
        json!([
            {"timestamp": at, "name": "jobs.processed", "type": "counter", "value": 1},
            {"timestamp": at + 5, "name": "jobs.processed", "type": "counter", "value": 2},
            {"timestamp": at + 9, "name": "jobs.processed", "type": "counter", "value": 3.5},
            // Another metric of the same name but another type is apart.
            {"timestamp": at, "name": "jobs.processed", "type": "gauge", "value": 100},
        ]),
    )
    .await;

    let sum = aggregate(
        &db,
        project_id,
        &token,
        "jobs.processed",
        "counter",
        "sum",
        at,
    )
    .await;
    assert_eq!(sum, json!(6.5));
    let per_minute = aggregate(
        &db,
        project_id,
        &token,
        "jobs.processed",
        "counter",
        "per_minute",
        at,
    )
    .await;
    assert_eq!(per_minute, json!(6.5 / 60.0));
    let per_second = aggregate(
        &db,
        project_id,
        &token,
        "jobs.processed",
        "counter",
        "per_second",
        at,
    )
    .await;
    assert_eq!(per_second, json!(6.5 / 3600.0));

    // Every bucket of the window is there; a sum with nothing in it is 0.
    let body = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics/timeseries?name=jobs.processed&type=counter&aggregate=sum&period=24h"),
        &token,
    )
    .await;
    assert_eq!(body["interval_seconds"], HOUR);
    let points = body["series"][0]["points"].as_array().unwrap();
    assert!((24..=25).contains(&points.len()), "{}", points.len());
    assert_eq!(value_at(&body["series"][0], at - 3 * HOUR), json!(0.0));
}

#[actix_web::test]
async fn a_distribution_has_percentiles_and_the_basic_aggregates() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    let at = two_hours_ago();
    store(
        &db.pool,
        project_id,
        json!([30, 10, 40, 20]
            .iter()
            .map(|v| json!({"timestamp": at, "name": "api.latency", "type": "distribution", "value": v, "unit": "millisecond"}))
            .collect::<Vec<_>>()),
    )
    .await;

    // Linear interpolation between ranks, as Performance's p95 is.
    for (agg, expected) in [
        ("p50", 25.0),
        ("p75", 32.5),
        ("p90", 37.0),
        ("p95", 38.5),
        ("p99", 39.7),
        ("avg", 25.0),
        ("sum", 100.0),
        ("min", 10.0),
        ("max", 40.0),
        ("count", 4.0),
        ("per_minute", 4.0 / 60.0),
    ] {
        let value = aggregate(
            &db,
            project_id,
            &token,
            "api.latency",
            "distribution",
            agg,
            at,
        )
        .await;
        let value = value.as_f64().unwrap_or_else(|| panic!("{agg}: {value}"));
        assert!(
            (value - expected).abs() < 1e-9,
            "{agg}: {value} != {expected}"
        );
    }

    // A bucket with no samples has no percentile: a gap, not a zero.
    let body = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics/timeseries?name=api.latency&type=distribution&aggregate=p95&period=24h"),
        &token,
    )
    .await;
    assert_eq!(value_at(&body["series"][0], at - 3 * HOUR), Value::Null);
}

#[actix_web::test]
async fn a_gauge_has_min_max_avg_sum_and_count() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    let at = two_hours_ago();
    store(
        &db.pool,
        project_id,
        json!([
            {"timestamp": at, "name": "queue.depth", "type": "gauge", "value": 4},
            {"timestamp": at + 30, "name": "queue.depth", "type": "gauge", "value": 10},
            {"timestamp": at + 60, "name": "queue.depth", "type": "gauge", "value": 1},
        ]),
    )
    .await;

    // Sentry's Explore offers a gauge its sum and count too.
    for (agg, expected) in [
        ("min", 1.0),
        ("max", 10.0),
        ("avg", 5.0),
        ("sum", 15.0),
        ("count", 3.0),
    ] {
        let value = aggregate(&db, project_id, &token, "queue.depth", "gauge", agg, at).await;
        assert_eq!(value, json!(expected), "{agg}");
    }
}

#[actix_web::test]
async fn an_aggregate_the_type_has_not_is_refused() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;

    // Sentry: counters sum and rates, gauges no percentile, distributions
    // everything.
    for (ty, agg) in [
        ("counter", "p95"),
        ("counter", "avg"),
        ("counter", "count"),
        ("gauge", "p50"),
        ("distribution", "median"),
    ] {
        let (status, body) = get(
            &db.pool,
            &format!(
                "/api/projects/{project_id}/metrics/timeseries?name=m&type={ty}&aggregate={agg}"
            ),
            &token,
        )
        .await;
        assert_eq!(status, 400, "{ty} {agg}: {body}");
        assert_eq!(body["error"]["fields"][0]["field"], "aggregate", "{body}");
    }
}

/// A counter sent from two queues and from none.
async fn queued_jobs(db: &TestDb, project_id: i32) -> i64 {
    let at = two_hours_ago();
    let queue = |q: &str| json!({"queue": attr(json!(q)), "retry": attr(json!(false))});
    store(
        &db.pool,
        project_id,
        json!([
            {"timestamp": at, "name": "jobs", "type": "counter", "value": 1, "attributes": queue("emails"), "span_id": "b0e6f15b45c36b12"},
            {"timestamp": at + 1, "name": "jobs", "type": "counter", "value": 1, "attributes": queue("emails")},
            {"timestamp": at + 2, "name": "jobs", "type": "counter", "value": 5, "attributes": queue("sms")},
            {"timestamp": at + 3, "name": "jobs", "type": "counter", "value": 7},
        ]),
    )
    .await;
    at
}

#[actix_web::test]
async fn grouping_by_an_attribute_gives_one_series_per_value() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    let at = queued_jobs(&db, project_id).await;

    let body = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics/timeseries?name=jobs&type=counter&aggregate=sum&period=24h&group_by=queue"),
        &token,
    )
    .await;

    // The groups with the most samples first; no value is its own group,
    // which loses ties.
    let series = body["series"].as_array().unwrap();
    let groups: Vec<(Value, Value)> = series
        .iter()
        .map(|s| (s["group"].clone(), value_at(s, at)))
        .collect();
    assert_eq!(
        groups,
        vec![
            (json!("emails"), json!(2.0)),
            (json!("sms"), json!(5.0)),
            (Value::Null, json!(7.0)),
        ]
    );
}

#[actix_web::test]
async fn grouping_keeps_the_five_largest_groups() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    let at = two_hours_ago();
    // Route `rN` sent N times.
    let items: Vec<Value> = (1..=7)
        .flat_map(|n| {
            (0..n).map(move |_| {
                json!({"timestamp": at, "name": "hits", "type": "counter", "value": 1,
                       "attributes": {"route": attr(json!(format!("r{n}")))}})
            })
        })
        .collect();
    store(&db.pool, project_id, json!(items)).await;

    let body = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics/timeseries?name=hits&type=counter&aggregate=sum&period=24h&group_by=route"),
        &token,
    )
    .await;

    let groups: Vec<&str> = body["series"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["group"].as_str().unwrap())
        .collect();
    assert_eq!(groups, ["r7", "r6", "r5", "r4", "r3"]);
}

#[actix_web::test]
async fn a_query_filters_on_attributes() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    let at = queued_jobs(&db, project_id).await;

    for (query, expected) in [
        ("queue:sms", 5.0),
        ("queue:emails", 2.0),
        ("queue:%22emails%22", 2.0),
        ("queue:emails%20retry:false", 2.0),
        ("queue:none", 0.0),
    ] {
        let value = {
            let body = ok(
                &db.pool,
                &format!("/api/projects/{project_id}/metrics/timeseries?name=jobs&type=counter&aggregate=sum&period=24h&query={query}"),
                &token,
            )
            .await;
            value_at(&body["series"][0], at)
        };
        assert_eq!(value, json!(expected), "{query}");
    }

    let (status, body) = get(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics/timeseries?name=jobs&type=counter&aggregate=sum&query=queue"),
        &token,
    )
    .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["error"]["fields"][0]["field"], "query");
}

#[actix_web::test]
async fn the_samples_list_each_value_with_its_trace_newest_first() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    queued_jobs(&db, project_id).await;

    let body = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics/samples?name=jobs&type=counter&period=24h&query=queue:emails"),
        &token,
    )
    .await;

    assert_eq!(body["total_count"], 2);
    let items = body["items"].as_array().unwrap();
    assert_eq!(items[0]["span_id"], Value::Null);
    assert_eq!(items[1]["span_id"], "b0e6f15b45c36b12");
    assert_eq!(items[1]["trace_id"], "5b8efff798038103d269b633813fc60c");
    assert_eq!(items[1]["value"], 1.0);
    assert_eq!(items[1]["attributes"]["queue"]["value"], "emails");
}

#[actix_web::test]
async fn the_attributes_are_the_keys_a_metric_was_sent_with() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    queued_jobs(&db, project_id).await;

    let body = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics/attributes?name=jobs&type=counter&period=24h"),
        &token,
    )
    .await;

    assert_eq!(body, json!(["queue", "retry"]));
}

/// Metrics are new: every role that could read logs can read them, so a
/// member does not lose a page their admin never had the chance to grant.
#[cfg(feature = "sqlite")]
#[actix_web::test]
async fn the_migration_lets_whoever_reads_logs_read_metrics() {
    use sqlx::migrate::Migrator;
    use std::borrow::Cow;

    // The migration that adds metrics, and with them their permission.
    const VERSION: i64 = 20261216000000;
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

    // Writing logs implies reading them, so an editor reads metrics too.
    for (name, resource, action) in [
        ("Reader", "logs", "read"),
        ("Editor", "logs", "update"),
        ("Triage", "issues", "read"),
    ] {
        let role: i64 = sqlx::query_scalar("INSERT INTO roles (name) VALUES ($1) RETURNING id")
            .bind(name)
            .fetch_one(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO role_permissions (role_id, resource, action) VALUES ($1, $2, $3)")
            .bind(role)
            .bind(resource)
            .bind(action)
            .execute(&pool)
            .await
            .unwrap();
    }

    all.run(&pool).await.unwrap();

    let readers: Vec<String> = sqlx::query_scalar(
        "SELECT r.name FROM roles r JOIN role_permissions p ON p.role_id = r.id \
         WHERE p.resource = 'metrics' AND p.action = 'read' ORDER BY r.name",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(readers, ["Editor", "Reader"]);
}

#[actix_web::test]
async fn the_last_hour_reads_minute_by_minute() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    let at = (Utc::now().timestamp() - 600).div_euclid(60) * 60 + 5;
    store(
        &db.pool,
        project_id,
        json!([
            {"timestamp": at as f64, "name": "jobs", "type": "counter", "value": 2},
            {"timestamp": (at - 120) as f64, "name": "jobs", "type": "counter", "value": 3},
        ]),
    )
    .await;

    for (period, interval) in [("1h", 60), ("6h", 300)] {
        let body = ok(
            &db.pool,
            &format!("/api/projects/{project_id}/metrics/timeseries?name=jobs&type=counter&aggregate=sum&period={period}"),
            &token,
        )
        .await;
        assert_eq!(body["interval_seconds"], interval, "{period}");
    }
    let body = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics/timeseries?name=jobs&type=counter&aggregate=sum&period=1h"),
        &token,
    )
    .await;
    // Each sample in its own minute.
    let minute = |start: i64| {
        let bucket = chrono::DateTime::from_timestamp(start, 0).unwrap();
        body["series"][0]["points"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| {
                chrono::DateTime::parse_from_rfc3339(p["bucket"].as_str().unwrap()).unwrap()
                    == bucket
            })
            .unwrap()["value"]
            .clone()
    };
    assert_eq!(minute(at - 5), 2.0);
    assert_eq!(minute(at - 125), 3.0);
    assert_eq!(minute(at - 65), 0.0);
}

#[actix_web::test]
async fn a_sampled_metric_counts_for_what_it_stands_for() {
    // `sentry.client_sample_rate` 0.25: each sample stands for four, as
    // Sentry extrapolates them. Min and max are still what was seen.
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    let at = two_hours_ago();
    let rate = |r: f64| json!({"sentry.client_sample_rate": {"type": "double", "value": r}});
    store(
        &db.pool,
        project_id,
        json!([
            {"timestamp": at, "name": "latency", "type": "distribution", "value": 2, "attributes": rate(0.25)},
            {"timestamp": at + 30, "name": "latency", "type": "distribution", "value": 1},
            // Out of (0, 1]: read as unsampled, as Relay does.
            {"timestamp": at + 60, "name": "latency", "type": "distribution", "value": 1, "attributes": rate(0.0)},
            // So small that it stands for more than a float holds: unsampled
            // too, or every sum over it is infinite.
            {"timestamp": at + 90, "name": "latency", "type": "distribution", "value": 1, "attributes": rate(1e-310)},
        ]),
    )
    .await;

    for (agg, expected) in [("sum", 11.0), ("count", 7.0), ("min", 1.0), ("max", 2.0)] {
        let value = aggregate(&db, project_id, &token, "latency", "distribution", agg, at).await;
        assert_eq!(value, json!(expected), "{agg}");
    }
    let gauge = |v: i64, r: f64| json!({"timestamp": at, "name": "depth", "type": "gauge", "value": v, "attributes": rate(r)});
    store(&db.pool, project_id, json!([gauge(10, 0.5), gauge(1, 1.0)])).await;
    // (10 * 2 + 1) / 3
    let value = aggregate(&db, project_id, &token, "depth", "gauge", "avg", at).await;
    assert_eq!(value, json!(7.0));
}

#[actix_web::test]
async fn a_name_sent_in_two_units_is_two_metrics() {
    // Sentry identifies a metric by name, type and unit.
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    let at = two_hours_ago();
    store(
        &db.pool,
        project_id,
        json!([
            {"timestamp": at, "name": "latency", "type": "distribution", "value": 2, "unit": "second"},
            {"timestamp": at, "name": "latency", "type": "distribution", "value": 500, "unit": "millisecond"},
            {"timestamp": at, "name": "latency", "type": "distribution", "value": 7},
        ]),
    )
    .await;

    let list = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics?period=24h"),
        &token,
    )
    .await;
    let units: Vec<&Value> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|m| &m["unit"])
        .collect();
    assert_eq!(
        units,
        [&json!(null), &json!("millisecond"), &json!("second")]
    );

    let sum = |unit: &str| {
        let pool = db.pool.clone();
        let token = token.clone();
        let unit = unit.to_owned();
        async move {
            let body = ok(
                &pool,
                &format!("/api/projects/{project_id}/metrics/timeseries?name=latency&type=distribution&aggregate=sum&period=24h{unit}"),
                &token,
            )
            .await;
            value_at(&body["series"][0], at)
        }
    };
    assert_eq!(sum("&unit=millisecond").await, json!(500.0));
    assert_eq!(sum("&unit=none").await, json!(7.0));
    // No unit named: all of them, as before units were told apart.
    assert_eq!(sum("").await, json!(509.0));

    let samples = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics/samples?name=latency&type=distribution&period=24h&unit=second"),
        &token,
    )
    .await;
    assert_eq!(samples["total_count"], 1);
}

#[actix_web::test]
async fn several_aggregates_are_one_series_each() {
    // Sentry's Explore draws p50, p95 and p99 on one chart.
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    let at = two_hours_ago();
    store(
        &db.pool,
        project_id,
        json!([30, 10, 40, 20]
            .iter()
            .map(|v| json!({"timestamp": at, "name": "api.latency", "type": "distribution", "value": v}))
            .collect::<Vec<_>>()),
    )
    .await;

    let body = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics/timeseries?name=api.latency&type=distribution&aggregate=p50,max&period=24h"),
        &token,
    )
    .await;

    let series: Vec<(Value, Value, Value)> = body["series"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["aggregate"].clone(), s["group"].clone(), value_at(s, at)))
        .collect();
    assert_eq!(
        series,
        [
            (json!("p50"), Value::Null, json!(25.0)),
            (json!("max"), Value::Null, json!(40.0)),
        ]
    );
}

#[actix_web::test]
async fn several_aggregates_split_by_group_are_one_series_per_pair() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    let at = queued_jobs(&db, project_id).await;

    let body = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics/timeseries?name=jobs&type=counter&aggregate=sum,per_minute&period=24h&group_by=queue"),
        &token,
    )
    .await;

    let pairs: Vec<(Value, Value)> = body["series"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["aggregate"].clone(), s["group"].clone()))
        .collect();
    // Five series at most, as a chart has five colours: two groups each.
    assert_eq!(
        pairs,
        [
            (json!("sum"), json!("emails")),
            (json!("sum"), json!("sms")),
            (json!("per_minute"), json!("emails")),
            (json!("per_minute"), json!("sms")),
        ]
    );
    let _ = at;

    // More aggregates than five series hold keep one group each.
    let body = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics/timeseries?name=jobs&type=counter&aggregate=sum,per_second,per_minute&period=24h&group_by=queue"),
        &token,
    )
    .await;
    let groups: Vec<&Value> = body["series"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| &s["group"])
        .collect();
    assert_eq!(groups, [&json!("emails"); 3]);
}

#[actix_web::test]
async fn one_aggregate_the_type_has_not_refuses_the_list() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    for list in ["sum,p95", "sum,", ""] {
        let (status, body) = get(
            &db.pool,
            &format!(
                "/api/projects/{project_id}/metrics/timeseries?name=m&type=counter&aggregate={list}"
            ),
            &token,
        )
        .await;
        assert_eq!(status, 400, "{list}: {body}");
        assert_eq!(body["error"]["fields"][0]["field"], "aggregate", "{body}");
    }
}

#[actix_web::test]
async fn the_samples_sort_by_time_or_value() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    queued_jobs(&db, project_id).await;

    let values = |body: Value| -> Vec<f64> {
        body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["value"].as_f64().unwrap())
            .collect()
    };
    let uri = |sort: &str| {
        format!(
            "/api/projects/{project_id}/metrics/samples?name=jobs&type=counter&period=24h{sort}"
        )
    };
    assert_eq!(
        values(ok(&db.pool, &uri(""), &token).await),
        [7.0, 5.0, 1.0, 1.0]
    );
    assert_eq!(
        values(ok(&db.pool, &uri("&sort=-timestamp"), &token).await),
        [7.0, 5.0, 1.0, 1.0]
    );
    let oldest = ok(&db.pool, &uri("&sort=timestamp"), &token).await;
    assert_eq!(oldest["items"][0]["span_id"], "b0e6f15b45c36b12");
    assert_eq!(values(oldest), [1.0, 1.0, 5.0, 7.0]);
    assert_eq!(
        values(ok(&db.pool, &uri("&sort=-value"), &token).await),
        [7.0, 5.0, 1.0, 1.0]
    );
    assert_eq!(
        values(ok(&db.pool, &uri("&sort=value"), &token).await),
        [1.0, 1.0, 5.0, 7.0]
    );

    // An unknown sort is refused by the query parser, as every typed sort is.
    let app = crate::common::app_with_config(&db.pool, crate::common::config()).await;
    let req = test::TestRequest::get()
        .uri(&uri("&sort=random"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status().as_u16(), 400);
}

/// A distribution sent from two routes and from none.
async fn routed_latencies(db: &TestDb, project_id: i32) {
    let at = two_hours_ago();
    let route = |r: &str| json!({"route": attr(json!(r))});
    store(
        &db.pool,
        project_id,
        json!([
            {"timestamp": at, "name": "latency", "type": "distribution", "value": 10, "attributes": route("a")},
            {"timestamp": at, "name": "latency", "type": "distribution", "value": 20, "attributes": route("a")},
            {"timestamp": at, "name": "latency", "type": "distribution", "value": 30, "attributes": route("a")},
            {"timestamp": at, "name": "latency", "type": "distribution", "value": 40, "attributes": route("b")},
            {"timestamp": at, "name": "latency", "type": "distribution", "value": 50},
        ]),
    )
    .await;
}

#[actix_web::test]
async fn the_aggregates_fold_the_whole_window_into_one_row() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    routed_latencies(&db, project_id).await;

    let body = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics/aggregates?name=latency&type=distribution&aggregate=sum,p50&period=24h"),
        &token,
    )
    .await;

    assert_eq!(
        body,
        json!({"rows": [{"group": null, "values": [150.0, 30.0]}]})
    );
}

#[actix_web::test]
async fn the_aggregates_split_by_group_largest_first() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    routed_latencies(&db, project_id).await;

    let body = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics/aggregates?name=latency&type=distribution&aggregate=sum,p50&period=24h&group_by=route"),
        &token,
    )
    .await;

    // Most samples first; no value is its own group, which loses ties.
    assert_eq!(
        body,
        json!({"rows": [
            {"group": "a", "values": [60.0, 20.0]},
            {"group": "b", "values": [40.0, 40.0]},
            {"group": null, "values": [50.0, 50.0]},
        ]})
    );
}

#[actix_web::test]
async fn the_aggregates_refuse_an_aggregate_the_type_has_not() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;

    let (status, body) = get(
        &db.pool,
        &format!(
            "/api/projects/{project_id}/metrics/aggregates?name=m&type=counter&aggregate=sum,p95"
        ),
        &token,
    )
    .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["error"]["fields"][0]["field"], "aggregate", "{body}");
}

/// The index of the overview bucket holding `at` (epoch seconds).
fn bucket_index(overview: &Value, at: i64) -> usize {
    let interval = overview["interval_seconds"].as_i64().unwrap();
    let bucket = chrono::DateTime::from_timestamp(at.div_euclid(interval) * interval, 0).unwrap();
    overview["series"]
        .as_array()
        .unwrap()
        .iter()
        .position(|p| {
            chrono::DateTime::parse_from_rfc3339(p["bucket"].as_str().unwrap()).unwrap() == bucket
        })
        .unwrap_or_else(|| panic!("no bucket {bucket} in {overview}"))
}

#[actix_web::test]
async fn the_overview_counts_samples_per_bucket_by_type_and_per_metric() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    let at = two_hours_ago();
    let earlier = at - 3 * HOUR;
    let a = at as f64;
    store(
        &db.pool,
        project_id,
        json!([
            {"timestamp": a, "name": "jobs", "type": "counter", "value": 5},
            {"timestamp": a + 1.0, "name": "jobs", "type": "counter", "value": 5},
            {"timestamp": earlier as f64, "name": "jobs", "type": "counter", "value": 1},
            {"timestamp": a, "name": "jobs", "type": "counter", "value": 1, "unit": "second"},
            {"timestamp": a, "name": "memory", "type": "gauge", "value": 10, "unit": "byte"},
            {"timestamp": a, "name": "api.latency", "type": "distribution", "value": 1, "unit": "ms"},
            {"timestamp": a, "name": "api.latency", "type": "distribution", "value": 2, "unit": "ms"},
            {"timestamp": a, "name": "api.latency", "type": "distribution", "value": 3, "unit": "ms"},
        ]),
    )
    .await;

    let body = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics/overview?period=24h"),
        &token,
    )
    .await;

    // The same buckets a timeseries over the window has.
    let timeseries = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics/timeseries?name=jobs&type=counter&aggregate=sum&period=24h"),
        &token,
    )
    .await;
    assert_eq!(body["interval_seconds"], timeseries["interval_seconds"]);
    let buckets = |points: &Value| -> Vec<Value> {
        points
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["bucket"].clone())
            .collect()
    };
    assert_eq!(
        buckets(&body["series"]),
        buckets(&timeseries["series"][0]["points"])
    );

    let series = body["series"].as_array().unwrap();
    let i = bucket_index(&body, at);
    let j = bucket_index(&body, earlier);
    assert_eq!(
        (
            &series[i]["counter"],
            &series[i]["gauge"],
            &series[i]["distribution"]
        ),
        (&json!(3), &json!(1), &json!(3))
    );
    assert_eq!(
        (
            &series[j]["counter"],
            &series[j]["gauge"],
            &series[j]["distribution"]
        ),
        (&json!(1), &json!(0), &json!(0))
    );
    let total: i64 = series
        .iter()
        .map(|p| {
            p["counter"].as_i64().unwrap()
                + p["gauge"].as_i64().unwrap()
                + p["distribution"].as_i64().unwrap()
        })
        .sum();
    assert_eq!(total, 8);

    // One trend per metric, ordered as the list, counts aligned with the series.
    let trends = body["trends"].as_array().unwrap();
    let keys: Vec<(Value, Value, Value)> = trends
        .iter()
        .map(|t| {
            (
                t["name"].clone(),
                t["metric_type"].clone(),
                t["unit"].clone(),
            )
        })
        .collect();
    assert_eq!(
        keys,
        vec![
            (
                json!("api.latency"),
                json!("distribution"),
                json!("millisecond")
            ),
            (json!("jobs"), json!("counter"), Value::Null),
            (json!("jobs"), json!("counter"), json!("second")),
            (json!("memory"), json!("gauge"), json!("byte")),
        ]
    );
    for trend in trends {
        assert_eq!(trend["counts"].as_array().unwrap().len(), series.len());
    }
    let jobs = &trends[1]["counts"];
    assert_eq!((&jobs[i], &jobs[j]), (&json!(2), &json!(1)));
    assert_eq!(
        jobs.as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_i64)
            .sum::<i64>(),
        3
    );
    assert_eq!(trends[0]["counts"][i], 3);

    assert_eq!(body["current"]["metrics"], 4);
    assert_eq!(body["current"]["samples"], 8);
    let last_seen = body["current"]["last_seen"].as_str().unwrap();
    assert_eq!(
        chrono::DateTime::parse_from_rfc3339(last_seen)
            .unwrap()
            .timestamp(),
        at + 1
    );
}

#[actix_web::test]
async fn the_overview_compares_with_the_window_before() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    let now = Utc::now().timestamp();
    let before = (now - 30 * HOUR) as f64;
    store(
        &db.pool,
        project_id,
        json!([
            {"timestamp": two_hours_ago() as f64, "name": "jobs", "type": "counter", "value": 1},
            {"timestamp": before, "name": "old", "type": "counter", "value": 1},
            {"timestamp": before + 1.0, "name": "old", "type": "counter", "value": 1},
            {"timestamp": before, "name": "jobs", "type": "counter", "value": 1},
            // Older than both windows.
            {"timestamp": (now - 50 * HOUR) as f64, "name": "ancient", "type": "gauge", "value": 1},
        ]),
    )
    .await;

    let body = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics/overview?period=24h"),
        &token,
    )
    .await;

    assert_eq!(body["current"]["metrics"], 1, "{body}");
    assert_eq!(body["current"]["samples"], 1, "{body}");
    assert_eq!(body["previous"]["metrics"], 2, "{body}");
    assert_eq!(body["previous"]["samples"], 3, "{body}");
    let last_seen = body["previous"]["last_seen"].as_str().unwrap();
    assert_eq!(
        chrono::DateTime::parse_from_rfc3339(last_seen)
            .unwrap()
            .timestamp(),
        before as i64 + 1
    );
    let names: Vec<&Value> = body["trends"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| &t["name"])
        .collect();
    assert_eq!(names, [&json!("jobs")]);

    // An empty window reports nothing seen.
    let empty = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics/overview?period=1h"),
        &token,
    )
    .await;
    assert_eq!(empty["current"]["samples"], 0);
    assert_eq!(empty["current"]["last_seen"], Value::Null);
    assert_eq!(empty["series"].as_array().unwrap().len(), 61);
    assert_eq!(empty["trends"], json!([]));
}

#[actix_web::test]
async fn the_overview_narrows_to_an_environment() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = project(&db).await;
    let at = two_hours_ago() as f64;
    let before = (Utc::now().timestamp() - 30 * HOUR) as f64;
    let prod = json!({"sentry.environment": attr(json!("production"))});
    store(
        &db.pool,
        project_id,
        json!([
            {"timestamp": at, "name": "jobs", "type": "counter", "value": 1, "attributes": prod},
            {"timestamp": at, "name": "jobs", "type": "counter", "value": 1},
            {"timestamp": at, "name": "memory", "type": "gauge", "value": 1},
            {"timestamp": before, "name": "jobs", "type": "counter", "value": 1, "attributes": prod},
            {"timestamp": before, "name": "memory", "type": "gauge", "value": 1},
        ]),
    )
    .await;

    let body = ok(
        &db.pool,
        &format!("/api/projects/{project_id}/metrics/overview?period=24h&environment=production"),
        &token,
    )
    .await;

    assert_eq!(body["current"]["metrics"], 1, "{body}");
    assert_eq!(body["current"]["samples"], 1, "{body}");
    assert_eq!(body["previous"]["samples"], 1, "{body}");
    let i = bucket_index(&body, at as i64);
    assert_eq!(body["series"][i]["counter"], 1);
    assert_eq!(body["series"][i]["gauge"], 0);
    let trends = body["trends"].as_array().unwrap();
    assert_eq!(trends.len(), 1);
    assert_eq!(trends[0]["counts"][i], 1);
}
