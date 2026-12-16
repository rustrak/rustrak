//! Which cron monitor writes wait for each other on PostgreSQL. Here and not
//! with the other monitor tests because CI runs only this suite on PostgreSQL.

use crate::common::{TestDb, create_test_project};
use chrono::{DateTime, Utc};
use rustrak::db::DbPool;
use rustrak::models::monitor::{CheckIn, CheckInStatus, MonitorConfigInput};
use rustrak::models::schedule::Schedule;
use rustrak::services::monitor::MonitorService;
use uuid::Uuid;

fn at(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
}

/// Creates an hourly monitor with one ok check-in at `when`.
async fn create_monitor(pool: &DbPool, project_id: i32, slug: &str, when: DateTime<Utc>) {
    let config = MonitorConfigInput {
        schedule: Some(Schedule::Crontab {
            value: "0 * * * *".to_string(),
        }),
        ..Default::default()
    };
    let check_in = CheckIn::new(
        Uuid::new_v4(),
        slug,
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
async fn existing_monitor_checks_in_while_another_monitor_and_project_are_locked() {
    let db = TestDb::new().await;
    let pid = create_test_project(&db.pool, "Crons").await.id;
    let first_run = at("2026-01-01T05:00:00Z");
    create_monitor(&db.pool, pid, "backup", first_run).await;
    create_monitor(&db.pool, pid, "tick", first_run).await;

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

#[actix_web::test]
async fn check_in_without_config_waits_for_monitor_creation() {
    let db = TestDb::new().await;
    let pid = create_test_project(&db.pool, "Crons").await.id;
    create_monitor(&db.pool, pid, "backup", at("2026-01-01T05:00:00Z")).await;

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
