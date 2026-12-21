//! N+1 queries, from the transaction an SDK sends to the performance issue
//! and its alerts: ingest stores the transaction and hands its spans over,
//! the performance stage spools an occurrence, the error digest groups it.

use crate::common::TestDb;
use actix_web::test;
use chrono::Utc;
use rustrak::app::AppState;
use rustrak::config::{Config, NPlusOneConfig};
use rustrak::db::DbPool;
use rustrak::digest::performance::PerformanceIssues;
use rustrak::digest::processors::ProcessorCtx;
use rustrak::models::rbac::{Action, Resource};
use rustrak::models::{
    AlertRuleChannelInput, AlertType, CreateAlertIntegration, CreateAlertRule, CreateProject,
    Permission, Project, ProviderType,
};
use rustrak::pagination::{IssueCategory, IssueFilter, IssueSort, SortOrder};
use rustrak::services::scope::Scope;
use rustrak::services::{AlertService, IssueService, ProjectService, RoleService, StatsService};
use serde_json::{Value, json};
use uuid::Uuid;

struct Setup {
    db: TestDb,
    project: Project,
    state: AppState,
    _ingest: tempfile::TempDir,
}

async fn setup() -> Setup {
    setup_with(NPlusOneConfig::default()).await
}

async fn setup_with(n_plus_one: NPlusOneConfig) -> Setup {
    setup_config(|config| Config {
        n_plus_one,
        ..config
    })
    .await
}

async fn setup_config(configure: impl FnOnce(Config) -> Config) -> Setup {
    let db = TestDb::new().await;
    let project = ProjectService::create(
        &db.pool,
        CreateProject {
            name: format!("N+1 {}", Uuid::new_v4()),
            slug: None,
            platform: None,
        },
    )
    .await
    .unwrap();
    let ingest = tempfile::tempdir().unwrap();
    let config = configure(crate::common::config_with_ingest_dir(ingest.path()));
    let state = crate::common::state(&db.pool, config).await;
    Setup {
        db,
        project,
        state,
        _ingest: ingest,
    }
}

const ROOT: &str = "a000000000000000";
const VIEW: &str = "b000000000000000";
const AUTHOR_SHAPE: &str = "SELECT * FROM authors WHERE id = %s LIMIT %s";

/// A transaction of `name` whose view loads the posts, then each one's
/// author: `repeats` queries of 12 ms. With five or more, an N+1.
fn transaction(name: &str, repeats: u32) -> Value {
    transaction_under(name, name, repeats)
}

/// [`transaction`], its view span described as `view`.
fn transaction_under(name: &str, view: &str, repeats: u32) -> Value {
    let start = Utc::now().timestamp() as f64 - 10.0;
    let mut clock = start + 0.001;
    let mut spans = vec![json!({
        "span_id": VIEW,
        "parent_span_id": ROOT,
        "op": "view.process_action.action_controller",
        "description": view,
        "start_timestamp": start,
        "timestamp": start + 1.0,
    })];
    let mut query = |n: u32, description: String, ms: f64| {
        spans.push(json!({
            "span_id": format!("{:016x}", 0xc000_0000_u64 + u64::from(n)),
            "parent_span_id": VIEW,
            "op": "db.sql.active_record",
            "description": description,
            "start_timestamp": clock,
            "timestamp": clock + ms / 1000.0,
            "data": { "db.system": "postgresql" },
        }));
        clock += ms / 1000.0;
    };
    query(
        0,
        r#"SELECT "posts".* FROM "posts" WHERE "posts"."status" = 'published'"#.to_string(),
        4.0,
    );
    for i in 1..=repeats {
        query(
            i,
            format!(r#"SELECT "authors".* FROM "authors" WHERE "authors"."id" = {i} LIMIT 1"#),
            12.0,
        );
    }
    json!({
        "type": "transaction",
        "transaction": name,
        "platform": "ruby",
        "environment": "production",
        "release": "web@1.2.0",
        "start_timestamp": start,
        "timestamp": start + 1.0,
        "contexts": { "trace": {
            "trace_id": "0123456789abcdef0123456789abcdef",
            "span_id": ROOT,
            "op": "http.server",
        } },
        "spans": spans,
    })
}

/// Posts `payload` as a transaction envelope with `event_id`, and waits
/// until the performance stage has spooled whatever it found.
async fn send(s: &Setup, event_id: &str, payload: &Value) {
    let body = payload.to_string();
    let envelope = format!(
        "{{\"event_id\":\"{event_id}\"}}\n{{\"type\":\"transaction\",\"length\":{}}}\n{body}",
        body.len()
    );
    post_to(s, "envelope", envelope).await;
    s.state.processors.performance.idle_for_test().await;
}

/// Posts `body` to the project's ingest `path` with its DSN key.
async fn post_to(s: &Setup, path: &str, body: String) {
    let app = crate::common::app_with(&s.state).await;
    let request = test::TestRequest::post()
        .uri(&format!("/api/{}/{path}/", s.project.id))
        .insert_header((
            "X-Sentry-Auth",
            format!(
                "Sentry sentry_key={}, sentry_version=7",
                s.project.sentry_key.simple()
            ),
        ))
        .set_payload(body)
        .to_request();
    assert_eq!(test::call_service(&app, request).await.status(), 200);
}

fn new_id() -> String {
    Uuid::new_v4().simple().to_string()
}

#[derive(sqlx::FromRow, Debug)]
struct IssueRow {
    id: Uuid,
    issue_type: String,
    issue_category: String,
    calculated_type: String,
    calculated_value: String,
    culprit: String,
    level: Option<String>,
    priority: Option<String>,
    status: String,
    digested_event_count: i32,
}

async fn issues(pool: &DbPool, project_id: i32) -> Vec<IssueRow> {
    sqlx::query_as(
        "SELECT id, issue_type, issue_category, calculated_type, calculated_value, culprit, \
         level, priority, status, digested_event_count \
         FROM issues WHERE project_id = $1 ORDER BY digest_order",
    )
    .bind(project_id)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// The project's issues once the digest has counted `events` occurrences.
async fn wait_for_events(s: &Setup, events: i32) -> Vec<IssueRow> {
    crate::common::eventually(|| async {
        let rows = issues(&s.db.pool, s.project.id).await;
        let counted: i32 = rows.iter().map(|r| r.digested_event_count).sum();
        (counted >= events).then_some(rows)
    })
    .await
}

/// Waits for the digest to have taken every spooled occurrence.
async fn wait_for_digest(s: &Setup) {
    let dir = s._ingest.path().to_path_buf();
    crate::common::eventually(|| async { (!crate::common::has_files(&dir)).then_some(()) }).await;
}

#[actix_web::test]
async fn an_n_plus_one_in_a_transaction_becomes_a_performance_issue() {
    let s = setup().await;
    send(&s, &new_id(), &transaction("PostsController#index", 6)).await;

    let rows = wait_for_events(&s, 1).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    let issue = &rows[0];
    assert_eq!(issue.issue_type, "n_plus_one_db");
    assert_eq!(issue.issue_category, "performance");
    assert_eq!(issue.calculated_type, "N+1 Query");
    assert_eq!(issue.calculated_value, AUTHOR_SHAPE);
    assert_eq!(issue.culprit, "PostsController#index");
    // Sentry's N+1 Query is of low priority; its occurrences are `info`.
    assert_eq!(issue.level.as_deref(), Some("info"));
    assert_eq!(issue.priority.as_deref(), Some("low"));

    // The occurrence leads back to the transaction it was found in.
    let (id, transaction, event_type): (Uuid, String, String) =
        sqlx::query_as(r#"SELECT id, "transaction", event_type FROM events WHERE issue_id = $1"#)
            .bind(issue.id)
            .fetch_one(&s.db.pool)
            .await
            .unwrap();
    let data = crate::common::stored_json(&s.db.pool, "events", id).await;
    assert_eq!(transaction, "PostsController#index");
    assert_eq!(event_type, "transaction", "kept out of the error counts");
    let evidence = &data["occurrence"]["evidence"];
    let stored: Uuid = sqlx::query_scalar("SELECT id FROM transactions WHERE project_id = $1")
        .bind(s.project.id)
        .fetch_one(&s.db.pool)
        .await
        .unwrap();
    assert_eq!(evidence["transaction_id"], json!(stored));
    assert_eq!(evidence["repeats"], 6);
    assert_eq!(evidence["duration_ms"].as_f64(), Some(72.0));
    assert_eq!(evidence["offender_span_ids"].as_array().unwrap().len(), 6);
    assert_eq!(evidence["parent_span_id"], VIEW);
    assert_eq!(
        data["contexts"]["trace"]["trace_id"],
        "0123456789abcdef0123456789abcdef"
    );
    assert_eq!(data["environment"], "production");
    assert_eq!(data["release"], "web@1.2.0");
}

#[actix_web::test]
async fn occurrences_group_by_parent_span_and_queries_whatever_the_transaction() {
    let s = setup().await;
    // The same view, reached from two endpoints, then another view.
    for (name, view, repeats) in [
        ("PostsController#index", "posts/list", 6),
        ("FeedController#show", "posts/list", 9),
        ("AuthorsController#show", "authors/show", 6),
    ] {
        send(&s, &new_id(), &transaction_under(name, view, repeats)).await;
    }

    let rows = wait_for_events(&s, 3).await;
    let counts: Vec<i32> = rows.iter().map(|r| r.digested_event_count).collect();
    assert_eq!(counts, [2, 1]);
    // An issue's culprit is its latest occurrence's transaction.
    assert_eq!(rows[0].culprit, "FeedController#show");
}

#[actix_web::test]
async fn the_repeated_query_is_the_group_its_spans_are_stored_under() {
    let s = setup().await;
    send(&s, &new_id(), &transaction("PostsController#index", 6)).await;
    let rows = wait_for_events(&s, 1).await;

    let groups: Vec<i64> = sqlx::query_scalar(
        "SELECT query_group FROM spans WHERE project_id = $1 AND query_group IS NOT NULL \
         GROUP BY query_group HAVING COUNT(*) = 6",
    )
    .bind(s.project.id)
    .fetch_all(&s.db.pool)
    .await
    .unwrap();
    assert_eq!(
        groups,
        [rustrak::services::query_shape::group_of(
            &rows[0].calculated_value
        )]
    );
}

/// Stores `payload` and hands it to the performance stage without going
/// through ingest, which refuses an envelope while the spool or the quota is
/// full.
async fn hand_over(s: &Setup, payload: &Value) {
    let ctx = ProcessorCtx {
        pool: s.db.pool.clone(),
        project_id: s.project.id,
        event_id: Uuid::new_v4(),
        ingested_at: Utc::now(),
        remote_addr: None,
        keep_ai_spans: true,
        scrub: Default::default(),
    };
    let detection = s
        .state
        .processors
        .transactions
        .process_and_collect(payload.to_string().into(), &ctx, true)
        .await
        .unwrap()
        .unwrap();
    PerformanceIssues::submit(&s.state.processors, &s.db.pool, detection);
    s.state.processors.performance.idle_for_test().await;
}

#[actix_web::test]
async fn an_occurrence_does_not_count_against_the_event_quota() {
    let s = setup_config(|config| Config {
        rate_limit: rustrak::config::RateLimitConfig {
            max_events_per_project_per_hour: 1,
            ..config.rate_limit
        },
        ..config
    })
    .await;
    let counted = || async {
        sqlx::query_as::<_, (i64, i64)>(
            "SELECT CAST(p.quota_hour_count AS BIGINT), CAST(i.quota_hour_count AS BIGINT) \
             FROM projects p, installation i WHERE p.id = $1",
        )
        .bind(s.project.id)
        .fetch_one(&s.db.pool)
        .await
        .unwrap()
    };
    // One error fills the hour.
    let error = json!({ "event_id": new_id(), "message": "boom" });
    post_to(&s, "store", error.to_string()).await;
    wait_for_events(&s, 1).await;
    assert_eq!(counted().await, (1, 1));

    // Held in the spool, the occurrence is not among the pending events
    // the ingest check adds to the counters.
    // The digest's one commit permit, waited for while it still holds it.
    let paused = std::sync::Arc::clone(&s.state.processors.processing_slot)
        .acquire_owned()
        .await
        .unwrap();
    hand_over(&s, &transaction("PostsController#index", 6)).await;
    assert!(crate::common::has_files(s._ingest.path()));
    let pending = s.state.processors.errors.pending();
    assert_eq!(pending.counts(s.project.id).installation, 0);
    drop(paused);

    let rows = wait_for_events(&s, 2).await;
    assert_eq!(rows[1].issue_category, "performance");
    assert_eq!(counted().await, (1, 1), "stored, and not counted");
}

#[actix_web::test]
async fn an_occurrence_counts_among_the_projects_stored_events() {
    let s = setup().await;
    let counted = || async {
        sqlx::query_as::<_, (i32, i32)>(
            "SELECT stored_event_count, digested_event_count FROM projects WHERE id = $1",
        )
        .bind(s.project.id)
        .fetch_one(&s.db.pool)
        .await
        .unwrap()
    };
    let error = json!({ "event_id": new_id(), "message": "boom" });
    post_to(&s, "store", error.to_string()).await;
    wait_for_events(&s, 1).await;
    send(&s, &new_id(), &transaction("PostsController#index", 6)).await;
    let rows = wait_for_events(&s, 2).await;
    assert_eq!(counted().await, (2, 2));

    // Deleting the issue takes its own event off, and leaves the error's.
    IssueService::delete(&s.db.pool, rows[1].id, &s.state.processors.errors)
        .await
        .unwrap();
    assert_eq!(counted().await, (1, 1));
}

#[actix_web::test]
async fn a_transaction_without_an_n_plus_one_makes_no_issue() {
    let s = setup().await;
    send(&s, &new_id(), &transaction("PostsController#index", 4)).await;
    wait_for_digest(&s).await;
    assert!(issues(&s.db.pool, s.project.id).await.is_empty());
}

#[actix_web::test]
async fn a_retried_transaction_is_one_occurrence() {
    let s = setup().await;
    let id = new_id();
    let payload = transaction("PostsController#index", 6);
    send(&s, &id, &payload).await;
    wait_for_events(&s, 1).await;
    send(&s, &id, &payload).await;
    wait_for_digest(&s).await;

    let rows = issues(&s.db.pool, s.project.id).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].digested_event_count, 1);
}

#[actix_web::test]
async fn detection_can_be_turned_off() {
    let s = setup_with(NPlusOneConfig {
        enabled: false,
        ..NPlusOneConfig::default()
    })
    .await;
    send(&s, &new_id(), &transaction("PostsController#index", 6)).await;
    wait_for_digest(&s).await;
    assert!(issues(&s.db.pool, s.project.id).await.is_empty());
    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM transactions WHERE project_id = $1")
        .bind(s.project.id)
        .fetch_one(&s.db.pool)
        .await
        .unwrap();
    assert_eq!(stored, 1, "the transaction itself is stored");
}

#[actix_web::test]
async fn an_issue_stores_at_most_its_hourly_share_of_occurrences() {
    let s = setup_with(NPlusOneConfig {
        max_events_per_hour: 2,
        ..NPlusOneConfig::default()
    })
    .await;
    let hour = || Utc::now().timestamp() / 3600;
    let started = hour();
    for _ in 0..4 {
        send(&s, &new_id(), &transaction("PostsController#index", 6)).await;
    }
    wait_for_digest(&s).await;
    let rows = wait_for_events(&s, 2).await;
    assert_eq!(rows.len(), 1);
    // Sent across the turn of an hour, each hour rightly stores its share.
    if hour() == started {
        assert_eq!(rows[0].digested_event_count, 2);
    }
    let transactions: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM transactions WHERE project_id = $1")
            .bind(s.project.id)
            .fetch_one(&s.db.pool)
            .await
            .unwrap();
    assert_eq!(transactions, 4);
}

#[actix_web::test]
async fn a_full_spool_leaves_the_hours_occurrences_to_later_transactions() {
    let s = setup_config(|config| Config {
        ingest_max_pending_events: 1,
        n_plus_one: NPlusOneConfig {
            max_events_per_hour: 1,
            ..NPlusOneConfig::default()
        },
        ..config
    })
    .await;
    // Ingest would shed the transaction itself while the spool is full:
    // stored and handed over directly, it reaches the stage at that moment.
    let pending = s.state.processors.errors.pending();
    let waiting = Uuid::new_v4();
    pending.insert(s.project.id, waiting);
    hand_over(&s, &transaction("PostsController#index", 6)).await;
    pending.remove(s.project.id, waiting);

    let later = new_id();
    send(&s, &later, &transaction("PostsController#index", 6)).await;
    let rows = wait_for_events(&s, 1).await;
    assert_eq!(rows[0].digested_event_count, 1);
    let id: Uuid = sqlx::query_scalar("SELECT id FROM events WHERE issue_id = $1")
        .bind(rows[0].id)
        .fetch_one(&s.db.pool)
        .await
        .unwrap();
    let data = crate::common::stored_json(&s.db.pool, "events", id).await;
    assert_eq!(
        data["occurrence"]["evidence"]["transaction_event_id"],
        json!(later),
        "the later transaction's occurrence"
    );
}

async fn rule(s: &Setup, alert_type: AlertType, conditions: Value) {
    let channel = AlertService::create_channel(
        &s.db.pool,
        &Default::default(),
        CreateAlertIntegration {
            name: format!("sink {alert_type} {}", Uuid::new_v4()),
            provider_type: ProviderType::Webhook,
            credentials: json!({ "url": "http://127.0.0.1:9/unused" }),
            is_enabled: true,
        },
    )
    .await
    .unwrap();
    AlertService::create_rule(
        &s.db.pool,
        s.project.id,
        CreateAlertRule {
            name: alert_type.to_string(),
            alert_types: vec![alert_type],
            conditions,
            cooldown_minutes: 0,
            channels: vec![AlertRuleChannelInput {
                integration_id: channel.id,
                routing_override: json!({}),
            }],
        },
    )
    .await
    .unwrap();
    s.state
        .processors
        .errors
        .alert_rules()
        .invalidate(s.project.id);
}

/// The alert types fired for the project, and the issue each was about.
async fn fired(pool: &DbPool, project_id: i32) -> Vec<(String, Option<Uuid>)> {
    sqlx::query_as(
        "SELECT alert_type, issue_id FROM alert_history WHERE project_id = $1 \
         ORDER BY created_at, alert_type",
    )
    .bind(project_id)
    .fetch_all(pool)
    .await
    .unwrap()
}

#[actix_web::test]
async fn a_new_n_plus_one_fires_new_issue_rules_once() {
    let s = setup().await;
    rule(&s, AlertType::NewIssue, json!({})).await;

    send(&s, &new_id(), &transaction("PostsController#index", 6)).await;
    let rows = wait_for_events(&s, 1).await;
    let alerts = crate::common::eventually(|| async {
        let alerts = fired(&s.db.pool, s.project.id).await;
        (!alerts.is_empty()).then_some(alerts)
    })
    .await;
    assert_eq!(alerts, [("new_issue".to_string(), Some(rows[0].id))]);

    send(&s, &new_id(), &transaction("PostsController#index", 6)).await;
    wait_for_events(&s, 2).await;
    wait_for_digest(&s).await;
    assert_eq!(fired(&s.db.pool, s.project.id).await.len(), 1);
}

#[actix_web::test]
async fn a_rule_for_errors_only_lets_an_n_plus_one_through_silently() {
    let s = setup().await;
    rule(&s, AlertType::NewIssue, json!({ "min_level": "warning" })).await;
    send(&s, &new_id(), &transaction("PostsController#index", 6)).await;
    wait_for_events(&s, 1).await;
    wait_for_digest(&s).await;
    assert!(fired(&s.db.pool, s.project.id).await.is_empty());
}

#[actix_web::test]
async fn an_n_plus_one_back_after_its_fix_is_a_regression() {
    let s = setup().await;
    rule(&s, AlertType::Regression, json!({})).await;
    send(&s, &new_id(), &transaction("PostsController#index", 6)).await;
    let rows = wait_for_events(&s, 1).await;
    IssueService::resolve(&s.db.pool, rows[0].id).await.unwrap();

    send(&s, &new_id(), &transaction("PostsController#index", 6)).await;
    let rows = wait_for_events(&s, 2).await;
    assert_eq!(rows[0].status, "unresolved");
    let alerts = crate::common::eventually(|| async {
        let alerts = fired(&s.db.pool, s.project.id).await;
        (!alerts.is_empty()).then_some(alerts)
    })
    .await;
    assert_eq!(alerts, [("regression".to_string(), Some(rows[0].id))]);
}

#[actix_web::test]
async fn an_occurrence_sent_by_an_sdk_is_an_error() {
    let s = setup().await;
    let event = |event_id: &str| {
        json!({
            "event_id": event_id,
            "message": "N+1 Query",
            "transaction": "PostsController#index",
            "occurrence": {
                "type": "n_plus_one_db",
                "fingerprint": ["0123456789abcdef0123456789abcdef"],
                "subtitle": AUTHOR_SHAPE,
            },
        })
    };
    // An event item may claim the `type` an occurrence has, around a real
    // occurrence or a null one, which ingest leaves in.
    for occurrence in [event("")["occurrence"].take(), Value::Null] {
        let mut claimed = event(&new_id());
        claimed["type"] = json!("transaction");
        claimed["occurrence"] = occurrence;
        let body = claimed.to_string();
        post_to(
            &s,
            "envelope",
            format!(
                "{{\"event_id\":{}}}\n{{\"type\":\"event\",\"length\":{}}}\n{body}",
                claimed["event_id"],
                body.len()
            ),
        )
        .await;
    }
    // The key spelled with an escape is the same key once parsed.
    post_to(
        &s,
        "store",
        event(&new_id())
            .to_string()
            .replace("occurrence", r"occ\u0075rrence"),
    )
    .await;

    let rows = wait_for_events(&s, 3).await;
    assert!(!rows.is_empty());
    for row in &rows {
        assert_eq!(
            (row.issue_type.as_str(), row.issue_category.as_str()),
            ("error", "error")
        );
    }
    // Counted with the errors, whatever `type` the payload claims.
    let types: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT event_type FROM events WHERE project_id = $1")
            .bind(s.project.id)
            .fetch_all(&s.db.pool)
            .await
            .unwrap();
    assert_eq!(types, ["error"]);
}

#[actix_web::test]
async fn performance_issues_have_their_own_list_and_stay_out_of_error_counts() {
    let s = setup().await;
    send(&s, &new_id(), &transaction("PostsController#index", 6)).await;
    wait_for_events(&s, 1).await;

    let no_filters = rustrak::services::issue::IssueFilters::default();
    let project = rustrak::models::rbac::ProjectScope::Only(vec![s.project.id]);
    let list = |category| {
        IssueService::list_offset(
            &s.db.pool,
            &project,
            IssueSort::LastSeen,
            SortOrder::Desc,
            IssueFilter::All,
            category,
            1,
            50,
            None,
            Scope::default(),
            &no_filters,
        )
    };
    let (errors, _) = list(IssueCategory::Error).await.unwrap();
    assert!(errors.is_empty());
    let (performance, total) = list(IssueCategory::Performance).await.unwrap();
    assert_eq!(total, 1);
    assert_eq!(performance[0].issue_category, "performance");

    let summary =
        StatsService::project_summary(&s.db.pool, s.project.id, Some(24), Scope::default())
            .await
            .unwrap();
    assert_eq!(summary.open_issues, 0);
    assert_eq!(summary.events.current, 0);
}

#[actix_web::test]
async fn the_sentry_api_names_the_issue_type_as_sentry_does() {
    let s = setup().await;
    send(&s, &new_id(), &transaction("PostsController#index", 6)).await;
    wait_for_events(&s, 1).await;

    let app = crate::common::app_with(&s.state).await;
    let token = crate::common::create_test_token(&s.db.pool).await;
    let request = test::TestRequest::get()
        .uri(&format!(
            "/api/0/projects/rustrak/{}/issues/?query=issue.category:db_query",
            s.project.slug
        ))
        .insert_header(crate::common::bearer(&token))
        .to_request();
    let response = test::call_service(&app, request).await;
    assert_eq!(response.status(), 200);
    let body: Value = test::read_body_json(response).await;
    assert_eq!(body.as_array().unwrap().len(), 1, "{body}");
    assert_eq!(body[0]["issueType"], "performance_n_plus_one_db_queries");
    assert_eq!(body[0]["issueCategory"], "db_query");
    assert_eq!(body[0]["title"], format!("N+1 Query: {AUTHOR_SHAPE}"));
}

/// `GET .../transactions/{id}/performance-issues` for the project's only
/// transaction.
async fn waterfall_issues(s: &Setup, project_id: i32) -> (u16, Value) {
    let token = crate::common::create_test_token(&s.db.pool).await;
    waterfall_issues_as(s, project_id, &token).await
}

async fn waterfall_issues_as(s: &Setup, project_id: i32, token: &str) -> (u16, Value) {
    let transaction: Uuid = sqlx::query_scalar("SELECT id FROM transactions WHERE project_id = $1")
        .bind(s.project.id)
        .fetch_one(&s.db.pool)
        .await
        .unwrap();
    let app = crate::common::app_with(&s.state).await;
    let request = test::TestRequest::get()
        .uri(&format!(
            "/api/projects/{project_id}/transactions/{transaction}/performance-issues"
        ))
        .insert_header(crate::common::bearer(token))
        .to_request();
    let response = test::call_service(&app, request).await;
    let status = response.status().as_u16();
    (status, test::read_body_json(response).await)
}

#[actix_web::test]
async fn the_waterfall_marks_the_spans_the_issue_was_raised_for() {
    let s = setup().await;
    send(&s, &new_id(), &transaction("PostsController#index", 6)).await;
    let rows = wait_for_events(&s, 1).await;
    let evidence: Value = {
        let id: Uuid = sqlx::query_scalar("SELECT id FROM events WHERE issue_id = $1")
            .bind(rows[0].id)
            .fetch_one(&s.db.pool)
            .await
            .unwrap();
        crate::common::stored_json(&s.db.pool, "events", id).await["occurrence"]["evidence"].clone()
    };

    let (status, body) = waterfall_issues(&s, s.project.id).await;

    assert_eq!(status, 200, "{body}");
    let found = body.as_array().unwrap();
    assert_eq!(found.len(), 1, "{body}");
    assert_eq!(found[0]["issue_id"], json!(rows[0].id));
    assert_eq!(found[0]["query"], AUTHOR_SHAPE);
    assert_eq!(found[0]["repeats"], 6);
    // Found again from the stored spans, they are the ones ingest found.
    assert_eq!(found[0]["offender_span_ids"], evidence["offender_span_ids"]);
    assert_eq!(found[0]["cause_span_ids"], evidence["cause_span_ids"]);
    assert_eq!(found[0]["parent_span_id"], VIEW);
}

#[actix_web::test]
async fn a_waterfall_without_an_n_plus_one_marks_nothing() {
    let s = setup().await;
    send(&s, &new_id(), &transaction("PostsController#index", 3)).await;
    let (status, body) = waterfall_issues(&s, s.project.id).await;
    assert_eq!(status, 200);
    assert_eq!(body, json!([]));
}

#[actix_web::test]
async fn reading_a_waterfalls_n_plus_one_needs_performance_read() {
    let s = setup().await;
    send(&s, &new_id(), &transaction("PostsController#index", 6)).await;
    let user = crate::common::seed_user(
        &s.db.pool,
        &format!("{}@example.com", new_id()),
        rustrak::models::UserRole::Member,
    )
    .await;
    // Sees the project through its issues, not its performance.
    let role = RoleService::create(
        &s.db.pool,
        &format!("issues {}", new_id()),
        "",
        vec![Permission {
            resource: Resource::Issues,
            action: Action::Read,
        }],
        vec![],
    )
    .await
    .unwrap();
    RoleService::assign(&s.db.pool, user.id, role.id, Some(s.project.id))
        .await
        .unwrap();
    let token = crate::common::token_for(&s.db.pool, user.id).await;

    let (status, _) = waterfall_issues_as(&s, s.project.id, &token).await;
    assert_eq!(status, 403);
}

#[actix_web::test]
async fn another_projects_transaction_is_not_found() {
    let s = setup().await;
    send(&s, &new_id(), &transaction("PostsController#index", 6)).await;
    let other = crate::common::create_test_project(&s.db.pool, "Other").await;
    let (status, _) = waterfall_issues(&s, other.id).await;
    assert_eq!(status, 404);
}

/// A span as an SDK that streams them sends it (#552), its attributes typed.
fn streamed(span_id: &str, parent: Option<&str>, name: &str, at: f64, ms: f64) -> Value {
    const SEGMENT: &str = "8632fabd5206435c";
    let op = if parent.is_some() {
        "db"
    } else {
        "http.server"
    };
    let attributes: serde_json::Map<String, Value> = [
        ("sentry.op", op),
        ("sentry.segment.id", SEGMENT),
        ("sentry.segment.name", "GET /posts"),
        ("db.system", "postgresql"),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), json!({ "value": value, "type": "string" })))
    .collect();
    json!({
        "trace_id": "da245123602b428cb8f92a34062b63c3",
        "span_id": span_id,
        "parent_span_id": parent,
        "name": name,
        "status": "ok",
        "is_segment": parent.is_none(),
        "start_timestamp": at,
        "end_timestamp": at + ms / 1000.0,
        "attributes": attributes,
    })
}

/// A streamed segment's waterfall reads its spans as they are stored, and
/// marks the N+1 among them as it does a transaction's.
#[actix_web::test]
async fn a_streamed_segment_marks_its_n_plus_one() {
    use rustrak::digest::processors::{ProcessorCtx, SpanV2Processor};

    let s = setup().await;
    let root = "8632fabd5206435c";
    let start = Utc::now().timestamp() as f64 - 10.0;
    let mut items = vec![
        streamed(root, None, "GET /posts", start, 1000.0),
        streamed(
            "c000000000000000",
            Some(root),
            "SELECT * FROM posts WHERE status = 'published'",
            start + 0.001,
            4.0,
        ),
    ];
    let offenders: Vec<String> = (1..=6)
        .map(|i| format!("{:016x}", 0xc000_u64 + i))
        .collect();
    for (i, id) in offenders.iter().enumerate() {
        items.push(streamed(
            id,
            Some(root),
            &format!("SELECT * FROM authors WHERE id = {i}"),
            start + 0.01 + i as f64 * 0.012,
            12.0,
        ));
    }
    let body = json!({ "version": 2, "items": items });
    SpanV2Processor
        .process(
            serde_json::to_vec(&body).unwrap().into(),
            &ProcessorCtx {
                pool: s.db.pool.clone(),
                project_id: s.project.id,
                event_id: Uuid::new_v4(),
                ingested_at: Utc::now(),
                remote_addr: None,
                keep_ai_spans: true,
                scrub: Default::default(),
            },
        )
        .await
        .unwrap();

    let (status, body) = waterfall_issues(&s, s.project.id).await;

    assert_eq!(status, 200, "{body}");
    let found = body.as_array().unwrap();
    assert_eq!(found.len(), 1, "{body}");
    assert_eq!(found[0]["query"], "SELECT * FROM authors WHERE id = %s");
    assert_eq!(found[0]["offender_span_ids"], json!(offenders));
    assert_eq!(found[0]["issue_id"], Value::Null);
}
