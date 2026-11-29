//! The Queries tab's reads: database spans grouped by their query's shape
//! (`services::query_shape`), as Sentry's Queries module groups them.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sqlx::Row;
use uuid::Uuid;

use crate::db::dialect::{like_pattern, since_utc};
use crate::db::DbPool;
use crate::error::AppResult;
use crate::models::{QueryCall, QueryDetailResponse, QueryStatsResponse, QueryTransaction};
use crate::services::transaction::{percentile_cont, series, Sample};

/// How many endpoints and slowest calls a query's page lists.
const LISTED: usize = 10;

/// What narrows the queries.
#[derive(Debug, Clone)]
pub struct QueriesFilter {
    pub environment: Option<String>,
    pub period_hours: i64,
    /// Keeps the queries whose shape contains it, ignoring case.
    pub query: Option<String>,
}

impl QueriesFilter {
    /// `FROM` and `WHERE` over the window's grouped spans, binding `$1` to
    /// `$5`: the project, the environment twice and the search twice. The
    /// transaction is joined only to read an environment its spans do not
    /// repeat.
    fn scope_sql(&self) -> String {
        let environment = if self.environment.is_some() {
            "LEFT JOIN transactions t ON t.id = s.transaction_id \
             WHERE ($2 IS NULL OR COALESCE(s.environment, t.environment) = $3)"
        } else {
            "WHERE ($2 IS NULL OR $3 IS NULL)"
        };
        format!(
            "FROM spans s \
             JOIN query_shapes q ON q.project_id = s.project_id AND q.query_group = s.query_group \
             {environment} AND s.project_id = $1 AND s.query_group IS NOT NULL \
               AND {} AND ($4 IS NULL OR LOWER(q.shape) LIKE $5 ESCAPE '\\')",
            since_utc("s.start_timestamp", Some(self.period_hours))
        )
    }
}

/// A group as the API names it: its 8 bytes in hex.
pub fn group_hex(group: i64) -> String {
    format!("{:016x}", group as u64)
}

/// The group a hex id names, `None` for one that is not 16 hex characters.
fn group_from_hex(hex: &str) -> Option<i64> {
    (hex.len() == 16)
        .then(|| u64::from_str_radix(hex, 16).ok())
        .flatten()
        .map(|g| g as i64)
}

/// The list's query, binding `$1` to `$7`.
fn list_sql(filter: &QueriesFilter) -> String {
    format!(
        "SELECT s.query_group, q.shape, COUNT(*) AS cnt, \
                SUM(s.duration_ms) AS total, AVG(s.duration_ms) AS avg, \
                COUNT(*) OVER () AS groups, SUM(SUM(s.duration_ms)) OVER () AS time \
         {} \
         GROUP BY s.query_group, q.shape \
         ORDER BY total DESC, s.query_group ASC \
         LIMIT $6 OFFSET $7",
        filter.scope_sql()
    )
}

pub struct QueryService;

impl QueryService {
    /// The window's query shapes, the most time spent in the database first:
    /// a fast query run constantly can cost more than a slow one run once.
    pub async fn list(
        pool: &DbPool,
        project_id: i32,
        page: i64,
        per_page: i64,
        filter: &QueriesFilter,
    ) -> AppResult<(Vec<QueryStatsResponse>, i64)> {
        let offset = crate::pagination::offset(page, per_page);
        let sql = list_sql(filter);
        let like = like_pattern(filter.query.as_deref());
        let rows = sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(project_id)
            .bind(filter.environment.as_deref())
            .bind(filter.environment.as_deref())
            .bind(like.as_deref())
            .bind(like.as_deref())
            .bind(per_page)
            .bind(offset)
            .fetch_all(pool)
            .await?;

        let mut groups = rows.first().map_or(0, |row| row.get("groups"));
        // A page past the last has no row to carry the count.
        if rows.is_empty() && offset > 0 {
            let sql = format!(
                "SELECT COUNT(DISTINCT s.query_group) {}",
                filter.scope_sql()
            );
            groups = sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql))
                .bind(project_id)
                .bind(filter.environment.as_deref())
                .bind(filter.environment.as_deref())
                .bind(like.as_deref())
                .bind(like.as_deref())
                .fetch_one(pool)
                .await?;
        }
        let time: f64 = rows.first().map_or(0.0, |row| row.get("time"));
        let out = rows
            .iter()
            .map(|row| {
                let total_ms: f64 = row.get("total");
                QueryStatsResponse {
                    group: group_hex(row.get("query_group")),
                    shape: row.get("shape"),
                    count: row.get("cnt"),
                    avg_ms: row.get("avg"),
                    total_ms,
                    time_share: if time > 0.0 { total_ms / time } else { 0.0 },
                }
            })
            .collect();
        Ok((out, groups))
    }

    /// One query shape over the window, `None` for a group the project
    /// never stored: its figures, its trend, where it runs, its slowest calls.
    // Reads every run of the one query in the window and sums them here; move
    // it into SQL if one query ever runs millions of times in a window.
    pub async fn detail(
        pool: &DbPool,
        project_id: i32,
        group: &str,
        filter: &QueriesFilter,
    ) -> AppResult<Option<QueryDetailResponse>> {
        let Some(group_id) = group_from_hex(group) else {
            return Ok(None);
        };
        let shape: Option<String> = sqlx::query_scalar(
            "SELECT shape FROM query_shapes WHERE project_id = $1 AND query_group = $2",
        )
        .bind(project_id)
        .bind(group_id)
        .fetch_optional(pool)
        .await?;
        let Some(shape) = shape else {
            return Ok(None);
        };

        let sql = format!(
            "SELECT s.id, s.start_timestamp, s.duration_ms, s.status, s.transaction_id, \
                    t.transaction_name, t.op \
             FROM spans s LEFT JOIN transactions t ON t.id = s.transaction_id \
             WHERE s.project_id = $1 AND s.query_group = $2 AND s.duration_ms IS NOT NULL \
               AND s.start_timestamp IS NOT NULL \
               AND ($3 IS NULL OR COALESCE(s.environment, t.environment) = $4) AND {}",
            since_utc("s.start_timestamp", Some(filter.period_hours))
        );
        type Run = (
            Uuid,
            DateTime<Utc>,
            f64,
            Option<String>,
            Option<Uuid>,
            Option<String>,
            Option<String>,
        );
        let mut runs: Vec<Run> = sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(project_id)
            .bind(group_id)
            .bind(filter.environment.as_deref())
            .bind(filter.environment.as_deref())
            .fetch_all(pool)
            .await?;

        let samples: Vec<Sample> = runs
            .iter()
            .map(|(_, at, ms, status, ..)| (*at, *ms, status.clone()))
            .collect();
        let mut durations: Vec<f64> = samples.iter().map(|(_, ms, _)| *ms).collect();
        durations.sort_by(|a, b| a.total_cmp(b));
        let count = durations.len() as i64;
        let total_ms: f64 = durations.iter().sum();

        let mut by_transaction: HashMap<(String, Option<String>), (i64, f64)> = HashMap::new();
        for (_, _, ms, _, _, name, op) in &runs {
            if let Some(name) = name {
                let entry = by_transaction
                    .entry((name.clone(), op.clone()))
                    .or_default();
                entry.0 += 1;
                entry.1 += ms;
            }
        }
        let mut transactions: Vec<QueryTransaction> = by_transaction
            .into_iter()
            .map(
                |((transaction_name, op), (count, total_ms))| QueryTransaction {
                    transaction_name,
                    op,
                    count,
                    total_ms,
                },
            )
            .collect();
        transactions.sort_by(|a, b| {
            b.total_ms
                .total_cmp(&a.total_ms)
                .then_with(|| a.transaction_name.cmp(&b.transaction_name))
        });
        transactions.truncate(LISTED);

        runs.sort_by(|a, b| b.2.total_cmp(&a.2));
        runs.truncate(LISTED);
        let mut slowest = Vec::with_capacity(runs.len());
        for (id, at, ms, _, transaction_id, transaction_name, _) in runs {
            let description: Option<String> = sqlx::query_scalar(concat!(
                "SELECT ",
                crate::span_description!(),
                " FROM spans WHERE id = $1"
            ))
            .bind(id)
            .fetch_optional(pool)
            .await?
            .flatten();
            slowest.push(QueryCall {
                description: description.unwrap_or_default(),
                duration_ms: ms,
                timestamp: at,
                transaction_id,
                transaction_name,
            });
        }

        Ok(Some(QueryDetailResponse {
            group: group_hex(group_id),
            shape,
            count,
            avg_ms: if count > 0 {
                total_ms / count as f64
            } else {
                0.0
            },
            p95_ms: percentile_cont(&durations, 0.95),
            total_ms,
            series: series(&samples, filter.period_hours, Utc::now().timestamp()),
            transactions,
            slowest,
        }))
    }
}

#[cfg(all(test, not(feature = "postgres")))]
mod tests {
    use super::*;

    /// A migrated database that was never analyzed, as a new install's is,
    /// reads only the window's spans, through the project's time index. No
    /// index of its own: one cost 4% of transaction ingest on Linux, an
    /// extra write per database span.
    #[tokio::test]
    async fn the_list_reads_only_the_windows_spans() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        crate::db::run_migrations(&pool).await.unwrap();
        let filter = QueriesFilter {
            environment: None,
            period_hours: 24,
            query: None,
        };
        let sql = format!("EXPLAIN QUERY PLAN {}", list_sql(&filter));
        let rows: Vec<(i64, i64, i64, String)> = sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(1)
            .bind(None::<String>)
            .bind(None::<String>)
            .bind(None::<String>)
            .bind(None::<String>)
            .bind(20)
            .bind(0)
            .fetch_all(&pool)
            .await
            .unwrap();
        let plan: Vec<String> = rows.into_iter().map(|r| r.3).collect();
        assert!(
            plan.iter()
                .any(|p| p.contains("USING INDEX idx_spans_project_start")),
            "{plan:?}"
        );
    }
}
