//! Snoozes: the conditions that lift an issue archived until one is met
//! (see [`crate::models::snooze`]).

use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

use crate::db::DbPool;
use crate::db::dialect::compare_utc;
use crate::error::{AppError, AppResult};
use crate::models::snooze::{Snooze, SnoozeRequest};
use crate::services::IssueSocialService;
use crate::services::resolution::DbConn;

/// Expired snoozes cleared per run, as Sentry's `clear_expired_snoozes`.
const CLEAR_BATCH: i64 = 1000;

pub struct SnoozeService;

impl SnoozeService {
    /// Sentry's `handle_ignored`: `issue_id`'s snooze, measured from its
    /// counts now, and its `statusDetails`.
    pub async fn save(
        conn: &mut DbConn,
        issue_id: Uuid,
        request: SnoozeRequest,
        now: DateTime<Utc>,
    ) -> AppResult<()> {
        let times_seen: i32 =
            sqlx::query_scalar("SELECT digested_event_count FROM issues WHERE id = $1")
                .bind(issue_id)
                .fetch_one(&mut *conn)
                .await?;
        let users_seen: i64 = if request.user_count.is_some() && request.user_window.is_none() {
            Self::users(conn, issue_id, None).await?
        } else {
            0
        };
        let until_at = match request.duration {
            Some(m) => Some(
                Duration::try_minutes(m)
                    .and_then(|d| now.checked_add_signed(d))
                    .ok_or_else(|| {
                        AppError::Validation("ignoreDuration is too long".to_string())
                    })?,
            ),
            None => None,
        };
        let snooze = Snooze {
            until_at,
            event_count: request.count,
            event_window: request.window.filter(|_| request.count.is_some()),
            user_count: request.user_count,
            user_window: request.user_window.filter(|_| request.user_count.is_some()),
            times_seen: times_seen.into(),
            users_seen,
        };
        sqlx::query(
            "INSERT INTO issue_snoozes (issue_id, until_at, event_count, event_window, \
             user_count, user_window, times_seen, users_seen, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(issue_id)
        .bind(snooze.until_at)
        .bind(snooze.event_count)
        .bind(snooze.event_window)
        .bind(snooze.user_count)
        .bind(snooze.user_window)
        .bind(snooze.times_seen)
        .bind(snooze.users_seen)
        .bind(now)
        .execute(&mut *conn)
        .await?;
        sqlx::query("UPDATE issues SET status_details = $2 WHERE id = $1")
            .bind(issue_id)
            .bind(snooze.status_details().to_string())
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// Removes `issue_id`'s snooze, if it has one.
    pub async fn delete(conn: &mut DbConn, issue_id: Uuid) -> AppResult<()> {
        sqlx::query("DELETE FROM issue_snoozes WHERE issue_id = $1")
            .bind(issue_id)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// `issue_id`'s snooze, if it has one.
    pub async fn get(conn: &mut DbConn, issue_id: Uuid) -> AppResult<Option<Snooze>> {
        Ok(sqlx::query_as(
            "SELECT until_at, event_count, event_window, user_count, user_window, \
             times_seen, users_seen FROM issue_snoozes WHERE issue_id = $1",
        )
        .bind(issue_id)
        .fetch_optional(&mut *conn)
        .await?)
    }

    /// The distinct users of `issue_id`'s events, since `since` when given.
    pub async fn users(
        conn: &mut DbConn,
        issue_id: Uuid,
        since: Option<DateTime<Utc>>,
    ) -> AppResult<i64> {
        let sql = "SELECT COUNT(DISTINCT user_identity) FROM events WHERE issue_id = $1";
        Ok(match since {
            Some(since) => {
                sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                    "{sql} AND {}",
                    compare_utc("ingested_at", ">=", 2)
                )))
                .bind(issue_id)
                .bind(since)
                .fetch_one(&mut *conn)
                .await?
            }
            None => {
                sqlx::query_scalar(sql)
                    .bind(issue_id)
                    .fetch_one(&mut *conn)
                    .await?
            }
        })
    }

    /// `issue_id`'s events since `since`.
    pub async fn events_since(
        conn: &mut DbConn,
        issue_id: Uuid,
        since: DateTime<Utc>,
    ) -> AppResult<i64> {
        Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT COUNT(*) FROM events WHERE issue_id = $1 AND {}",
            compare_utc("ingested_at", ">=", 2),
        )))
        .bind(issue_id)
        .bind(since)
        .fetch_one(&mut *conn)
        .await?)
    }

    /// Sentry's `clear_expired_snoozes`: every issue archived for a while
    /// that has ended comes back as `ongoing`. Returns how many.
    pub async fn clear_expired(pool: &DbPool, now: DateTime<Utc>) -> AppResult<u64> {
        let mut tx = crate::db::begin_write(pool).await?;
        let ids: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT issue_id FROM issue_snoozes WHERE {} ORDER BY issue_id LIMIT {CLEAR_BATCH}",
            compare_utc("until_at", "<", 1),
        )))
        .bind(now)
        .fetch_all(&mut *tx)
        .await?;
        let mut cleared = 0;
        for id in ids {
            // The issue first, the order a status change takes, then its
            // snooze again: an archive committed since the select replaced it.
            #[cfg(feature = "postgres")]
            sqlx::query("SELECT id FROM issues WHERE id = $1 FOR UPDATE")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            let expired = sqlx::query(sqlx::AssertSqlSafe(format!(
                "DELETE FROM issue_snoozes WHERE issue_id = $1 AND {}",
                compare_utc("until_at", "<", 2),
            )))
            .bind(id)
            .bind(now)
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if expired == 0 {
                continue;
            }
            let reopened = sqlx::query(
                "UPDATE issues SET status = 'unresolved', substatus = 'ongoing', \
                 status_details = '{}' WHERE id = $1 AND status = 'ignored'",
            )
            .bind(id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if reopened > 0 {
                IssueSocialService::record_status_change_on(&mut tx, id, None, "unresolved")
                    .await?;
                cleared += 1;
            }
        }
        tx.commit().await?;
        Ok(cleared)
    }

    /// Whether `user` had an event of `issue_id`, since `since` when given.
    pub async fn has_user(
        conn: &mut DbConn,
        issue_id: Uuid,
        user: &str,
        since: Option<DateTime<Utc>>,
    ) -> AppResult<bool> {
        let sql = "SELECT 1 FROM events WHERE issue_id = $1 AND user_identity = $2";
        let found: Option<i32> = match since {
            Some(since) => {
                sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                    "{sql} AND {} LIMIT 1",
                    compare_utc("ingested_at", ">=", 3)
                )))
                .bind(issue_id)
                .bind(user)
                .bind(since)
                .fetch_optional(&mut *conn)
                .await?
            }
            None => {
                sqlx::query_scalar(sqlx::AssertSqlSafe(format!("{sql} LIMIT 1")))
                    .bind(issue_id)
                    .bind(user)
                    .fetch_optional(&mut *conn)
                    .await?
            }
        };
        Ok(found.is_some())
    }
}
