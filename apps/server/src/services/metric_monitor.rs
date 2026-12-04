//! Metric monitors: their rows, and the evaluation the scheduler runs every
//! minute. A breach is handed back for the digest to open its issue; a
//! recovery resolves that issue here, as a cron monitor's does.

use chrono::{DateTime, Utc};
use sqlx::Row;
use uuid::Uuid;

use crate::db::DbPool;
use crate::error::{AppError, AppResult};
use crate::models::metric_monitor::{
    MetricMonitor, MetricMonitorBreach, MetricMonitorStatus, ThresholdComparison, ValidMonitor,
};
use crate::models::project::Product;
use crate::models::trace_metric::{MetricAggregate, MetricType};
use crate::services::hash_grouping_key;
use crate::services::trace_metric::{parse_query, MetricFilters, MetricKey, TraceMetricService};

pub struct MetricMonitorService;

const COLUMNS: &str =
    "id, project_id, name, metric_name, metric_type, metric_unit, aggregate, query, \
     environment, window_minutes, comparison, threshold, status, last_value, \
     last_evaluated_at, created_at, updated_at";

fn from_str<T: serde::de::DeserializeOwned>(value: &str) -> AppResult<T> {
    serde_json::from_value(serde_json::Value::from(value))
        .map_err(|_| AppError::Internal(format!("stored metric monitor holds `{value}`")))
}

fn monitor(row: &<crate::db::Db as sqlx::Database>::Row) -> AppResult<MetricMonitor> {
    Ok(MetricMonitor {
        id: row.get("id"),
        project_id: row.get("project_id"),
        name: row.get("name"),
        metric_name: row.get("metric_name"),
        metric_unit: row.get("metric_unit"),
        metric_type: from_str::<MetricType>(row.get("metric_type"))?,
        aggregate: from_str::<MetricAggregate>(row.get("aggregate"))?,
        query: row.get("query"),
        environment: row.get("environment"),
        window_minutes: row.get("window_minutes"),
        comparison: from_str::<ThresholdComparison>(row.get("comparison"))?,
        threshold: row.get("threshold"),
        status: from_str::<MetricMonitorStatus>(row.get("status"))?,
        last_value: row.get("last_value"),
        last_evaluated_at: row.get("last_evaluated_at"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    })
}

fn aggregate_str(aggregate: MetricAggregate) -> String {
    serde_json::to_value(aggregate)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

impl MetricMonitorService {
    /// A project's monitors, by name.
    pub async fn list(pool: &DbPool, project_id: i32) -> AppResult<Vec<MetricMonitor>> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM metric_monitors WHERE project_id = $1 ORDER BY name, id"
        )))
        .bind(project_id)
        .fetch_all(pool)
        .await?;
        rows.iter().map(monitor).collect()
    }

    pub async fn get(pool: &DbPool, project_id: i32, id: Uuid) -> AppResult<MetricMonitor> {
        let row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM metric_monitors WHERE project_id = $1 AND id = $2"
        )))
        .bind(project_id)
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Metric monitor {id}")))?;
        monitor(&row)
    }

    pub async fn create(
        pool: &DbPool,
        project_id: i32,
        input: ValidMonitor,
    ) -> AppResult<MetricMonitor> {
        let id = Uuid::new_v4();
        let now = Utc::now();
        sqlx::query(
            "INSERT INTO metric_monitors (id, project_id, name, metric_name, metric_type, \
             aggregate, query, environment, window_minutes, comparison, threshold, status, \
             created_at, updated_at, metric_unit) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, 'ok', $12, $13, $14)",
        )
        .bind(id)
        .bind(project_id)
        .bind(&input.name)
        .bind(&input.metric_name)
        .bind(input.metric_type.as_str())
        .bind(aggregate_str(input.aggregate))
        .bind(&input.query)
        .bind(&input.environment)
        .bind(input.window_minutes)
        .bind(input.comparison.as_str())
        .bind(input.threshold)
        .bind(now)
        .bind(now)
        .bind(&input.metric_unit)
        .execute(pool)
        .await?;
        Self::get(pool, project_id, id).await
    }

    /// Replaces what a monitor is. A change to what it reads or to its rule
    /// starts it over: the old rule's issue is resolved and the next run
    /// reads the new one afresh. A new name alone keeps where it stands.
    pub async fn update(
        pool: &DbPool,
        project_id: i32,
        id: Uuid,
        input: ValidMonitor,
    ) -> AppResult<MetricMonitor> {
        let before = Self::get(pool, project_id, id).await?;
        let same_rule = before.metric_name == input.metric_name
            && before.metric_type == input.metric_type
            && before.metric_unit == input.metric_unit
            && before.aggregate == input.aggregate
            && before.query == input.query
            && before.environment == input.environment
            && before.window_minutes == input.window_minutes
            && before.comparison == input.comparison
            && before.threshold == input.threshold;
        // The old rule's issue is resolved first: a write that fails after
        // it leaves an issue the next run reopens, never one left open.
        if !same_rule {
            Self::resolve_issue(pool, project_id, id).await?;
        }
        let updated = sqlx::query(
            "UPDATE metric_monitors SET name = $1, metric_name = $2, metric_type = $3, \
             aggregate = $4, query = $5, environment = $6, window_minutes = $7, \
             comparison = $8, threshold = $9, updated_at = $10, metric_unit = $13 \
             WHERE project_id = $11 AND id = $12",
        )
        .bind(&input.name)
        .bind(&input.metric_name)
        .bind(input.metric_type.as_str())
        .bind(aggregate_str(input.aggregate))
        .bind(&input.query)
        .bind(&input.environment)
        .bind(input.window_minutes)
        .bind(input.comparison.as_str())
        .bind(input.threshold)
        .bind(Utc::now())
        .bind(project_id)
        .bind(id)
        .bind(&input.metric_unit)
        .execute(pool)
        .await?
        .rows_affected();
        if updated == 0 {
            return Err(AppError::NotFound(format!("Metric monitor {id}")));
        }
        if !same_rule {
            sqlx::query(
                "UPDATE metric_monitors SET status = 'ok', last_value = NULL, \
                 last_evaluated_at = NULL WHERE id = $1",
            )
            .bind(id)
            .execute(pool)
            .await?;
        }
        Self::get(pool, project_id, id).await
    }

    /// Deletes a monitor and resolves its open issue, which nothing would
    /// ever close otherwise. Its history stays.
    pub async fn delete(pool: &DbPool, project_id: i32, id: Uuid) -> AppResult<()> {
        // Resolved first, so a delete that fails can be retried: once the row
        // is gone, a retry is a 404 that never reaches the issue.
        Self::resolve_issue(pool, project_id, id).await?;
        let deleted = sqlx::query("DELETE FROM metric_monitors WHERE project_id = $1 AND id = $2")
            .bind(project_id)
            .bind(id)
            .execute(pool)
            .await?
            .rows_affected();
        if deleted == 0 {
            return Err(AppError::NotFound(format!("Metric monitor {id}")));
        }
        Ok(())
    }

    /// Reads every monitor over the window that ends at `now`. Returns the
    /// monitors that just crossed their threshold, for the digest to open
    /// their issue; the ones that came back have theirs resolved here. A
    /// project with metrics off is skipped: nothing arrives there, which
    /// must not read as a quiet metric.
    pub async fn evaluate(
        pool: &DbPool,
        now: DateTime<Utc>,
    ) -> AppResult<Vec<MetricMonitorBreach>> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {}, p.disabled_products FROM metric_monitors m \
             JOIN projects p ON p.id = m.project_id",
            COLUMNS
                .split(", ")
                .map(|c| format!("m.{}", c.trim()))
                .collect::<Vec<_>>()
                .join(", ")
        )))
        .fetch_all(pool)
        .await?;

        let mut breaches = Vec::new();
        for row in &rows {
            let disabled: sqlx::types::Json<Vec<Product>> = row.get("disabled_products");
            if disabled.0.contains(&Product::Metrics) {
                continue;
            }
            // One monitor that cannot be read or evaluated must not stop the
            // rest: its row is left as it was, so the next run retries it.
            match Self::evaluate_one(pool, row, now).await {
                Ok(breach) => breaches.extend(breach),
                Err(e) => log::warn!(
                    "metric monitor {} not evaluated: {e}",
                    row.get::<Uuid, _>("id")
                ),
            }
        }
        Ok(breaches)
    }

    /// One monitor's run: its new status is written, and a breach to report
    /// is handed back when it just crossed, or when it is still across and
    /// its issue was resolved by hand (Sentry forbids that; here the issue
    /// reopens, so it never reads as fixed while the metric is not).
    async fn evaluate_one(
        pool: &DbPool,
        row: &<crate::db::Db as sqlx::Database>::Row,
        now: DateTime<Utc>,
    ) -> AppResult<Option<MetricMonitorBreach>> {
        let m = monitor(row)?;
        // Not due yet. The scheduler's minute ticks drift by a few
        // seconds, so a run half a minute early counts as on time.
        let due = crate::models::metric_monitor::resolution(m.window_minutes)
            - chrono::Duration::seconds(30);
        if m.last_evaluated_at.is_some_and(|last| now - last < due) {
            return Ok(None);
        }
        let filters = MetricFilters {
            period_hours: 0,
            environment: m.environment.clone(),
            attributes: parse_query(m.query.as_deref())?,
            between: Some((now - chrono::Duration::minutes(m.window_minutes), now)),
        };
        let key = MetricKey {
            name: m.metric_name.clone(),
            metric_type: m.metric_type,
            unit: m.metric_unit.clone(),
        };
        let value =
            TraceMetricService::window_value(pool, m.project_id, &key, m.aggregate, &filters)
                .await?;

        // No value (a percentile of nothing) moves nothing.
        let status = match value {
            Some(v) if m.comparison.breached(v, m.threshold) => MetricMonitorStatus::Triggered,
            Some(_) => MetricMonitorStatus::Ok,
            None => m.status,
        };
        let report = match (m.status, status, value) {
            (MetricMonitorStatus::Ok, MetricMonitorStatus::Triggered, Some(_)) => true,
            (MetricMonitorStatus::Triggered, MetricMonitorStatus::Triggered, Some(_)) => {
                Self::issue_resolved(pool, m.project_id, m.id).await?
            }
            (MetricMonitorStatus::Triggered, MetricMonitorStatus::Ok, _) => {
                Self::resolve_issue(pool, m.project_id, m.id).await?;
                false
            }
            _ => false,
        };
        // Only the monitor as it was read: an edit or a delete while its
        // window was being read wins, and its result is dropped.
        let written = sqlx::query(
            "UPDATE metric_monitors SET status = $1, last_value = $2, \
             last_evaluated_at = $3 WHERE id = $4 AND updated_at = $5",
        )
        .bind(match status {
            MetricMonitorStatus::Ok => "ok",
            MetricMonitorStatus::Triggered => "triggered",
        })
        .bind(value)
        .bind(now)
        .bind(m.id)
        .bind(m.updated_at)
        .execute(pool)
        .await?
        .rows_affected();
        if written == 0 {
            return Ok(None);
        }

        Ok(value.filter(|_| report).map(|value| MetricMonitorBreach {
            project_id: m.project_id,
            monitor_id: m.id,
            name: m.name,
            aggregate: m.aggregate,
            metric_name: m.metric_name,
            value,
            comparison: m.comparison,
            threshold: m.threshold,
            window_minutes: m.window_minutes,
            environment: m.environment,
            occurred_at: now,
        }))
    }

    /// Whether the issue a monitor's breaches went into was resolved, or
    /// never opened.
    async fn issue_resolved(pool: &DbPool, project_id: i32, monitor_id: Uuid) -> AppResult<bool> {
        let key_hash = hash_grouping_key(&MetricMonitorBreach::fingerprint(monitor_id));
        let status: Option<String> = sqlx::query_scalar(
            "SELECT status FROM issues WHERE id IN (\
             SELECT issue_id FROM groupings WHERE project_id = $1 AND grouping_key_hash = $2)",
        )
        .bind(project_id)
        .bind(key_hash)
        .fetch_optional(pool)
        .await?;
        // No issue at all is one whose event was lost (a restart between
        // saving the status and storing the event): report it again.
        Ok(matches!(status.as_deref(), None | Some("resolved")))
    }

    /// Resolves the issue a monitor's breaches went into.
    async fn resolve_issue(pool: &DbPool, project_id: i32, monitor_id: Uuid) -> AppResult<()> {
        let key_hash = hash_grouping_key(&MetricMonitorBreach::fingerprint(monitor_id));
        sqlx::query(
            r#"
            UPDATE issues SET status = 'resolved', substatus = NULL, status_details = '{}'
            WHERE status = 'unresolved' AND id IN (
                SELECT issue_id FROM groupings WHERE project_id = $1 AND grouping_key_hash = $2
            )
            "#,
        )
        .bind(project_id)
        .bind(key_hash)
        .execute(pool)
        .await?;
        Ok(())
    }
}
