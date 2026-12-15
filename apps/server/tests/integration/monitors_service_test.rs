//! Check-in processing and the missed/timeout sweep, against a real database.
//! Behaviour mirrors Sentry's `monitor_consumer.py`, `logic/incidents.py` and
//! `clock_tasks/check_missed.py` / `check_timeout.py`.

use crate::common::TestDb;
use chrono::{DateTime, Duration, Utc};
use rustrak::db::DbPool;
use rustrak::models::monitor::{
    CheckIn, CheckInStatus, FailureReason, MonitorConfigInput, MonitorEnvironmentStatus,
};
use rustrak::models::schedule::Schedule;
use rustrak::models::{CreateProject, Product, UpdateProject};
use rustrak::services::ProjectService;
use rustrak::services::monitor::MonitorService;
use uuid::Uuid;

fn at(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
}

async fn project(pool: &DbPool) -> i32 {
    ProjectService::create(
        pool,
        CreateProject {
            name: format!("Crons {}", Uuid::new_v4()),
            slug: None,
            platform: None,
        },
    )
    .await
    .unwrap()
    .id
}

fn hourly(threshold: u64) -> MonitorConfigInput {
    MonitorConfigInput {
        schedule: Some(Schedule::Crontab {
            value: "0 * * * *".to_string(),
        }),
        failure_issue_threshold: Some(threshold),
        ..Default::default()
    }
}

fn check_in(id: Uuid, status: CheckInStatus, config: Option<MonitorConfigInput>) -> CheckIn {
    CheckIn::new(id, "backup", status, None, None, config, None).unwrap()
}

/// Creates the `backup` monitor (hourly) with one ok check-in at `when`.
async fn upsert(pool: &DbPool, project_id: i32, threshold: u64, when: DateTime<Utc>) {
    MonitorService::process_check_in(
        pool,
        &Default::default(),
        project_id,
        check_in(Uuid::new_v4(), CheckInStatus::Ok, Some(hourly(threshold))),
        when,
    )
    .await
    .unwrap();
}

#[actix_web::test]
async fn upsert_creates_monitor_environment_and_check_in() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;

    upsert(&db.pool, pid, 1, at("2026-01-01T05:00:10Z")).await;

    let monitor = MonitorService::get_by_slug(&db.pool, pid, "backup")
        .await
        .unwrap();
    assert_eq!(monitor.name, "backup");
    assert_eq!(monitor.environments.len(), 1);
    let env = &monitor.environments[0];
    assert_eq!(env.environment, "production");
    assert_eq!(env.status, MonitorEnvironmentStatus::Ok);
    assert_eq!(env.next_checkin, Some(at("2026-01-01T06:00:00Z")));
    assert_eq!(env.next_checkin_latest, Some(at("2026-01-01T06:01:00Z")));
    assert_eq!(env.last_checkin, Some(at("2026-01-01T05:00:10Z")));
    assert_eq!(env.recent_checkins.len(), 1);
    assert_eq!(env.recent_checkins[0].status, CheckInStatus::Ok);
}

#[actix_web::test]
async fn check_in_for_unknown_monitor_without_config_is_dropped() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;

    let result = MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        check_in(Uuid::new_v4(), CheckInStatus::Ok, None),
        Utc::now(),
    )
    .await;

    assert!(result.is_err());
    assert!(
        MonitorService::list(&db.pool, pid)
            .await
            .unwrap()
            .is_empty()
    );
}

/// Copies of `backup` under other slugs until the project has `count`
/// monitors, written directly: a check-in each would take minutes.
async fn fill_monitors(pool: &DbPool, project_id: i32, count: usize) {
    let mut tx = pool.begin().await.unwrap();
    for i in 1..count {
        sqlx::query(
            "INSERT INTO monitors (id, project_id, slug, name, config, is_muted, created_at) \
             SELECT $1, project_id, $3, $3, config, is_muted, created_at FROM monitors \
             WHERE project_id = $2 AND slug = 'backup'",
        )
        .bind(Uuid::new_v4())
        .bind(project_id)
        .bind(format!("filler-{i}"))
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
}

/// `backup` in `count` environments, `production` included.
async fn fill_environments(pool: &DbPool, project_id: i32, count: usize) {
    let mut tx = pool.begin().await.unwrap();
    for i in 1..count {
        sqlx::query(
            "INSERT INTO monitor_environments (id, monitor_id, environment, status, created_at) \
             SELECT $1, id, $3, 'active', created_at FROM monitors \
             WHERE project_id = $2 AND slug = 'backup'",
        )
        .bind(Uuid::new_v4())
        .bind(project_id)
        .bind(format!("filler-{i}"))
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
}

fn check_in_to(slug: &str, environment: Option<&str>) -> CheckIn {
    CheckIn::new(
        Uuid::new_v4(),
        slug,
        CheckInStatus::Ok,
        environment.map(str::to_string),
        None,
        Some(hourly(1)),
        None,
    )
    .unwrap()
}

/// Sentry's `MAX_MONITORS_PER_ORG` (1500), per project here: an SDK sending a new slug on every run
/// would otherwise create monitors without end. At the cap a check-in for a
/// new slug is dropped; the monitors already there keep checking in.
#[actix_web::test]
async fn a_check_in_cannot_create_a_monitor_past_the_cap() {
    use rustrak::services::monitor::MAX_MONITORS_PER_PROJECT;
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    upsert(&db.pool, pid, 1, Utc::now()).await;
    fill_monitors(&db.pool, pid, MAX_MONITORS_PER_PROJECT).await;

    let refused = MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        check_in_to("one-more", None),
        Utc::now(),
    )
    .await;
    assert!(
        matches!(refused, Err(rustrak::error::AppError::Validation(_))),
        "{refused:?}"
    );
    assert_eq!(
        MonitorService::list(&db.pool, pid).await.unwrap().len(),
        MAX_MONITORS_PER_PROJECT
    );
    MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        check_in_to("backup", None),
        Utc::now(),
    )
    .await
    .unwrap();
}

/// Sentry's `MAX_ENVIRONMENTS_PER_MONITOR`, the same way.
#[actix_web::test]
async fn a_check_in_cannot_add_an_environment_past_the_cap() {
    use rustrak::services::monitor::MAX_ENVIRONMENTS_PER_MONITOR;
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    upsert(&db.pool, pid, 1, Utc::now()).await;
    fill_environments(&db.pool, pid, MAX_ENVIRONMENTS_PER_MONITOR).await;

    let refused = MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        check_in_to("backup", Some("one-more")),
        Utc::now(),
    )
    .await;
    assert!(
        matches!(refused, Err(rustrak::error::AppError::Validation(_))),
        "{refused:?}"
    );
    let monitor = MonitorService::get_by_slug(&db.pool, pid, "backup")
        .await
        .unwrap();
    assert_eq!(monitor.environments.len(), MAX_ENVIRONMENTS_PER_MONITOR);
    MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        check_in_to("backup", Some("production")),
        Utc::now(),
    )
    .await
    .unwrap();
}

#[actix_web::test]
async fn in_progress_then_ok_with_the_same_id_is_one_check_in() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    let id = Uuid::new_v4();
    let start = at("2026-01-01T05:00:00Z");

    MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        check_in(id, CheckInStatus::InProgress, Some(hourly(1))),
        start,
    )
    .await
    .unwrap();
    MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        check_in(id, CheckInStatus::Ok, None),
        start + Duration::seconds(90),
    )
    .await
    .unwrap();

    let page = MonitorService::list_checkins(&db.pool, pid, "backup", None, 1, 50)
        .await
        .unwrap();
    assert_eq!(page.1, 1);
    let only = &page.0[0];
    assert_eq!(only.id, id);
    assert_eq!(only.status, CheckInStatus::Ok);
    // No duration sent: computed from when the check-in was opened.
    assert_eq!(only.duration_ms, Some(90_000));
}

#[actix_web::test]
async fn nil_id_closes_the_latest_in_progress_check_in() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    let id = Uuid::new_v4();
    let start = at("2026-01-01T05:00:00Z");

    MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        check_in(id, CheckInStatus::InProgress, Some(hourly(1))),
        start,
    )
    .await
    .unwrap();
    let mut done = check_in(Uuid::nil(), CheckInStatus::Error, None);
    done.duration = Some(12.5);
    MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        done,
        start + Duration::minutes(1),
    )
    .await
    .unwrap();

    let (rows, total) = MonitorService::list_checkins(&db.pool, pid, "backup", None, 1, 50)
        .await
        .unwrap();
    assert_eq!(total, 1);
    assert_eq!(rows[0].id, id);
    assert_eq!(rows[0].status, CheckInStatus::Error);
    assert_eq!(rows[0].duration_ms, Some(12_500));
}

#[actix_web::test]
async fn a_finished_check_in_cannot_change_status() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    let id = Uuid::new_v4();
    let start = at("2026-01-01T05:00:00Z");

    MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        check_in(id, CheckInStatus::Ok, Some(hourly(1))),
        start,
    )
    .await
    .unwrap();
    let again = MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        check_in(id, CheckInStatus::Error, None),
        start + Duration::minutes(1),
    )
    .await;

    assert!(again.is_err());
    let (rows, _) = MonitorService::list_checkins(&db.pool, pid, "backup", None, 1, 50)
        .await
        .unwrap();
    assert_eq!(rows[0].status, CheckInStatus::Ok);
}

#[actix_web::test]
async fn error_check_in_reports_a_failure_at_threshold_one() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    upsert(&db.pool, pid, 1, at("2026-01-01T05:00:00Z")).await;

    let failures = MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        check_in(Uuid::new_v4(), CheckInStatus::Error, None),
        at("2026-01-01T06:00:05Z"),
    )
    .await
    .unwrap();

    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].reason, FailureReason::Error);
    assert_eq!(failures[0].monitor_slug, "backup");
    let monitor = MonitorService::get_by_slug(&db.pool, pid, "backup")
        .await
        .unwrap();
    assert_eq!(
        monitor.environments[0].status,
        MonitorEnvironmentStatus::Error
    );
}

#[actix_web::test]
async fn failures_below_the_threshold_open_no_incident() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    upsert(&db.pool, pid, 2, at("2026-01-01T05:00:00Z")).await;

    let first = MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        check_in(Uuid::new_v4(), CheckInStatus::Error, None),
        at("2026-01-01T06:00:00Z"),
    )
    .await
    .unwrap();
    assert!(first.is_empty());

    let second = MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        check_in(Uuid::new_v4(), CheckInStatus::Error, None),
        at("2026-01-01T07:00:00Z"),
    )
    .await
    .unwrap();
    assert_eq!(second.len(), 1);
}

#[actix_web::test]
async fn every_failure_during_an_incident_is_reported() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    upsert(&db.pool, pid, 1, at("2026-01-01T05:00:00Z")).await;

    for hour in 6..8 {
        let failures = MonitorService::process_check_in(
            &db.pool,
            &Default::default(),
            pid,
            check_in(Uuid::new_v4(), CheckInStatus::Error, None),
            at(&format!("2026-01-01T0{hour}:00:00Z")),
        )
        .await
        .unwrap();
        assert_eq!(failures.len(), 1);
    }
}

#[actix_web::test]
async fn ok_after_an_incident_recovers_the_environment() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    upsert(&db.pool, pid, 1, at("2026-01-01T05:00:00Z")).await;
    MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        check_in(Uuid::new_v4(), CheckInStatus::Error, None),
        at("2026-01-01T06:00:00Z"),
    )
    .await
    .unwrap();

    MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        check_in(Uuid::new_v4(), CheckInStatus::Ok, None),
        at("2026-01-01T07:00:00Z"),
    )
    .await
    .unwrap();

    let monitor = MonitorService::get_by_slug(&db.pool, pid, "backup")
        .await
        .unwrap();
    assert_eq!(monitor.environments[0].status, MonitorEnvironmentStatus::Ok);
}

#[actix_web::test]
async fn muted_monitor_records_the_incident_but_reports_nothing() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    upsert(&db.pool, pid, 1, at("2026-01-01T05:00:00Z")).await;
    MonitorService::set_muted(&db.pool, pid, "backup", true)
        .await
        .unwrap();

    let failures = MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        check_in(Uuid::new_v4(), CheckInStatus::Error, None),
        at("2026-01-01T06:00:00Z"),
    )
    .await
    .unwrap();

    assert!(failures.is_empty());
    let monitor = MonitorService::get_by_slug(&db.pool, pid, "backup")
        .await
        .unwrap();
    assert_eq!(
        monitor.environments[0].status,
        MonitorEnvironmentStatus::Error
    );
}

#[actix_web::test]
async fn sweep_marks_a_missed_check_in_and_moves_the_schedule_forward() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    upsert(&db.pool, pid, 1, at("2026-01-01T05:00:00Z")).await;

    // Due 06:00, latest 06:01. Nothing yet at 06:00:30.
    assert!(
        MonitorService::sweep(&db.pool, &Default::default(), at("2026-01-01T06:00:30Z"))
            .await
            .unwrap()
            .is_empty()
    );

    let failures = MonitorService::sweep(&db.pool, &Default::default(), at("2026-01-01T06:01:00Z"))
        .await
        .unwrap();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].reason, FailureReason::Missed);

    let monitor = MonitorService::get_by_slug(&db.pool, pid, "backup")
        .await
        .unwrap();
    let env = &monitor.environments[0];
    assert_eq!(env.status, MonitorEnvironmentStatus::Error);
    assert_eq!(env.next_checkin, Some(at("2026-01-01T07:00:00Z")));
    // A synthetic check-in does not count as the job checking in.
    assert_eq!(env.last_checkin, Some(at("2026-01-01T05:00:00Z")));

    let (rows, _) = MonitorService::list_checkins(&db.pool, pid, "backup", None, 1, 50)
        .await
        .unwrap();
    let missed = rows
        .iter()
        .find(|c| c.status == CheckInStatus::Missed)
        .unwrap();
    assert_eq!(missed.date_added, at("2026-01-01T06:00:00Z"));
    assert_eq!(missed.expected_time, Some(at("2026-01-01T06:00:00Z")));

    // Running again at the same instant must not miss the same slot twice.
    assert!(
        MonitorService::sweep(&db.pool, &Default::default(), at("2026-01-01T06:01:00Z"))
            .await
            .unwrap()
            .is_empty()
    );
}

#[actix_web::test]
async fn sweep_after_downtime_records_one_miss_and_resumes_from_now() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    upsert(&db.pool, pid, 1, at("2026-01-01T05:00:00Z")).await;

    let failures = MonitorService::sweep(&db.pool, &Default::default(), at("2026-01-01T10:30:00Z"))
        .await
        .unwrap();
    assert_eq!(failures.len(), 1);

    let monitor = MonitorService::get_by_slug(&db.pool, pid, "backup")
        .await
        .unwrap();
    assert_eq!(
        monitor.environments[0].next_checkin,
        Some(at("2026-01-01T11:00:00Z"))
    );
}

#[actix_web::test]
async fn sweep_with_crons_off_raises_nothing_and_keeps_the_schedule_current() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    upsert(&db.pool, pid, 1, at("2026-01-01T05:00:00Z")).await;
    let crons = |disabled| UpdateProject {
        disabled_products: Some(disabled),
        ..Default::default()
    };
    ProjectService::update(&db.pool, pid, crons(vec![Product::Crons]))
        .await
        .unwrap();

    // Check-ins are dropped at ingest, so a due slot is no failure.
    assert!(
        MonitorService::sweep(&db.pool, &Default::default(), at("2026-01-01T10:30:00Z"))
            .await
            .unwrap()
            .is_empty()
    );

    // Turned back on, the slots slept through are not one late miss either.
    ProjectService::update(&db.pool, pid, crons(vec![]))
        .await
        .unwrap();
    assert!(
        MonitorService::sweep(&db.pool, &Default::default(), at("2026-01-01T10:31:00Z"))
            .await
            .unwrap()
            .is_empty()
    );
    let monitor = MonitorService::get_by_slug(&db.pool, pid, "backup")
        .await
        .unwrap();
    let env = &monitor.environments[0];
    assert_eq!(env.status, MonitorEnvironmentStatus::Ok);
    assert_eq!(env.next_checkin, Some(at("2026-01-01T11:00:00Z")));
}

#[actix_web::test]
async fn sweep_times_out_a_check_in_open_past_max_runtime() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    let id = Uuid::new_v4();
    let mut config = hourly(1);
    config.max_runtime = Some(10);
    MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        check_in(id, CheckInStatus::InProgress, Some(config)),
        at("2026-01-01T05:00:20Z"),
    )
    .await
    .unwrap();

    assert!(
        MonitorService::sweep(&db.pool, &Default::default(), at("2026-01-01T05:09:00Z"))
            .await
            .unwrap()
            .is_empty()
    );
    let failures = MonitorService::sweep(&db.pool, &Default::default(), at("2026-01-01T05:10:00Z"))
        .await
        .unwrap();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].reason, FailureReason::Timeout);

    let (rows, _) = MonitorService::list_checkins(&db.pool, pid, "backup", None, 1, 50)
        .await
        .unwrap();
    assert_eq!(rows[0].status, CheckInStatus::Timeout);

    // The late ok only records the duration; the run still timed out.
    MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        check_in(id, CheckInStatus::Ok, None),
        at("2026-01-01T05:20:20Z"),
    )
    .await
    .unwrap();
    let (rows, _) = MonitorService::list_checkins(&db.pool, pid, "backup", None, 1, 50)
        .await
        .unwrap();
    assert_eq!(rows[0].status, CheckInStatus::Timeout);
    assert_eq!(rows[0].duration_ms, Some(1_200_000));
}

#[actix_web::test]
async fn environments_are_tracked_separately() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    upsert(&db.pool, pid, 1, at("2026-01-01T05:00:00Z")).await;

    let staging = CheckIn::new(
        Uuid::new_v4(),
        "backup",
        CheckInStatus::Error,
        Some("staging".to_string()),
        None,
        None,
        None,
    )
    .unwrap();
    MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        staging,
        at("2026-01-01T05:30:00Z"),
    )
    .await
    .unwrap();

    let monitor = MonitorService::get_by_slug(&db.pool, pid, "backup")
        .await
        .unwrap();
    assert_eq!(monitor.environments.len(), 2);
    let status = |name: &str| {
        monitor
            .environments
            .iter()
            .find(|e| e.environment == name)
            .unwrap()
            .status
    };
    assert_eq!(status("production"), MonitorEnvironmentStatus::Ok);
    assert_eq!(status("staging"), MonitorEnvironmentStatus::Error);
}

/// Check-ins age out by the storage retention (the `crons` kind), never by
/// the sweep: the sweep keeps one 94 days old.
#[actix_web::test]
async fn sweep_keeps_old_check_ins_for_the_storage_retention() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    upsert(&db.pool, pid, 1, at("2026-01-01T05:00:00Z")).await;

    MonitorService::sweep(&db.pool, &Default::default(), at("2026-04-05T05:00:00Z"))
        .await
        .unwrap();

    let (rows, _) = MonitorService::list_checkins(&db.pool, pid, "backup", None, 1, 50)
        .await
        .unwrap();
    assert!(
        rows.iter()
            .any(|c| c.date_added == at("2026-01-01T05:00:00Z"))
    );
}

#[actix_web::test]
async fn an_older_run_finishing_ok_does_not_hide_a_newer_failure() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    upsert(&db.pool, pid, 1, at("2026-01-01T05:00:00Z")).await;
    let slow = Uuid::new_v4();
    for (id, status, when) in [
        (slow, CheckInStatus::InProgress, "2026-01-01T06:00:00Z"),
        (Uuid::new_v4(), CheckInStatus::Error, "2026-01-01T06:30:00Z"),
        (slow, CheckInStatus::Ok, "2026-01-01T06:40:00Z"),
    ] {
        MonitorService::process_check_in(
            &db.pool,
            &Default::default(),
            pid,
            check_in(id, status, None),
            at(when),
        )
        .await
        .unwrap();
    }

    let monitor = MonitorService::get_by_slug(&db.pool, pid, "backup")
        .await
        .unwrap();
    assert_eq!(
        monitor.environments[0].status,
        MonitorEnvironmentStatus::Error
    );
}

#[actix_web::test]
async fn concurrent_start_and_result_of_a_run_are_one_check_in() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    upsert(&db.pool, pid, 1, at("2026-01-01T05:00:00Z")).await;

    // `Sentry.withMonitor` sends both at once.
    let mut runs = tokio::task::JoinSet::new();
    for _ in 0..20 {
        let id = Uuid::new_v4();
        for status in [CheckInStatus::InProgress, CheckInStatus::Ok] {
            let pool = db.pool.clone();
            runs.spawn(async move {
                MonitorService::process_check_in(
                    &pool,
                    &Default::default(),
                    pid,
                    check_in(id, status, None),
                    at("2026-01-01T05:30:00Z"),
                )
                .await
            });
        }
    }
    while let Some(run) = runs.join_next().await {
        run.unwrap().unwrap();
    }

    let (_, total) = MonitorService::list_checkins(&db.pool, pid, "backup", None, 1, 10)
        .await
        .unwrap();
    assert_eq!(total, 21);
}

#[actix_web::test]
async fn a_run_that_reports_just_before_its_slot_is_not_missed() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    upsert(&db.pool, pid, 1, at("2026-01-01T05:00:10Z")).await;

    // The 06:00 run, from a clock 0.35s ahead of the server's.
    MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        check_in(Uuid::new_v4(), CheckInStatus::Ok, None),
        at("2026-01-01T05:59:59.650Z"),
    )
    .await
    .unwrap();

    let failures = MonitorService::sweep(&db.pool, &Default::default(), at("2026-01-01T06:01:00Z"))
        .await
        .unwrap();
    let monitor = MonitorService::get_by_slug(&db.pool, pid, "backup")
        .await
        .unwrap();
    let env = &monitor.environments[0];
    let statuses: Vec<_> = env.recent_checkins.iter().map(|c| c.status).collect();
    assert!(failures.is_empty(), "statuses: {statuses:?}");
    assert_eq!(env.next_checkin, Some(at("2026-01-01T07:00:00Z")));
}

#[actix_web::test]
async fn a_run_that_starts_just_before_its_slot_is_not_missed() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    upsert(&db.pool, pid, 1, at("2026-01-01T05:00:10Z")).await;

    // `Sentry.withMonitor` sends the start and the result of one run.
    let id = Uuid::new_v4();
    for (status, when) in [
        (CheckInStatus::InProgress, "2026-01-01T05:59:59.600Z"),
        (CheckInStatus::Ok, "2026-01-01T05:59:59.800Z"),
    ] {
        MonitorService::process_check_in(
            &db.pool,
            &Default::default(),
            pid,
            check_in(id, status, None),
            at(when),
        )
        .await
        .unwrap();
    }

    let failures = MonitorService::sweep(&db.pool, &Default::default(), at("2026-01-01T06:01:00Z"))
        .await
        .unwrap();
    assert!(failures.is_empty());
    let monitor = MonitorService::get_by_slug(&db.pool, pid, "backup")
        .await
        .unwrap();
    let env = &monitor.environments[0];
    assert_eq!(env.next_checkin, Some(at("2026-01-01T07:00:00Z")));
    assert_eq!(
        env.recent_checkins[0].expected_time,
        Some(at("2026-01-01T06:00:00Z"))
    );
}

#[actix_web::test]
async fn a_run_that_fails_just_before_its_slot_is_not_also_missed() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    upsert(&db.pool, pid, 1, at("2026-01-01T05:00:10Z")).await;

    let failures = MonitorService::process_check_in(
        &db.pool,
        &Default::default(),
        pid,
        check_in(Uuid::new_v4(), CheckInStatus::Error, None),
        at("2026-01-01T05:59:59.650Z"),
    )
    .await
    .unwrap();
    assert_eq!(failures.len(), 1);

    let failures = MonitorService::sweep(&db.pool, &Default::default(), at("2026-01-01T06:01:00Z"))
        .await
        .unwrap();
    let monitor = MonitorService::get_by_slug(&db.pool, pid, "backup")
        .await
        .unwrap();
    let env = &monitor.environments[0];
    let statuses: Vec<_> = env.recent_checkins.iter().map(|c| c.status).collect();
    assert!(failures.is_empty(), "statuses: {statuses:?}");
    assert_eq!(env.next_checkin, Some(at("2026-01-01T07:00:00Z")));
}

#[actix_web::test]
async fn a_new_monitor_whose_first_run_reports_just_before_its_slot_is_not_missed() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;

    // The first 06:00 run creates the monitor, with no expected slot yet.
    upsert(&db.pool, pid, 1, at("2026-01-01T05:59:59.650Z")).await;

    let failures = MonitorService::sweep(&db.pool, &Default::default(), at("2026-01-01T06:01:00Z"))
        .await
        .unwrap();
    let monitor = MonitorService::get_by_slug(&db.pool, pid, "backup")
        .await
        .unwrap();
    let env = &monitor.environments[0];
    let statuses: Vec<_> = env.recent_checkins.iter().map(|c| c.status).collect();
    assert!(failures.is_empty(), "statuses: {statuses:?}");
    assert_eq!(env.next_checkin, Some(at("2026-01-01T07:00:00Z")));
}

/// Creates the `tick` monitor (every minute) with one ok check-in at `when`.
async fn upsert_minutely(pool: &DbPool, project_id: i32, when: DateTime<Utc>) {
    let config = MonitorConfigInput {
        schedule: Some(Schedule::Crontab {
            value: "* * * * *".to_string(),
        }),
        ..Default::default()
    };
    let check_in = CheckIn::new(
        Uuid::new_v4(),
        "tick",
        CheckInStatus::Ok,
        None,
        None,
        Some(config),
        None,
    )
    .unwrap();
    MonitorService::process_check_in(pool, &Default::default(), project_id, check_in, when)
        .await
        .unwrap();
}

#[actix_web::test]
async fn a_run_that_ends_late_in_its_minute_does_not_hide_the_next_miss() {
    let cases = [Some("2026-01-01T06:00:00Z"), None]
        .into_iter()
        .flat_map(|start| [(start, CheckInStatus::Ok), (start, CheckInStatus::Error)]);
    for (start, result) in cases {
        let db = TestDb::new().await;
        let pid = project(&db.pool).await;
        upsert_minutely(&db.pool, pid, at("2026-01-01T05:59:10Z")).await;

        // The 06:00 run reports ok or error at 06:00:50, with or without a
        // start, and the 06:01 run never comes.
        let id = Uuid::new_v4();
        let reports = start
            .map(|s| (CheckInStatus::InProgress, s))
            .into_iter()
            .chain([(result, "2026-01-01T06:00:50Z")]);
        for (status, when) in reports {
            let check_in = CheckIn::new(id, "tick", status, None, None, None, None).unwrap();
            MonitorService::process_check_in(
                &db.pool,
                &Default::default(),
                pid,
                check_in,
                at(when),
            )
            .await
            .unwrap();
        }

        let monitor = MonitorService::get_by_slug(&db.pool, pid, "tick")
            .await
            .unwrap();
        assert_eq!(
            monitor.environments[0].next_checkin,
            Some(at("2026-01-01T06:01:00Z")),
            "start: {start:?}, result: {result:?}"
        );
        let failures =
            MonitorService::sweep(&db.pool, &Default::default(), at("2026-01-01T06:02:00Z"))
                .await
                .unwrap();
        assert_eq!(failures.len(), 1, "start: {start:?}, result: {result:?}");
        assert_eq!(failures[0].reason, FailureReason::Missed);
    }
}

#[cfg(feature = "postgres")]
#[actix_web::test]
async fn existing_monitor_checks_in_while_another_monitor_and_project_are_locked() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    let first_run = at("2026-01-01T05:00:00Z");
    upsert(&db.pool, pid, 1, first_run).await;
    upsert_minutely(&db.pool, pid, first_run).await;

    let mut blocker = db.pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(1, $1)")
        .bind(pid)
        .execute(&mut *blocker)
        .await
        .unwrap();
    sqlx::query(
        "SELECT id FROM monitors WHERE project_id = $1 AND slug = 'backup' FOR NO KEY UPDATE",
    )
    .bind(pid)
    .fetch_one(&mut *blocker)
    .await
    .unwrap();

    let run_id = Uuid::new_v4();
    let check_in = CheckIn::new(run_id, "tick", CheckInStatus::Ok, None, None, None, None).unwrap();
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        MonitorService::process_check_in(
            &db.pool,
            &Default::default(),
            pid,
            check_in,
            at("2026-01-01T05:01:00Z"),
        ),
    )
    .await;
    blocker.rollback().await.unwrap();
    result
        .expect("check-in waited for another monitor")
        .unwrap();

    let monitor = MonitorService::get_by_slug(&db.pool, pid, "tick")
        .await
        .unwrap();
    assert_eq!(monitor.environments[0].recent_checkins[0].id, run_id);
}

#[cfg(feature = "postgres")]
#[actix_web::test]
async fn check_in_without_config_waits_for_monitor_creation() {
    let db = TestDb::new().await;
    let pid = project(&db.pool).await;
    upsert(&db.pool, pid, 1, at("2026-01-01T05:00:00Z")).await;

    let mut creator = db.pool.begin().await.unwrap();
    let creator_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *creator)
        .await
        .unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(1, $1)")
        .bind(pid)
        .execute(&mut *creator)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO monitors (id, project_id, slug, name, config, is_muted, created_at)
         SELECT $2, project_id, 'new-monitor', 'New monitor', config, is_muted, created_at
         FROM monitors WHERE project_id = $1 AND slug = 'backup'",
    )
    .bind(pid)
    .bind(Uuid::new_v4())
    .execute(&mut *creator)
    .await
    .unwrap();

    let run_id = Uuid::new_v4();
    let check_in = CheckIn::new(
        run_id,
        "new-monitor",
        CheckInStatus::Ok,
        None,
        None,
        None,
        None,
    )
    .unwrap();
    let pool = db.pool.clone();
    let worker = tokio::spawn(async move {
        MonitorService::process_check_in(
            &pool,
            &Default::default(),
            pid,
            check_in,
            at("2026-01-01T06:00:00Z"),
        )
        .await
    });

    let waiting = crate::common::eventually(|| async {
        let waiting: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid)))",
        )
        .bind(creator_pid)
        .fetch_one(&db.pool)
        .await
        .unwrap();
        (waiting || worker.is_finished()).then_some(waiting)
    })
    .await;
    creator.commit().await.unwrap();
    let result = worker.await.unwrap();
    assert!(waiting, "check-in did not wait for creation: {result:?}");
    result.unwrap();

    let monitor = MonitorService::get_by_slug(&db.pool, pid, "new-monitor")
        .await
        .unwrap();
    assert_eq!(monitor.environments[0].recent_checkins[0].id, run_id);
}
