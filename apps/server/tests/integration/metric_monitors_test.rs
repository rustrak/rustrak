//! Metric monitors (#613): a threshold on a metric query, evaluated every
//! minute over its window. Crossing it opens an issue through the regular
//! digest, as Sentry's metric monitors do; going back resolves it.

use crate::common::{TestDb, create_test_token};
use actix_web::test;
use chrono::{DateTime, Duration, Utc};
use rustrak::db::DbPool;
use rustrak::digest::processors::{ProcessorCtx, TraceMetricsProcessor};
use rustrak::models::CreateProject;
use rustrak::models::project::Product;
use rustrak::services::ProjectService;
use serde_json::{Value, json};
use uuid::Uuid;

struct Setup {
    db: TestDb,
    project_id: i32,
    token: String,
    ingest: tempfile::TempDir,
}

async fn setup() -> Setup {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = ProjectService::create(
        &db.pool,
        CreateProject {
            name: format!("Monitors {}", Uuid::new_v4()),
            slug: None,
            platform: None,
        },
    )
    .await
    .unwrap()
    .id;
    Setup {
        db,
        project_id,
        token,
        ingest: tempfile::tempdir().unwrap(),
    }
}

async fn call(s: &Setup, method: &str, uri: &str, body: Option<Value>) -> (u16, Value) {
    let app = crate::common::app_with_config(&s.db.pool, crate::common::config()).await;
    let req = match method {
        "POST" => test::TestRequest::post(),
        "PUT" => test::TestRequest::put(),
        "DELETE" => test::TestRequest::delete(),
        _ => test::TestRequest::get(),
    }
    .uri(uri)
    .insert_header(("Authorization", format!("Bearer {}", s.token)));
    let req = match body {
        Some(body) => req.set_json(body),
        None => req,
    };
    let resp = test::call_service(&app, req.to_request()).await;
    let status = resp.status().as_u16();
    let bytes = test::read_body(resp).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn jobs_above(threshold: f64) -> Value {
    json!({
        "name": "Too many jobs",
        "metric_name": "jobs",
        "metric_type": "counter",
        "aggregate": "sum",
        "window_minutes": 5,
        "comparison": "above",
        "threshold": threshold,
    })
}

async fn create(s: &Setup, body: Value) -> Value {
    let (status, monitor) = call(
        s,
        "POST",
        &format!("/api/projects/{}/metric-monitors", s.project_id),
        Some(body),
    )
    .await;
    assert_eq!(status, 201, "{monitor}");
    monitor
}

/// Samples as they arrive at `received`: a test that moves the clock ahead
/// sends them then, or they would read as clock drift and be moved back.
async fn store_at(pool: &DbPool, project_id: i32, items: Value, received: DateTime<Utc>) {
    let mut items = items;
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
        ingested_at: received,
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

async fn store(pool: &DbPool, project_id: i32, items: Value) {
    store_at(pool, project_id, items, Utc::now()).await;
}

async fn jobs(pool: &DbPool, project_id: i32, at: DateTime<Utc>, values: &[f64]) {
    let items: Vec<Value> = values
        .iter()
        .map(|v| json!({"timestamp": at.timestamp() as f64, "name": "jobs", "type": "counter", "value": v}))
        .collect();
    store_at(pool, project_id, json!(items), at).await;
}

async fn evaluate(s: &Setup, now: DateTime<Utc>) {
    let processors = crate::common::processors_with_config(
        &s.db.pool,
        &rustrak::config::Config {
            ingest_dir: s.ingest.path().to_path_buf(),
            ..crate::common::config()
        },
    );
    rustrak::ingest::pipeline::run_metric_monitors(&processors, &s.db.pool, now)
        .await
        .unwrap();
}

/// Each issue's status and how many events it holds.
async fn issues(pool: &DbPool, project_id: i32) -> Vec<(String, i64)> {
    sqlx::query_as(
        "SELECT i.status, (SELECT COUNT(*) FROM events e WHERE e.issue_id = i.id) \
         FROM issues i WHERE i.project_id = $1",
    )
    .bind(project_id)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn monitor(s: &Setup, id: &Value) -> Value {
    let (status, body) = call(
        s,
        "GET",
        &format!(
            "/api/projects/{}/metric-monitors/{}",
            s.project_id,
            id.as_str().unwrap()
        ),
        None,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    body
}

#[actix_web::test]
async fn a_monitor_is_created_listed_updated_and_deleted() {
    let s = setup().await;
    let created = create(&s, jobs_above(10.0)).await;
    assert_eq!(created["status"], "ok");
    assert_eq!(created["last_value"], Value::Null);
    let base = format!("/api/projects/{}/metric-monitors", s.project_id);

    let (_, list) = call(&s, "GET", &base, None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["name"], "Too many jobs");

    let id = created["id"].as_str().unwrap();
    let mut changed = jobs_above(20.0);
    changed["name"] = json!("Way too many jobs");
    changed["query"] = json!("queue:emails");
    changed["environment"] = json!("production");
    let (status, updated) = call(&s, "PUT", &format!("{base}/{id}"), Some(changed)).await;
    assert_eq!(status, 200, "{updated}");
    assert_eq!(updated["threshold"], 20.0);
    assert_eq!(updated["query"], "queue:emails");
    assert_eq!(updated["environment"], "production");

    let (status, _) = call(&s, "DELETE", &format!("{base}/{id}"), None).await;
    assert_eq!(status, 204);
    let (status, _) = call(&s, "GET", &format!("{base}/{id}"), None).await;
    assert_eq!(status, 404);
}

#[actix_web::test]
async fn a_monitor_that_cannot_be_evaluated_is_refused() {
    let s = setup().await;
    let base = format!("/api/projects/{}/metric-monitors", s.project_id);
    for (field, patch) in [
        ("aggregate", json!({"aggregate": "p95"})),
        ("metric_type", json!({"metric_type": "set"})),
        ("window_minutes", json!({"window_minutes": 7})),
        // Sentry's floor for metric monitors on trace metrics is 5 minutes.
        ("window_minutes", json!({"window_minutes": 1})),
        ("query", json!({"query": "queue"})),
        ("comparison", json!({"comparison": "equal"})),
        ("name", json!({"name": "  "})),
    ] {
        let mut body = jobs_above(10.0);
        for (k, v) in patch.as_object().unwrap() {
            body[k] = v.clone();
        }
        let (status, err) = call(&s, "POST", &base, Some(body)).await;
        assert_eq!(status, 400, "{field}: {err}");
        assert_eq!(err["error"]["fields"][0]["field"], field, "{err}");
    }
}

#[actix_web::test]
async fn crossing_the_threshold_opens_one_issue_and_going_back_resolves_it() {
    let s = setup().await;
    let created = create(&s, jobs_above(5.0)).await;
    let now = Utc::now();

    // 7 jobs in the last 5 minutes: above 5.
    jobs(
        &s.db.pool,
        s.project_id,
        now - Duration::minutes(1),
        &[3.0, 4.0],
    )
    .await;
    evaluate(&s, now).await;
    assert_eq!(
        issues(&s.db.pool, s.project_id).await,
        [("unresolved".into(), 1)]
    );
    let triggered = monitor(&s, &created["id"]).await;
    assert_eq!(triggered["status"], "triggered");
    assert_eq!(triggered["last_value"], 7.0);

    // Still above a minute later: the open issue is not reported again.
    evaluate(&s, now + Duration::minutes(1)).await;
    assert_eq!(
        issues(&s.db.pool, s.project_id).await,
        [("unresolved".into(), 1)]
    );

    // The window has moved past the jobs: a sum of nothing is 0.
    evaluate(&s, now + Duration::minutes(10)).await;
    assert_eq!(
        issues(&s.db.pool, s.project_id).await,
        [("resolved".into(), 1)]
    );
    assert_eq!(monitor(&s, &created["id"]).await["status"], "ok");

    // Crossing it again reopens the same issue, as a regression.
    jobs(
        &s.db.pool,
        s.project_id,
        now + Duration::minutes(11),
        &[9.0],
    )
    .await;
    evaluate(&s, now + Duration::minutes(12)).await;
    assert_eq!(
        issues(&s.db.pool, s.project_id).await,
        [("unresolved".into(), 2)]
    );
}

#[actix_web::test]
async fn only_the_window_and_the_query_are_counted() {
    let s = setup().await;
    let mut body = jobs_above(5.0);
    body["query"] = json!("queue:emails");
    create(&s, body).await;
    let now = Utc::now();

    // Old enough to be out of the 5-minute window.
    jobs(
        &s.db.pool,
        s.project_id,
        now - Duration::minutes(20),
        &[100.0],
    )
    .await;
    // In the window, but another queue.
    store(
        &s.db.pool,
        s.project_id,
        json!([{"timestamp": (now - Duration::minutes(1)).timestamp() as f64, "name": "jobs", "type": "counter", "value": 100,
                "attributes": {"queue": {"value": "sms", "type": "string"}}}]),
    )
    .await;
    evaluate(&s, now).await;

    assert!(issues(&s.db.pool, s.project_id).await.is_empty());
}

#[actix_web::test]
async fn a_percentile_below_its_threshold_triggers_a_below_monitor() {
    let s = setup().await;
    let created = create(
        &s,
        json!({
            "name": "Latency fell off a cliff",
            "metric_name": "api.latency",
            "metric_type": "distribution",
            "aggregate": "p95",
            "window_minutes": 15,
            "comparison": "below",
            "threshold": 50,
        }),
    )
    .await;
    let now = Utc::now();
    let at = (now - Duration::minutes(2)).timestamp() as f64;
    store(
        &s.db.pool,
        s.project_id,
        json!([10, 20, 30, 40]
            .iter()
            .map(|v| json!({"timestamp": at, "name": "api.latency", "type": "distribution", "value": v}))
            .collect::<Vec<_>>()),
    )
    .await;

    evaluate(&s, now).await;

    let triggered = monitor(&s, &created["id"]).await;
    assert_eq!(triggered["status"], "triggered");
    assert!((triggered["last_value"].as_f64().unwrap() - 38.5).abs() < 1e-9);
    assert_eq!(issues(&s.db.pool, s.project_id).await.len(), 1);
}

#[actix_web::test]
async fn a_window_with_no_samples_leaves_a_percentile_monitor_as_it_was() {
    let s = setup().await;
    let created = create(
        &s,
        json!({
            "name": "Latency",
            "metric_name": "api.latency",
            "metric_type": "distribution",
            "aggregate": "p95",
            "window_minutes": 5,
            "comparison": "below",
            "threshold": 50,
        }),
    )
    .await;

    // No samples: no p95, which is not "below 50".
    evaluate(&s, Utc::now()).await;

    let after = monitor(&s, &created["id"]).await;
    assert_eq!(after["status"], "ok");
    assert_eq!(after["last_value"], Value::Null);
    assert!(issues(&s.db.pool, s.project_id).await.is_empty());
}

#[actix_web::test]
async fn a_project_with_metrics_off_is_not_evaluated() {
    let s = setup().await;
    // Below 1 job: with metrics off nothing arrives, which must not read as
    // a quiet queue.
    let mut body = jobs_above(1.0);
    body["comparison"] = json!("below");
    create(&s, body).await;
    ProjectService::update(
        &s.db.pool,
        s.project_id,
        rustrak::models::UpdateProject {
            disabled_products: Some(vec![Product::Metrics]),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    evaluate(&s, Utc::now()).await;

    assert!(issues(&s.db.pool, s.project_id).await.is_empty());
}

#[actix_web::test]
async fn a_monitor_that_cannot_be_read_does_not_stop_the_others() {
    let s = setup().await;
    let good = create(&s, jobs_above(5.0)).await;
    let broken = create(&s, jobs_above(5.0)).await;
    // A stored row the evaluator cannot read, whichever runs first.
    sqlx::query("UPDATE metric_monitors SET aggregate = 'bogus' WHERE id = $1")
        .bind(Uuid::parse_str(broken["id"].as_str().unwrap()).unwrap())
        .execute(&s.db.pool)
        .await
        .unwrap();
    let now = Utc::now();
    jobs(&s.db.pool, s.project_id, now - Duration::minutes(1), &[7.0]).await;

    evaluate(&s, now).await;

    assert_eq!(monitor(&s, &good["id"]).await["status"], "triggered");
    assert_eq!(
        issues(&s.db.pool, s.project_id).await,
        [("unresolved".into(), 1)]
    );
}

#[actix_web::test]
async fn an_issue_resolved_by_hand_while_still_breached_is_reopened() {
    let s = setup().await;
    create(&s, jobs_above(5.0)).await;
    let now = Utc::now();
    jobs(&s.db.pool, s.project_id, now - Duration::minutes(1), &[7.0]).await;
    evaluate(&s, now).await;

    sqlx::query("UPDATE issues SET status = 'resolved' WHERE project_id = $1")
        .bind(s.project_id)
        .execute(&s.db.pool)
        .await
        .unwrap();
    evaluate(&s, now + Duration::minutes(1)).await;
    assert_eq!(
        issues(&s.db.pool, s.project_id).await,
        [("unresolved".into(), 2)]
    );

    // Archived on purpose: left alone, not reported every minute.
    sqlx::query("UPDATE issues SET status = 'ignored' WHERE project_id = $1")
        .bind(s.project_id)
        .execute(&s.db.pool)
        .await
        .unwrap();
    evaluate(&s, now + Duration::minutes(2)).await;
    assert_eq!(
        issues(&s.db.pool, s.project_id).await,
        [("ignored".into(), 2)]
    );
}

#[actix_web::test]
async fn a_triggered_monitor_whose_event_was_lost_reports_again() {
    // The status is saved before the breach's event is: a restart between
    // the two leaves the monitor triggered with no issue behind it.
    let s = setup().await;
    let created = create(&s, jobs_above(5.0)).await;
    sqlx::query("UPDATE metric_monitors SET status = 'triggered' WHERE id = $1")
        .bind(Uuid::parse_str(created["id"].as_str().unwrap()).unwrap())
        .execute(&s.db.pool)
        .await
        .unwrap();
    let now = Utc::now();
    jobs(&s.db.pool, s.project_id, now - Duration::minutes(1), &[7.0]).await;

    evaluate(&s, now).await;

    assert_eq!(
        issues(&s.db.pool, s.project_id).await,
        [("unresolved".into(), 1)]
    );
}

#[actix_web::test]
async fn a_monitor_reads_only_its_unit() {
    let s = setup().await;
    let mut body = jobs_above(5.0);
    body["metric_unit"] = json!("second");
    let created = create(&s, body).await;
    assert_eq!(created["metric_unit"], "second");
    let now = Utc::now();
    store(
        &s.db.pool,
        s.project_id,
        json!([
            {"timestamp": (now - Duration::minutes(1)).timestamp() as f64, "name": "jobs", "type": "counter", "value": 9, "unit": "millisecond"},
            {"timestamp": (now - Duration::minutes(1)).timestamp() as f64, "name": "jobs", "type": "counter", "value": 1, "unit": "second"},
        ]),
    )
    .await;

    evaluate(&s, now).await;

    let after = monitor(&s, &created["id"]).await;
    assert_eq!(after["last_value"], 1.0);
    assert_eq!(after["status"], "ok");
}

/// A monitor over the threshold, its issue open.
async fn triggered(s: &Setup) -> (Value, DateTime<Utc>) {
    let created = create(s, jobs_above(5.0)).await;
    let now = Utc::now();
    jobs(&s.db.pool, s.project_id, now - Duration::minutes(1), &[7.0]).await;
    evaluate(s, now).await;
    assert_eq!(
        issues(&s.db.pool, s.project_id).await,
        [("unresolved".into(), 1)]
    );
    (created, now)
}

#[actix_web::test]
async fn deleting_a_triggered_monitor_resolves_its_issue() {
    let s = setup().await;
    let (created, _) = triggered(&s).await;

    let (status, _) = call(
        &s,
        "DELETE",
        &format!(
            "/api/projects/{}/metric-monitors/{}",
            s.project_id,
            created["id"].as_str().unwrap()
        ),
        None,
    )
    .await;

    assert_eq!(status, 204);
    // Nothing would ever close it otherwise.
    assert_eq!(
        issues(&s.db.pool, s.project_id).await,
        [("resolved".into(), 1)]
    );
}

#[actix_web::test]
async fn changing_a_triggered_monitor_starts_it_over() {
    let s = setup().await;
    let (created, now) = triggered(&s).await;
    let uri = format!(
        "/api/projects/{}/metric-monitors/{}",
        s.project_id,
        created["id"].as_str().unwrap()
    );

    let (status, updated) = call(&s, "PUT", &uri, Some(jobs_above(6.0))).await;

    // The old rule's issue closes; the new rule is read afresh.
    assert_eq!(status, 200, "{updated}");
    assert_eq!(updated["status"], "ok");
    assert_eq!(updated["last_value"], Value::Null);
    assert_eq!(
        issues(&s.db.pool, s.project_id).await,
        [("resolved".into(), 1)]
    );
    evaluate(&s, now + Duration::minutes(1)).await;
    assert_eq!(
        issues(&s.db.pool, s.project_id).await,
        [("unresolved".into(), 2)]
    );
}

#[actix_web::test]
async fn a_monitor_on_a_project_that_does_not_exist_is_not_found() {
    let s = setup().await;
    let (status, body) = call(
        &s,
        "POST",
        "/api/projects/999999/metric-monitors",
        Some(jobs_above(5.0)),
    )
    .await;
    assert_eq!(status, 404, "{body}");
}

#[actix_web::test]
async fn a_long_window_is_read_less_often() {
    // Sentry's `get_alert_resolution`: a day's window every 15 minutes.
    let s = setup().await;
    let mut body = jobs_above(5.0);
    body["window_minutes"] = json!(1440);
    let created = create(&s, body).await;
    let now = Utc::now();
    let last = |m: Value| m["last_evaluated_at"].clone();

    evaluate(&s, now).await;
    let first = last(monitor(&s, &created["id"]).await);
    assert_ne!(first, Value::Null);

    evaluate(&s, now + Duration::minutes(5)).await;
    assert_eq!(last(monitor(&s, &created["id"]).await), first);

    evaluate(&s, now + Duration::minutes(15)).await;
    assert_ne!(last(monitor(&s, &created["id"]).await), first);
}
