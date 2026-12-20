//! The uptime runner: requesting each due monitor's URL, recording the
//! check, and opening and resolving the issue on Sentry's thresholds.

use crate::common::TestDb;
use chrono::{DateTime, Duration, Utc};
use rustrak::db::DbPool;
use rustrak::digest::processors::Processors;
use rustrak::models::AlertType;
use rustrak::models::uptime::{CreateUptimeMonitor, UpdateUptimeMonitor, UptimeMonitorStatus};
use rustrak::services::ProjectService;
use rustrak::services::uptime::UptimeService;
use serde_json::json;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A local HTTP server answering every request with `status` and `body`,
/// keeping the head of each request it got.
struct Target {
    url: String,
    status: Arc<AtomicU16>,
    body: Arc<Mutex<String>>,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Target {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/health", listener.local_addr().unwrap());
        let status = Arc::new(AtomicU16::new(200));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let body = Arc::new(Mutex::new(String::new()));
        let (s, r, b) = (status.clone(), requests.clone(), body.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let (s, r, b) = (s.clone(), r.clone(), b.clone());
                tokio::spawn(async move {
                    // Up to the end of the head: one read can return part of it.
                    let mut head = Vec::new();
                    let mut buf = [0u8; 4096];
                    while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 65_536 {
                        match socket.read(&mut buf).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => head.extend_from_slice(&buf[..n]),
                        }
                    }
                    r.lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&head).to_string());
                    let code = s.load(Ordering::SeqCst);
                    let body = b.lock().unwrap().clone();
                    let reply = format!(
                        "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(reply.as_bytes()).await;
                });
            }
        });
        Self {
            url,
            status,
            body,
            requests,
        }
    }

    fn answer(&self, code: u16) {
        self.status.store(code, Ordering::SeqCst);
    }

    fn answer_with(&self, code: u16, body: &str) {
        self.answer(code);
        *self.body.lock().unwrap() = body.to_string();
    }
}

struct Setup {
    db: TestDb,
    project_id: i32,
    processors: Processors,
    _ingest: tempfile::TempDir,
}

async fn setup() -> Setup {
    setup_with(crate::common::config()).await
}

async fn setup_with(config: rustrak::config::Config) -> Setup {
    let db = TestDb::new().await;
    let project_id = ProjectService::create(
        &db.pool,
        rustrak::models::CreateProject {
            name: "Uptime".to_string(),
            slug: None,
            platform: None,
        },
    )
    .await
    .unwrap()
    .id;
    let ingest = tempfile::tempdir().unwrap();
    let processors = crate::common::processors_with_config(
        &db.pool,
        &rustrak::config::Config {
            ingest_dir: ingest.path().to_path_buf(),
            ..config
        },
    );
    Setup {
        db,
        project_id,
        processors,
        _ingest: ingest,
    }
}

async fn create(s: &Setup, config: serde_json::Value) -> uuid::Uuid {
    UptimeService::create(
        &s.db.pool,
        s.project_id,
        CreateUptimeMonitor {
            name: "Health".to_string(),
            environment: None,
            config: serde_json::from_value(config).unwrap(),
        },
    )
    .await
    .unwrap()
    .id
}

fn config(url: &str) -> serde_json::Value {
    json!({"url": url, "interval_seconds": 60, "timeout_ms": 2000})
}

async fn run(s: &Setup, now: DateTime<Utc>) -> usize {
    rustrak::ingest::pipeline::run_uptime_checks(&s.processors, &s.db.pool, now)
        .await
        .unwrap()
        .0
}

/// Runs a check a minute apart, `n` times, starting a minute after `from`.
async fn run_minutes(s: &Setup, from: DateTime<Utc>, n: i64) -> DateTime<Utc> {
    let mut at = from;
    for _ in 0..n {
        at += Duration::minutes(1);
        run(s, at).await;
    }
    at
}

async fn issue_status(pool: &DbPool, project_id: i32) -> Vec<String> {
    sqlx::query_scalar("SELECT status FROM issues WHERE project_id = $1")
        .bind(project_id)
        .fetch_all(pool)
        .await
        .unwrap()
}

async fn check_statuses(pool: &DbPool, monitor: uuid::Uuid) -> Vec<String> {
    sqlx::query_scalar("SELECT status FROM uptime_checks WHERE monitor_id = $1 ORDER BY created_at")
        .bind(monitor)
        .fetch_all(pool)
        .await
        .unwrap()
}

#[actix_web::test]
async fn a_due_monitor_is_checked_once_per_interval() {
    let s = setup().await;
    let target = Target::start().await;
    let id = create(&s, config(&target.url)).await;
    let now = Utc::now();

    assert_eq!(run(&s, now).await, 1);
    // Same minute again: nothing is due.
    assert_eq!(run(&s, now).await, 0);
    assert_eq!(check_statuses(&s.db.pool, id).await, ["success"]);

    let monitor = UptimeService::get(&s.db.pool, s.project_id, id)
        .await
        .unwrap();
    assert!(monitor.last_checked_at.is_some());
    assert!(monitor.next_check_at.unwrap() > now);
    assert_eq!(run(&s, now + Duration::seconds(61)).await, 1);
}

#[actix_web::test]
async fn the_request_carries_sentrys_headers_and_the_configured_ones() {
    let s = setup().await;
    let target = Target::start().await;
    let mut c = config(&target.url);
    c["method"] = json!("POST");
    c["headers"] = json!([["X-Probe", "yes"]]);
    c["body"] = json!("ping");
    create(&s, c).await;

    run(&s, Utc::now()).await;

    let requests = target.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 1);
    let head = requests[0].to_lowercase();
    assert!(head.starts_with("post /health "), "{head}");
    assert!(head.contains("x-probe: yes"), "{head}");
    assert!(head.contains("sentry-trace: "), "{head}");
    assert!(head.contains("user-agent: rustrakuptimebot"), "{head}");
}

#[actix_web::test]
async fn downtime_opens_one_issue_after_the_threshold_and_recovery_resolves_it() {
    let s = setup().await;
    let target = Target::start().await;
    let id = create(&s, config(&target.url)).await;
    target.answer(500);
    let start = Utc::now();

    // Two failures: under the default threshold of three.
    let at = run_minutes(&s, start, 2).await;
    assert!(issue_status(&s.db.pool, s.project_id).await.is_empty());

    // The third opens the issue; later failures while down add nothing, as
    // Sentry's detector sends one occurrence per outage.
    let at = run_minutes(&s, at, 3).await;
    assert_eq!(issue_status(&s.db.pool, s.project_id).await, ["unresolved"]);
    let monitor = UptimeService::get(&s.db.pool, s.project_id, id)
        .await
        .unwrap();
    assert_eq!(monitor.uptime_status.as_str(), "failed");
    let events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE project_id = $1")
        .bind(s.project_id)
        .fetch_one(&s.db.pool)
        .await
        .unwrap();
    assert_eq!(events, 1);

    target.answer(200);
    run_minutes(&s, at, 1).await;
    assert_eq!(issue_status(&s.db.pool, s.project_id).await, ["resolved"]);
    let monitor = UptimeService::get(&s.db.pool, s.project_id, id)
        .await
        .unwrap();
    assert_eq!(monitor.uptime_status.as_str(), "ok");
}

/// A new-issue rule with a webhook channel, filtered by `conditions`.
async fn rule(s: &Setup, name: &str, conditions: serde_json::Value) {
    rule_on(s, name, AlertType::NewIssue, conditions).await;
}

async fn rule_on(s: &Setup, name: &str, alert_type: AlertType, conditions: serde_json::Value) {
    use rustrak::models::alert::*;
    use rustrak::services::AlertService;
    let channel = AlertService::create_channel(
        &s.db.pool,
        &Default::default(),
        CreateAlertIntegration {
            name: name.to_string(),
            provider_type: ProviderType::Webhook,
            credentials: json!({ "url": "http://127.0.0.1:9/unused" }),
            is_enabled: true,
        },
    )
    .await
    .unwrap();
    AlertService::create_rule(
        &s.db.pool,
        s.project_id,
        CreateAlertRule {
            name: name.to_string(),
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
}

#[actix_web::test]
async fn an_outage_fires_only_the_rules_its_issue_type_passes() {
    let s = setup().await;
    let target = Target::start().await;
    create(&s, config(&target.url)).await;
    rule(
        &s,
        "outages",
        json!({ "issue_type": { "value": "uptime_domain_failure" } }),
    )
    .await;
    rule(
        &s,
        "errors",
        json!({ "issue_type": { "include": false, "value": "uptime_domain_failure" } }),
    )
    .await;
    target.answer(500);

    run_minutes(&s, Utc::now(), 3).await;

    let fired: Vec<String> = sqlx::query_scalar(
        "SELECT r.name FROM alert_history h JOIN alert_rules r ON r.id = h.alert_rule_id \
         WHERE h.project_id = $1",
    )
    .bind(s.project_id)
    .fetch_all(&s.db.pool)
    .await
    .unwrap();
    assert_eq!(fired, ["outages"]);
}

/// The names of the rules that fired, in order.
async fn fired(s: &Setup) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT r.name FROM alert_history h JOIN alert_rules r ON r.id = h.alert_rule_id \
         WHERE h.project_id = $1 ORDER BY h.id",
    )
    .bind(s.project_id)
    .fetch_all(&s.db.pool)
    .await
    .unwrap()
}

async fn fire_resolved(s: &Setup) {
    rustrak::services::AlertService::fire_resolved(
        &s.db.pool,
        "http://dashboard",
        &Default::default(),
    )
    .await
    .unwrap();
}

#[actix_web::test]
async fn each_recovery_fires_the_resolved_rules_once() {
    let s = setup().await;
    let target = Target::start().await;
    create(&s, config(&target.url)).await;
    let outage = json!({ "issue_type": { "value": "uptime_domain_failure" } });
    rule_on(&s, "up again", AlertType::Resolved, outage).await;

    target.answer(500);
    let at = run_minutes(&s, Utc::now(), 3).await;
    fire_resolved(&s).await;
    assert!(fired(&s).await.is_empty(), "still down");

    target.answer(200);
    let at = run_minutes(&s, at, 2).await;
    fire_resolved(&s).await;
    fire_resolved(&s).await;
    assert_eq!(fired(&s).await, ["up again"]);

    // The next outage of the same monitor ends in an alert of its own.
    target.answer(500);
    let at = run_minutes(&s, at, 3).await;
    target.answer(200);
    run_minutes(&s, at, 1).await;
    fire_resolved(&s).await;
    assert_eq!(fired(&s).await, ["up again", "up again"]);
}

#[actix_web::test]
async fn a_success_between_failures_resets_the_count() {
    let s = setup().await;
    let target = Target::start().await;
    create(&s, config(&target.url)).await;
    let start = Utc::now();

    target.answer(503);
    let at = run_minutes(&s, start, 2).await;
    target.answer(200);
    let at = run_minutes(&s, at, 1).await;
    target.answer(503);
    run_minutes(&s, at, 2).await;

    assert!(issue_status(&s.db.pool, s.project_id).await.is_empty());
}

#[actix_web::test]
async fn an_unreachable_url_fails_with_a_reason() {
    let s = setup().await;
    // Nothing listens on port 9 of loopback.
    let id = create(&s, config("http://127.0.0.1:9/")).await;
    run(&s, Utc::now()).await;

    let (status, reason): (String, Option<String>) = sqlx::query_as(
        "SELECT status, status_reason_type FROM uptime_checks WHERE monitor_id = $1",
    )
    .bind(id)
    .fetch_one(&s.db.pool)
    .await
    .unwrap();
    assert_eq!(status, "failure");
    assert_eq!(reason.as_deref(), Some("connection_error"));
}

#[actix_web::test]
async fn a_disabled_monitor_is_not_checked() {
    let s = setup().await;
    let target = Target::start().await;
    let id = create(&s, config(&target.url)).await;
    UptimeService::update(
        &s.db.pool,
        s.project_id,
        id,
        UpdateUptimeMonitor {
            status: Some(UptimeMonitorStatus::Disabled),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    assert_eq!(run(&s, Utc::now()).await, 0);
    assert!(target.requests.lock().unwrap().is_empty());
}

#[actix_web::test]
async fn the_checks_run_as_a_scheduled_job() {
    use rustrak::scheduler::engine::Scheduler;
    use rustrak::scheduler::jobs::UptimeCheckJob;

    let s = setup().await;
    let target = Target::start().await;
    create(&s, config(&target.url)).await;

    let processors = Arc::new(crate::common::processors_with_config(
        &s.db.pool,
        &rustrak::config::Config {
            ingest_dir: s._ingest.path().to_path_buf(),
            ..crate::common::config()
        },
    ));
    let scheduler = Scheduler::new(vec![Arc::new(UptimeCheckJob::new(processors))]);
    // The first tick schedules the job; the second runs it.
    let now = Utc::now() + Duration::minutes(1);
    for now in [now, now + Duration::minutes(1)] {
        for handle in scheduler.tick(&s.db.pool, now).await.unwrap() {
            handle.await.unwrap();
        }
    }

    let state = Scheduler::job(&s.db.pool, UptimeCheckJob::KEY)
        .await
        .unwrap();
    assert_eq!(state.last_result, Some(json!({"checks": 1, "reports": 0})));
    assert_eq!(target.requests.lock().unwrap().len(), 1);
}

#[actix_web::test]
async fn checks_are_listed_newest_first_and_paginated() {
    use actix_web::test;

    let s = setup().await;
    let target = Target::start().await;
    let id = create(&s, config(&target.url)).await;
    let at = run_minutes(&s, Utc::now(), 1).await;
    target.answer(500);
    run_minutes(&s, at, 1).await;

    let token = crate::common::create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, crate::common::config()).await;
    let req = test::TestRequest::get()
        .uri(&format!(
            "/api/projects/{}/uptime/{id}/checks?per_page=1",
            s.project_id
        ))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .to_request();
    let page: serde_json::Value = test::call_and_read_body_json(&app, req).await;
    assert_eq!(page["total_count"], 2);
    let check = &page["items"][0];
    assert_eq!(check["status"], "failure");
    assert_eq!(check["status_reason_type"], "failure");
    assert_eq!(check["http_status_code"], 500);
    assert_eq!(check["trace_id"].as_str().unwrap().len(), 32);
}

/// Checks age out by the storage retention (the `uptime` kind), never by the
/// runner: a run keeps one 91 days old.
#[actix_web::test]
async fn old_checks_are_left_to_the_storage_retention() {
    let s = setup().await;
    let target = Target::start().await;
    let id = create(&s, config(&target.url)).await;
    let now = Utc::now();
    for days in [91, 89] {
        let at = now - Duration::days(days);
        sqlx::query(
            "INSERT INTO uptime_checks (id, project_id, monitor_id, status, trace_id, scheduled_at, created_at) \
             VALUES ($1, $2, $3, 'success', $4, $5, $5)",
        )
        .bind(uuid::Uuid::new_v4())
        .bind(s.project_id)
        .bind(id)
        .bind("0".repeat(32))
        .bind(at)
        .execute(&s.db.pool)
        .await
        .unwrap();
    }

    run(&s, now).await;

    // Both old checks and the one just run.
    assert_eq!(check_statuses(&s.db.pool, id).await.len(), 3);
}

/// The streak lives on the monitor: storage retention deleting checks never
/// resets it.
#[actix_web::test]
async fn a_streak_survives_check_retention() {
    let s = setup().await;
    let target = Target::start().await;
    create(&s, config(&target.url)).await;
    target.answer(500);
    let at = run_minutes(&s, Utc::now(), 2).await;
    sqlx::query("DELETE FROM uptime_checks")
        .execute(&s.db.pool)
        .await
        .unwrap();

    run_minutes(&s, at, 1).await;
    assert_eq!(issue_status(&s.db.pool, s.project_id).await, ["unresolved"]);
}

/// Sentry's uptime issues have `enable_auto_resolve = False`: an outage
/// sends one event, so resolving by age would close it while still down.
#[actix_web::test]
async fn an_uptime_issue_is_never_resolved_by_age() {
    let s = setup().await;
    let target = Target::start().await;
    create(&s, config(&target.url)).await;
    target.answer(500);
    run_minutes(&s, Utc::now(), 3).await;
    sqlx::query("UPDATE projects SET resolve_age = 1 WHERE id = $1")
        .bind(s.project_id)
        .execute(&s.db.pool)
        .await
        .unwrap();

    rustrak::services::IssueService::resolve_by_age(
        &s.db.pool,
        Utc::now() + Duration::hours(3),
        100,
    )
    .await
    .unwrap();
    assert_eq!(issue_status(&s.db.pool, s.project_id).await, ["unresolved"]);
    let kind: String = sqlx::query_scalar("SELECT issue_type FROM issues WHERE project_id = $1")
        .bind(s.project_id)
        .fetch_one(&s.db.pool)
        .await
        .unwrap();
    assert_eq!(kind, "uptime_domain_failure");
}

/// The next check of a minutely monitor falls on the next tick, even when
/// this one ran seconds after its tick: the scheduler's clock is whole
/// minutes, so a next time taken from the wall clock would skip a tick.
#[actix_web::test]
async fn a_minutely_monitor_runs_on_every_tick() {
    use chrono::DurationRound;
    let s = setup().await;
    let target = Target::start().await;
    let id = create(&s, config(&target.url)).await;
    // Overdue, so the next check counts from this run, not the old slot.
    sqlx::query("UPDATE uptime_monitors SET next_check_at = $2 WHERE id = $1")
        .bind(id)
        .bind(Utc::now() - Duration::minutes(10))
        .execute(&s.db.pool)
        .await
        .unwrap();
    // A tick of the minute that started before now, as the scheduler's.
    let tick = Utc::now().duration_trunc(Duration::minutes(1)).unwrap();
    assert_eq!(run(&s, tick).await, 1);
    assert_eq!(run(&s, tick + Duration::minutes(1)).await, 1);
}

/// A failure digested after the recovery (a replay) leaves its issue open;
/// the next healthy check closes it, as a cron monitor's does.
#[actix_web::test]
async fn a_healthy_check_resolves_an_issue_left_open() {
    let s = setup().await;
    let target = Target::start().await;
    create(&s, config(&target.url)).await;
    target.answer(500);
    let at = run_minutes(&s, Utc::now(), 3).await;
    target.answer(200);
    let at = run_minutes(&s, at, 1).await;
    sqlx::query("UPDATE issues SET status = 'unresolved' WHERE project_id = $1")
        .bind(s.project_id)
        .execute(&s.db.pool)
        .await
        .unwrap();

    run_minutes(&s, at, 1).await;
    assert_eq!(issue_status(&s.db.pool, s.project_id).await, ["resolved"]);
}

/// A shorter interval applies at once, not after the old one runs out.
#[actix_web::test]
async fn a_shorter_interval_checks_soon() {
    let s = setup().await;
    let target = Target::start().await;
    let mut c = config(&target.url);
    c["interval_seconds"] = json!(3600);
    let id = create(&s, c).await;
    let now = Utc::now();
    assert_eq!(run(&s, now).await, 1);

    UptimeService::update(
        &s.db.pool,
        s.project_id,
        id,
        serde_json::from_value(json!({"config": {"interval_seconds": 60}})).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(run(&s, now + Duration::seconds(61)).await, 1);
}

/// A target answering with a redirect to `to`.
async fn redirect_to(to: &str) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let location = to.to_string();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let location = location.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let reply = format!(
                    "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    url
}

/// Configured headers (often credentials) never follow a redirect to
/// another origin: the check fails instead of sending them there.
#[actix_web::test]
async fn headers_never_follow_a_redirect_to_another_origin() {
    let s = setup().await;
    let target = Target::start().await;
    let from = redirect_to(&target.url).await;
    let mut with_headers = config(&from);
    with_headers["headers"] = json!([["X-Token", "secret"]]);
    let id = create(&s, with_headers).await;
    run(&s, Utc::now()).await;

    let reason: Option<String> =
        sqlx::query_scalar("SELECT status_reason_type FROM uptime_checks WHERE monitor_id = $1")
            .bind(id)
            .fetch_one(&s.db.pool)
            .await
            .unwrap();
    assert_eq!(reason.as_deref(), Some("redirect_error"));
    assert!(target.requests.lock().unwrap().is_empty());
}

/// Without configured headers a redirect is followed, wherever it goes.
#[actix_web::test]
async fn a_redirect_is_followed_without_headers() {
    let s = setup().await;
    let target = Target::start().await;
    let from = redirect_to(&target.url).await;
    let id = create(&s, config(&from)).await;
    run(&s, Utc::now()).await;

    assert_eq!(check_statuses(&s.db.pool, id).await, ["success"]);
    assert_eq!(target.requests.lock().unwrap().len(), 1);
}

/// A chain of `hops` same-origin redirects ending on a 200.
async fn redirect_chain(hops: usize) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                let hop: usize = head
                    .split_whitespace()
                    .nth(1)
                    .and_then(|path| path.trim_start_matches('/').parse().ok())
                    .unwrap_or(0);
                let reply = if hop < hops {
                    format!(
                        "HTTP/1.1 302 Found\r\nLocation: /{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        hop + 1
                    )
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                };
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    format!("{base}/0")
}

/// Ten redirects are followed whether or not the monitor has headers.
#[actix_web::test]
async fn ten_same_origin_redirects_are_followed_with_headers() {
    let s = setup().await;
    let mut c = config(&redirect_chain(10).await);
    c["headers"] = json!([["X-Token", "secret"]]);
    let id = create(&s, c).await;
    run(&s, Utc::now()).await;
    assert_eq!(check_statuses(&s.db.pool, id).await, ["success"]);
}

/// The latest check's status, reason type and reason.
async fn last_check(
    pool: &DbPool,
    monitor: uuid::Uuid,
) -> (String, Option<String>, Option<String>) {
    sqlx::query_as(
        "SELECT status, status_reason_type, status_reason FROM uptime_checks WHERE monitor_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(monitor)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn with_assertion(url: &str, root: serde_json::Value) -> serde_json::Value {
    let mut c = config(url);
    c["downtime_threshold"] = json!(1);
    c["assertion"] = json!({ "root": root });
    c
}

#[actix_web::test]
async fn a_2xx_failing_a_json_path_assertion_is_down_and_names_it() {
    let s = setup().await;
    let target = Target::start().await;
    target.answer_with(200, r#"{"status":"error","data":null}"#);
    let id = create(
        &s,
        with_assertion(
            &target.url,
            json!({"op": "and", "children": [
                {"op": "status_code_check", "value": 200, "operator": {"cmp": "equals"}},
                {"op": "json_path", "value": "$.status", "operator": {"cmp": "equals"},
                 "operand": {"jsonpath_op": "literal", "value": "ok"}}
            ]}),
        ),
    )
    .await;

    run(&s, Utc::now()).await;

    let (status, reason_type, reason) = last_check(&s.db.pool, id).await;
    assert_eq!(status, "failure");
    assert_eq!(reason_type.as_deref(), Some("failure"));
    let reason = reason.unwrap();
    assert!(reason.starts_with("Assertion failed"), "{reason}");
    // The failing branch only: the json_path, not the status check.
    assert!(reason.contains("$.status"), "{reason}");
    assert!(!reason.contains("status_code_check"), "{reason}");
    assert_eq!(issue_status(&s.db.pool, s.project_id).await, ["unresolved"]);

    target.answer_with(200, r#"{"status":"ok"}"#);
    run_minutes(&s, Utc::now(), 1).await;
    assert_eq!(last_check(&s.db.pool, id).await.0, "success");
}

#[actix_web::test]
async fn an_endpoint_pinned_to_204_fails_on_200() {
    let s = setup().await;
    let target = Target::start().await;
    let id = create(
        &s,
        with_assertion(
            &target.url,
            json!({"op": "status_code_check", "value": 204, "operator": {"cmp": "equals"}}),
        ),
    )
    .await;

    target.answer(200);
    let at = run_minutes(&s, Utc::now(), 1).await;
    target.answer(204);
    run_minutes(&s, at, 1).await;

    assert_eq!(check_statuses(&s.db.pool, id).await, ["failure", "success"]);
}

#[actix_web::test]
async fn with_an_assertion_a_non_2xx_answer_can_pass() {
    // Sentry's checker drops the implicit 2xx once there is an assertion.
    let s = setup().await;
    let target = Target::start().await;
    target.answer(404);
    let id = create(
        &s,
        with_assertion(
            &target.url,
            json!({"op": "status_code_check", "value": 404, "operator": {"cmp": "equals"}}),
        ),
    )
    .await;

    run(&s, Utc::now()).await;

    assert_eq!(check_statuses(&s.db.pool, id).await, ["success"]);
}

#[actix_web::test]
async fn a_body_that_is_not_json_is_an_assertion_evaluation_error() {
    let s = setup().await;
    let target = Target::start().await;
    target.answer_with(200, "<html>maintenance</html>");
    let id = create(
        &s,
        with_assertion(&target.url, json!({"op": "json_path", "value": "$.ok"})),
    )
    .await;

    run(&s, Utc::now()).await;

    let (status, reason_type, _) = last_check(&s.db.pool, id).await;
    assert_eq!(status, "failure");
    assert_eq!(reason_type.as_deref(), Some("assertion_evaluation_error"));
}

#[actix_web::test]
async fn only_the_first_10_kb_of_the_body_are_read() {
    // The uptime-checker's MAX_BODY_BYTES: a larger body is cut, so it is no
    // longer JSON.
    let s = setup().await;
    let target = Target::start().await;
    let big = format!(r#"{{"ok":true,"pad":"{}"}}"#, "x".repeat(20_000));
    target.answer_with(200, &big);
    let id = create(
        &s,
        with_assertion(&target.url, json!({"op": "json_path", "value": "$.ok"})),
    )
    .await;

    run(&s, Utc::now()).await;

    assert_eq!(
        last_check(&s.db.pool, id).await.1.as_deref(),
        Some("assertion_evaluation_error")
    );

    target.answer_with(200, r#"{"ok":true}"#);
    run_minutes(&s, Utc::now(), 1).await;
    assert_eq!(last_check(&s.db.pool, id).await.0, "success");
}

/// What the checked server answers never reaches the check's reason: whoever
/// reads a project's checks is not whoever may read that server.
#[actix_web::test]
async fn an_assertion_error_never_shows_the_response() {
    let s = setup().await;
    let target = Target::start().await;
    target.answer_with(200, r#"{"token":"s3cr3t","none":null,"list":["s3cr3t"]}"#);
    let literal = json!({"jsonpath_op": "literal", "value": "x"});
    let glob = json!({"jsonpath_op": "glob", "pattern": {"value": "x*"}});
    let mut ids = Vec::new();
    for (path, operand) in [("$", &literal), ("$.list", &literal), ("$", &glob)] {
        ids.push(
            create(
                &s,
                with_assertion(
                    &target.url,
                    json!({"op": "json_path", "value": path,
                           "operator": {"cmp": "equals"}, "operand": operand}),
                ),
            )
            .await,
        );
    }
    let by_header = |value: &str| {
        json!({"op": "header_check",
               "key_op": {"cmp": "equals"},
               "key_operand": {"header_op": "literal", "value": "content-type"},
               "value_op": {"cmp": "equals"},
               "value_operand": {"header_op": "literal", "value": value}})
    };
    for value in ["1", "true"] {
        ids.push(create(&s, with_assertion(&target.url, by_header(value))).await);
    }

    run(&s, Utc::now()).await;

    for id in ids {
        let (_, kind, reason) = last_check(&s.db.pool, id).await;
        assert_eq!(kind.as_deref(), Some("assertion_evaluation_error"));
        let reason = reason.unwrap();
        assert!(!reason.contains("s3cr3t"), "{reason}");
        assert!(!reason.contains("application/json"), "{reason}");
    }
}

/// Cloud metadata hands the machine's credentials to whoever asks from it.
#[actix_web::test]
async fn cloud_metadata_is_never_requested_not_even_through_a_redirect() {
    let s = setup().await;
    let mut ids = Vec::new();
    for url in [
        "http://169.254.169.254/latest/meta-data/",
        "http://[::ffff:169.254.169.254]/",
        "http://2852039166/",
    ] {
        ids.push(create(&s, config(url)).await);
    }
    ids.push(create(&s, config(&redirect_to("http://169.254.169.254/").await)).await);

    run(&s, Utc::now()).await;

    for id in ids {
        let (status, kind, reason) = last_check(&s.db.pool, id).await;
        assert_eq!(status, "failure");
        assert_eq!(kind.as_deref(), Some("connection_error"));
        let reason = reason.unwrap();
        assert!(reason.starts_with("Destination not allowed"), "{reason}");
    }
}

/// With loopback trusted, a monitor pointed at Rustrak itself would otherwise
/// act as the owner for whoever may create one.
#[actix_web::test]
async fn a_check_of_rustrak_itself_never_acts_as_the_owner() {
    let s = setup().await;
    rustrak::services::UsersService::create_user(
        &s.db.pool,
        &rustrak::models::CreateUserRequest {
            email: "owner@example.com".to_string(),
            password: "password123".to_string(),
        },
        rustrak::models::UserRole::Admin,
    )
    .await
    .unwrap();
    let mut trusting = crate::common::config();
    trusting.auth_trusted_networks = vec!["127.0.0.0/8".parse().unwrap()];
    let state = crate::common::state(&s.db.pool, trusting).await;
    let server = actix_web::HttpServer::new(move || rustrak::app::app(&state))
        .workers(1)
        .bind("127.0.0.1:0")
        .unwrap();
    let url = format!("http://{}/api/projects", server.addrs()[0]);
    actix_web::rt::spawn(server.run());

    // The same request from anyone else on the network is the owner's.
    let direct = reqwest::Client::new()
        .post(&url)
        .json(&json!({"name": "direct"}))
        .send()
        .await
        .unwrap();
    assert_eq!(direct.status(), 201);

    let mut c = config(&url);
    c["method"] = json!("POST");
    c["headers"] = json!([["Content-Type", "application/json"]]);
    c["body"] = json!(r#"{"name":"escalated"}"#);
    create(&s, c).await;
    // Without configured headers, a check goes through the other client.
    let plain = create(&s, config(&url)).await;
    let redirected = create(&s, config(&redirect_to(&url).await)).await;
    run(&s, Utc::now()).await;

    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM projects ORDER BY id")
        .fetch_all(&s.db.pool)
        .await
        .unwrap();
    assert_eq!(names, ["Uptime", "direct"]);
    for id in [plain, redirected] {
        let code: Option<i32> =
            sqlx::query_scalar("SELECT http_status_code FROM uptime_checks WHERE monitor_id = $1")
                .bind(id)
                .fetch_one(&s.db.pool)
                .await
                .unwrap();
        assert_eq!(code, Some(401));
    }
}

#[actix_web::test]
async fn private_networks_can_be_closed_to_checks() {
    let s = setup_with(rustrak::config::Config {
        uptime_allow_private_networks: false,
        ..crate::common::config()
    })
    .await;
    let target = Target::start().await;
    let by_ip = create(&s, config(&target.url)).await;
    let by_name = create(&s, config(&target.url.replace("127.0.0.1", "localhost"))).await;

    run(&s, Utc::now()).await;

    for id in [by_ip, by_name] {
        let (_, kind, reason) = last_check(&s.db.pool, id).await;
        assert_eq!(kind.as_deref(), Some("connection_error"));
        assert_eq!(
            reason.as_deref(),
            Some("Destination not allowed: it is not on the public internet")
        );
    }
    assert!(target.requests.lock().unwrap().is_empty());
}

/// The migration that takes answers out of the reasons already stored.
#[actix_web::test]
async fn stored_reasons_lose_the_response_they_quoted() {
    let s = setup().await;
    let target = Target::start().await;
    let id = create(&s, config(&target.url)).await;
    for (kind, reason) in [
        (
            "assertion_evaluation_error",
            r#"cannot compare {"t":"s3cr3t"} with "x""#,
        ),
        (
            "assertion_evaluation_error",
            r#"header value "s3cr3t" is not a number"#,
        ),
        (
            "assertion_evaluation_error",
            r#"a glob cannot match ["s3cr3t"]"#,
        ),
        ("assertion_evaluation_error", "the body is not JSON: EOF"),
        ("failure", "Got non 2xx status: 503"),
    ] {
        sqlx::query(
            "INSERT INTO uptime_checks (id, project_id, monitor_id, status, status_reason_type, \
             status_reason, duration_ms, trace_id, scheduled_at, created_at) \
             VALUES ($1, $2, $3, 'failure', $4, $5, 1, 't', $6, $6)",
        )
        .bind(uuid::Uuid::new_v4())
        .bind(s.project_id)
        .bind(id)
        .bind(kind)
        .bind(reason)
        .bind(Utc::now())
        .execute(&s.db.pool)
        .await
        .unwrap();
    }

    #[cfg(feature = "sqlite")]
    let sql = include_str!(
        "../../migrations/sqlite/20261231000000_uptime_reasons_without_responses.up.sql"
    );
    #[cfg(not(feature = "sqlite"))]
    let sql = include_str!(
        "../../migrations/postgres/20261231000000_uptime_reasons_without_responses.up.sql"
    );
    sqlx::raw_sql(sql).execute(&s.db.pool).await.unwrap();

    let mut reasons: Vec<String> = sqlx::query_scalar("SELECT status_reason FROM uptime_checks")
        .fetch_all(&s.db.pool)
        .await
        .unwrap();
    reasons.sort();
    let scrubbed = "The assertion could not be evaluated on the response";
    assert_eq!(
        reasons,
        [
            "Got non 2xx status: 503",
            scrubbed,
            scrubbed,
            scrubbed,
            "the body is not JSON: EOF"
        ]
    );
}
