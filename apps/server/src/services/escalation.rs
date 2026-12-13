//! The forecasts of issues archived until escalating, and the counts they
//! are checked against (see [`crate::models::escalation`]).

use chrono::{DateTime, Duration, DurationRound, Utc};
use uuid::Uuid;

use crate::db::dialect::{bucket, bucket_time, compare_utc};
use crate::error::{AppError, AppResult};
use crate::models::escalation;
use crate::services::resolution::DbConn;

pub struct EscalationService;

impl EscalationService {
    /// Sentry's `generate_and_save_forecasts`: `issue_id`'s forecast from
    /// its events over the week before `now`.
    pub async fn save_forecast(
        conn: &mut DbConn,
        issue_id: Uuid,
        now: DateTime<Utc>,
    ) -> AppResult<()> {
        let rows: Vec<(i64, i64)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {} AS hour, COUNT(*) FROM events WHERE issue_id = $1 AND {} AND {} GROUP BY 1",
            bucket("timestamp", 3600),
            compare_utc("timestamp", ">=", 2),
            compare_utc("timestamp", "<", 3),
        )))
        .bind(issue_id)
        .bind(now - Duration::days(7))
        .bind(now)
        .fetch_all(&mut *conn)
        .await?;
        let hours = rows
            .into_iter()
            .map(|(hour, count)| Ok((bucket_time(hour)?, count as u64)))
            .collect::<AppResult<Vec<_>>>()?;
        let forecast = serde_json::to_string(&escalation::forecast(&hours, now))
            .map_err(|e| AppError::Internal(e.to_string()))?;
        sqlx::query(
            "INSERT INTO issue_forecasts (issue_id, forecast, date_added) VALUES ($1, $2, $3) \
             ON CONFLICT (issue_id) DO UPDATE SET forecast = excluded.forecast, date_added = excluded.date_added",
        )
        .bind(issue_id)
        .bind(forecast)
        .bind(now)
        .execute(&mut *conn)
        .await?;
        Ok(())
    }

    /// The most events `issue_id` may have in an hour today; ten without a
    /// forecast, as Sentry's `ONE_EVENT_FORECAST`.
    pub async fn todays_limit(
        conn: &mut DbConn,
        issue_id: Uuid,
        now: DateTime<Utc>,
    ) -> AppResult<u64> {
        let row: Option<(String, DateTime<Utc>)> =
            sqlx::query_as("SELECT forecast, date_added FROM issue_forecasts WHERE issue_id = $1")
                .bind(issue_id)
                .fetch_optional(&mut *conn)
                .await?;
        let limit = match row {
            Some((forecast, made)) => {
                let forecast: Vec<u64> = serde_json::from_str(&forecast)
                    .map_err(|e| AppError::Internal(e.to_string()))?;
                escalation::todays_limit(&forecast, made.date_naive(), now.date_naive())
            }
            None => None,
        };
        Ok(limit.unwrap_or(escalation::ONE_EVENT_FORECAST[0]))
    }

    /// `issue_id`'s events since the start of `now`'s hour.
    pub async fn hour_count(
        conn: &mut DbConn,
        issue_id: Uuid,
        now: DateTime<Utc>,
    ) -> AppResult<u64> {
        let hour = now.duration_trunc(Duration::hours(1)).unwrap_or(now);
        let count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT COUNT(*) FROM events WHERE issue_id = $1 AND {} AND {}",
            compare_utc("timestamp", ">=", 2),
            compare_utc("timestamp", "<", 3),
        )))
        .bind(issue_id)
        .bind(hour)
        .bind(hour + Duration::hours(1))
        .fetch_one(&mut *conn)
        .await?;
        Ok(count as u64)
    }

    /// Sentry's daily `run_escalating_forecast`: a new forecast, from the
    /// last week, for every issue archived until escalating. Returns how many.
    pub async fn refresh_forecasts(pool: &crate::db::DbPool, now: DateTime<Utc>) -> AppResult<u64> {
        let ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM issues WHERE status = 'ignored' AND substatus = 'archived_until_escalating'")
            .fetch_all(pool)
            .await?;
        let mut conn = pool.acquire().await?;
        for &id in &ids {
            Self::save_forecast(&mut conn, id, now).await?;
        }
        Ok(ids.len() as u64)
    }
}
