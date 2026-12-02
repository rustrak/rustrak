//! The Queries tab's reads: database spans grouped by their query's shape
//! (`services::query_shape`), as Sentry's Queries module groups them.

use chrono::{DateTime, Utc};
use sqlx::Row;
use uuid::Uuid;

use crate::db::dialect::{in_list, json_list, like_pattern, since_utc};
use crate::db::DbPool;
use crate::error::AppResult;
use crate::models::{QueryCall, QueryDetailResponse, QueryStatsResponse, QueryTransaction};
use crate::services::transaction::{percentile_cont, series, Sample};

/// How many endpoints and slowest calls a query's page lists.
const LISTED: i64 = 10;

/// What narrows the queries.
#[derive(Debug, Clone)]
pub struct QueriesFilter {
    /// Any of these environments, comma-separated.
    pub environment: Option<String>,
    pub period_hours: i64,
    /// Keeps the queries whose shape contains it, ignoring case.
    pub query: Option<String>,
    pub sort: QuerySort,
    pub order: crate::pagination::SortOrder,
}

impl QueriesFilter {
    /// `FROM` and `WHERE` over the window's timed spans of one project,
    /// binding `$1` to `$3`: the project and the environments twice. A span
    /// stored with no end has no duration, and would make a group's sums
    /// NULL. What is read is in `idx_spans_project_start`, the environment
    /// too: a database span keeps its transaction's. One grouped before it
    /// did, with none, is read from its transaction.
    fn spans_sql(&self) -> String {
        let environment = if self.environment.is_some() {
            format!(
                "{} OR (s.environment IS NULL AND EXISTS (SELECT 1 FROM transactions t \
                 WHERE t.id = s.transaction_id AND {}))",
                in_list("s.environment", 3),
                in_list("t.environment", 3)
            )
        } else {
            "$3 IS NULL".to_string()
        };
        format!(
            "FROM spans s WHERE ($2 IS NULL OR {environment}) AND s.project_id = $1 \
             AND s.query_group IS NOT NULL AND s.duration_ms IS NOT NULL AND {}",
            since_utc("s.start_timestamp", Some(self.period_hours))
        )
    }

    /// The environments as the JSON list `in_list` binds.
    fn environments(&self) -> Option<String> {
        json_list(self.environment.as_deref())
    }
}

/// How the queries are ranked.
#[derive(Debug, Default, Clone, Copy, serde::Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum QuerySort {
    /// Most time taken in all, runs times duration.
    #[default]
    TimeSpent,
    /// Most run.
    Count,
    /// Slowest on average.
    Avg,
    /// Slowest single run.
    Max,
}

impl QuerySort {
    fn column(self) -> &'static str {
        match self {
            Self::TimeSpent => "g.total",
            Self::Count => "g.cnt",
            Self::Avg => "g.avg",
            Self::Max => "g.slowest",
        }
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

/// The window's spans grouped first, then named: the shapes join the few
/// groups, not every span. Joined the other way round, PostgreSQL without
/// statistics reads the spans once per shape.
fn grouped_sql(filter: &QueriesFilter) -> String {
    format!(
        "FROM (SELECT s.query_group, COUNT(*) AS cnt, SUM(s.duration_ms) AS total, \
                      AVG(s.duration_ms) AS avg, MAX(s.duration_ms) AS slowest \
               {} GROUP BY s.query_group) g \
         JOIN query_shapes q ON q.project_id = $1 AND q.query_group = g.query_group \
         WHERE ($4 IS NULL OR LOWER(q.shape) LIKE $5 ESCAPE '\\')",
        filter.spans_sql()
    )
}

/// The list's query, binding `$1` to `$7`.
fn list_sql(filter: &QueriesFilter) -> String {
    format!(
        "SELECT g.query_group, q.shape, g.cnt, g.total, g.avg, g.slowest, \
                COUNT(*) OVER () AS groups, SUM(g.total) OVER () AS time \
         {} ORDER BY {} {}, g.query_group ASC LIMIT $6 OFFSET $7",
        grouped_sql(filter),
        filter.sort.column(),
        filter.order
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
        let environments = filter.environments();
        let rows = sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(project_id)
            .bind(environments.as_deref())
            .bind(environments.as_deref())
            .bind(like.as_deref())
            .bind(like.as_deref())
            .bind(per_page)
            .bind(offset)
            .fetch_all(pool)
            .await?;

        let mut groups = rows.first().map_or(0, |row| row.get("groups"));
        // A page past the last has no row to carry the count.
        if rows.is_empty() && offset > 0 {
            let sql = format!("SELECT COUNT(*) {}", grouped_sql(filter));
            groups = sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql))
                .bind(project_id)
                .bind(environments.as_deref())
                .bind(environments.as_deref())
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
                    max_ms: row.get("slowest"),
                    time_share: if time > 0.0 { total_ms / time } else { 0.0 },
                }
            })
            .collect();
        Ok((out, groups))
    }

    /// One query shape over the window, `None` for a group the project
    /// never stored: its figures, its trend, where it runs, its slowest calls.
    ///
    /// The runs come back as their id, time and duration only, for the
    /// trend, the p95 and the slowest; where it runs is ranked in SQL. Two
    /// reads of the window's spans, and no text per run, so a query run
    /// constantly is not held in memory with its names.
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
        let environments = filter.environments();
        // The group's runs, binding `$1` to `$4`: the project, the
        // environments twice and the group.
        let runs = format!("{} AND s.query_group = $4", filter.spans_sql());

        // Whether each run failed, as a flag: its status text is not kept.
        let sql = format!(
            "SELECT s.id, s.start_timestamp, s.duration_ms, \
                    CASE WHEN s.status IS NOT NULL \
                          AND s.status NOT IN ('ok', 'cancelled', 'unknown') \
                         THEN 1 ELSE 0 END AS failed {runs}"
        );
        let mut timed: Vec<(Uuid, DateTime<Utc>, f64, i32)> =
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(project_id)
                .bind(environments.as_deref())
                .bind(environments.as_deref())
                .bind(group_id)
                .fetch_all(pool)
                .await?;
        let mut durations: Vec<f64> = timed.iter().map(|(_, _, ms, _)| *ms).collect();
        durations.sort_by(|a, b| a.total_cmp(b));
        // `series` reads a status: any failing one counts the same.
        let samples: Vec<Sample> = timed
            .iter()
            .map(|(_, at, ms, failed)| (*at, *ms, (*failed == 1).then(|| "error".to_string())))
            .collect();
        timed.sort_by(|a, b| b.2.total_cmp(&a.2));
        timed.truncate(LISTED as usize);
        let count = durations.len() as i64;
        let total_ms: f64 = durations.iter().sum();

        // Summed per transaction first, so the names are looked up once per
        // transaction rather than once per run.
        let sql = format!(
            "SELECT n.transaction_name, n.op, CAST(SUM(g.cnt) AS BIGINT), SUM(g.total) AS total \
             FROM (SELECT s.transaction_id, COUNT(*) AS cnt, SUM(s.duration_ms) AS total \
                   {runs} GROUP BY s.transaction_id) g \
             JOIN transactions n ON n.id = g.transaction_id \
             GROUP BY n.transaction_name, n.op \
             ORDER BY total DESC, n.transaction_name ASC LIMIT {LISTED}"
        );
        let transactions: Vec<(String, Option<String>, i64, f64)> =
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(project_id)
                .bind(environments.as_deref())
                .bind(environments.as_deref())
                .bind(group_id)
                .fetch_all(pool)
                .await?;
        let transactions = transactions
            .into_iter()
            .map(|(transaction_name, op, count, total_ms)| QueryTransaction {
                transaction_name,
                op,
                count,
                total_ms,
            })
            .collect();

        let mut slowest = Vec::with_capacity(timed.len());
        for (id, at, ms, _) in timed {
            let (transaction_id, description): (Option<Uuid>, Option<String>) =
                sqlx::query_as(concat!(
                    "SELECT transaction_id, ",
                    crate::span_description!(),
                    " FROM spans WHERE id = $1"
                ))
                .bind(id)
                .fetch_optional(pool)
                .await?
                .unwrap_or_default();
            let transaction_name: Option<String> = match transaction_id {
                Some(t) => {
                    sqlx::query_scalar("SELECT transaction_name FROM transactions WHERE id = $1")
                        .bind(t)
                        .fetch_optional(pool)
                        .await?
                }
                None => None,
            };
            slowest.push(QueryCall {
                span_id: id,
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

    /// The list, read as an install that never analyzed its database does.
    async fn plan(pool: &DbPool, environment: Option<&str>) -> Vec<String> {
        let filter = QueriesFilter {
            environment: environment.map(str::to_string),
            period_hours: 24,
            query: None,
            sort: QuerySort::default(),
            order: Default::default(),
        };
        let sql = format!("EXPLAIN QUERY PLAN {}", list_sql(&filter));
        let rows: Vec<(i64, i64, i64, String)> = sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(1)
            .bind(filter.environments())
            .bind(filter.environments())
            .bind(None::<String>)
            .bind(None::<String>)
            .bind(20)
            .bind(0)
            .fetch_all(pool)
            .await
            .unwrap();
        rows.into_iter().map(|r| r.3).collect()
    }

    async fn migrated() -> DbPool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        crate::db::run_migrations(&pool).await.unwrap();
        pool
    }

    /// Only the window's spans, from the project's time index alone. No
    /// index of its own: one cost 4% of transaction ingest on Linux, an
    /// extra write per database span. Read through the table, 90 days of 24M
    /// spans took 43 s; from the index, 3 s.
    #[tokio::test]
    async fn the_list_reads_only_the_windows_spans_from_their_index() {
        let pool = migrated().await;
        let plan = plan(&pool, None).await;
        assert!(
            plan.iter()
                .any(|p| p.contains("USING COVERING INDEX idx_spans_project_start")),
            "{plan:?}"
        );
    }

    /// Narrowed to environments, the same index: a transaction is looked up
    /// by its id only for a span that has no environment of its own, which
    /// SQLite reads from the table only then.
    #[tokio::test]
    async fn the_environments_are_read_from_the_same_index() {
        let pool = migrated().await;
        let plan = plan(&pool, Some("production")).await;
        assert!(
            plan.iter()
                .any(|p| p.contains("USING INDEX idx_spans_project_start")),
            "{plan:?}"
        );
        assert!(
            plan.iter()
                .any(|p| p.contains("SEARCH t USING INDEX sqlite_autoindex_transactions_1 (id=?)")),
            "{plan:?}"
        );
        assert!(
            !plan
                .iter()
                .any(|p| p.starts_with("SCAN s") || p.starts_with("SCAN t")),
            "{plan:?}"
        );
    }

    /// The database spans grouped before they kept their transaction's
    /// environment are of their transaction's.
    #[tokio::test]
    async fn a_query_grouped_with_no_environment_is_of_its_transactions() {
        let pool = migrated().await;
        let now = "strftime('%Y-%m-%dT%H:%M:%S', 'now')";
        for sql in [
            "INSERT INTO projects (id, name, slug, sentry_key) VALUES (1, 'p', 'p', 'k')".into(),
            "INSERT INTO query_shapes (project_id, query_group, shape) \
             VALUES (1, 7, 'SELECT old'), (1, 8, 'SELECT new')"
                .into(),
            format!(
                "INSERT INTO transactions (id, event_id, project_id, timestamp, environment, data) \
                 VALUES ('t1', 'e1', 1, {now}, 'production', '{{}}'), \
                        ('t2', 'e2', 1, {now}, 'staging', '{{}}')"
            ),
            format!(
                "INSERT INTO spans (id, transaction_id, project_id, query_group, environment, \
                                    start_timestamp, duration_ms, data) \
                 VALUES ('old', 't1', 1, 7, NULL, {now}, 5.0, '{{}}'), \
                        ('new', 't2', 1, 8, 'staging', {now}, 5.0, '{{}}')"
            ),
        ] {
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .execute(&pool)
                .await
                .unwrap();
        }
        for (environment, shape) in [("production", "SELECT old"), ("staging", "SELECT new")] {
            let filter = QueriesFilter {
                environment: Some(environment.to_string()),
                period_hours: 24,
                query: None,
                sort: QuerySort::default(),
                order: Default::default(),
            };
            let (rows, _) = QueryService::list(&pool, 1, 1, 20, &filter).await.unwrap();
            let shapes: Vec<_> = rows.into_iter().map(|r| r.shape).collect();
            assert_eq!(shapes, [shape], "{environment}");
        }
    }
}
