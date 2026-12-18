//! A replay purge against a segment arriving, on PostgreSQL: SQLite has one
//! writer, so the two never overlap there.

use crate::common::{TestDb, create_test_project};
use chrono::{Duration, Utc};
use rustrak::models::CleanupFilter;
use rustrak::services::StorageService;
use uuid::Uuid;

/// The purge waits for the row a segment is updating: by the time it gets
/// it, the replay is no longer old.
#[actix_web::test]
async fn a_purge_spares_a_replay_a_segment_is_bringing_up_to_date() {
    let db = TestDb::new().await;
    let project_id = create_test_project(&db.pool, "Replays").await.id;
    let now = Utc::now();
    sqlx::query(
        "INSERT INTO replays (project_id, id, started_at, finished_at, segment_count, last_segment_at)
         VALUES ($1, $2, $3, $3, 1, $3)",
    )
    .bind(project_id)
    .bind(Uuid::new_v4())
    .bind(now - Duration::days(60))
    .execute(&db.pool)
    .await
    .unwrap();
    let mut segment = db.pool.begin().await.unwrap();
    sqlx::query("UPDATE replays SET last_segment_at = $1")
        .bind(now)
        .execute(&mut *segment)
        .await
        .unwrap();

    let purge = tokio::spawn({
        let pool = db.pool.clone();
        async move { StorageService::execute_cleanup(&pool, 30, None, CleanupFilter::all()).await }
    });
    crate::common::eventually(|| async {
        let waiting: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE datname = current_database()
             AND wait_event_type = 'Lock' AND query LIKE 'DELETE FROM replays%')",
        )
        .fetch_one(&db.pool)
        .await
        .unwrap();
        waiting.then_some(())
    })
    .await;
    segment.commit().await.unwrap();
    purge.await.unwrap().unwrap();

    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM replays")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(left, 1);
}
