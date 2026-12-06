//! The Queries tab's reads: database spans grouped by their query's shape
//! (`services::query_shape`), as Sentry's Queries module groups them.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sqlx::{QueryBuilder, Row};
use uuid::Uuid;

use crate::db::DbPool;
use crate::db::dialect::{in_list, json_list, like_pattern, since_utc};
use crate::error::AppResult;
use crate::models::{QueryCall, QueryDetailResponse, QueryStatsResponse, QueryTransaction};
use crate::services::transaction::{Sample, percentile_cont, segment_root_id, series};

/// How many endpoints and slowest calls a query's page lists.
const LISTED: i64 = 10;

/// The runs of a query streamed for one segment, as [`QueryService::detail`]
/// totals them: their trace and segment, how many, and how long they took.
type Group = (Option<String>, Option<String>, i64, f64);

/// One of a query's slowest runs as it is stored: the transaction its span
/// kept, its trace, span and segment ids, and its description.
type Stored = (
    Option<Uuid>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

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
    /// trend, the p95 and the slowest; where it runs is summed per
    /// transaction, then per name. Three reads of the window's spans and its
    /// names, and no text per run, so a query run constantly is not held in
    /// memory with its names. Every run is summed before `LISTED` cuts the
    /// endpoints, never before: an endpoint's totals are all of its runs.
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
                         THEN 1 ELSE 0 END AS failed, \
                    CASE WHEN s.transaction_id IS NULL THEN 1 ELSE 0 END AS streamed {runs}"
        );
        let mut timed: Vec<(Uuid, DateTime<Utc>, f64, i32, i32)> =
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(project_id)
                .bind(environments.as_deref())
                .bind(environments.as_deref())
                .bind(group_id)
                .fetch_all(pool)
                .await?;
        // Whether any run was streamed, so a query that never was is not read
        // again for its segments.
        let streamed = timed.iter().any(|(.., streamed)| *streamed == 1);
        let mut durations: Vec<f64> = timed.iter().map(|(_, _, ms, ..)| *ms).collect();
        durations.sort_by(|a, b| a.total_cmp(b));
        // `series` reads a status: any failing one counts the same.
        let samples: Vec<Sample> = timed
            .iter()
            .map(|(_, at, ms, failed, _)| (*at, *ms, (*failed == 1).then(|| "error".to_string())))
            .collect();
        timed.sort_by(|a, b| b.2.total_cmp(&a.2));
        timed.truncate(LISTED as usize);
        let count = durations.len() as i64;
        let total_ms: f64 = durations.iter().sum();

        // Summed per transaction first, so the names are looked up once per
        // transaction rather than once per run: in SQL for the spans that
        // kept their transaction's id, as before. A streamed span keeps none
        // (`digest::processors::span_v2`): its transaction is its segment's
        // root, whose id is a digest of its trace and segment that SQL cannot
        // make, so those are summed per segment and named by primary key here.
        //
        // No `LIMIT`: `LISTED` cuts endpoints once all their runs are summed.
        let sql = format!(
            "SELECT n.transaction_name, n.op, CAST(SUM(g.cnt) AS BIGINT), SUM(g.total) AS total \
             FROM (SELECT s.transaction_id, COUNT(*) AS cnt, SUM(s.duration_ms) AS total \
                   {runs} GROUP BY s.transaction_id) g \
             JOIN transactions n ON n.id = g.transaction_id \
             GROUP BY n.transaction_name, n.op"
        );
        let named: Vec<(String, Option<String>, i64, f64)> =
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(project_id)
                .bind(environments.as_deref())
                .bind(environments.as_deref())
                .bind(group_id)
                .fetch_all(pool)
                .await?;
        let sql = format!(
            "SELECT s.trace_id, {} AS segment, COUNT(*), SUM(s.duration_ms) \
             {runs} AND s.transaction_id IS NULL GROUP BY s.trace_id, segment",
            crate::span_segment_id!()
        );
        let groups: Vec<Group> = if streamed {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(project_id)
                .bind(environments.as_deref())
                .bind(environments.as_deref())
                .bind(group_id)
                .fetch_all(pool)
                .await?
        } else {
            Vec::new()
        };
        let roots: Vec<Option<Uuid>> = groups
            .iter()
            .map(|(trace_id, segment, ..)| {
                Some(segment_root_id(
                    project_id,
                    trace_id.as_deref()?,
                    segment.as_deref()?,
                ))
            })
            .collect();
        let mut ids: Vec<Uuid> = roots.iter().flatten().copied().collect();
        ids.sort_unstable();
        ids.dedup();
        let mut names: HashMap<Uuid, (String, Option<String>)> = HashMap::new();
        // In batches, so a window with more segments than a statement has
        // binds still names all of them.
        const NAMED_AT_ONCE: usize = 500;
        for batch in ids.chunks(NAMED_AT_ONCE) {
            let mut query = QueryBuilder::new(
                "SELECT id, transaction_name, op FROM transactions WHERE id IN (",
            );
            let mut list = query.separated(", ");
            for id in batch {
                list.push_bind(*id);
            }
            list.push_unseparated(")");
            for (id, transaction_name, op) in query
                .build_query_as::<(Uuid, String, Option<String>)>()
                .fetch_all(pool)
                .await?
            {
                names.insert(id, (transaction_name, op));
            }
        }
        // A name that several runs came in under is one row, as it was when
        // the database grouped them.
        let mut totals: HashMap<(String, Option<String>), (i64, f64)> = named
            .into_iter()
            .map(|(name, op, count, total)| ((name, op), (count, total)))
            .collect();
        for ((.., count, total), root) in groups.iter().zip(&roots) {
            let Some((transaction_name, op)) = root.and_then(|id| names.get(&id)) else {
                continue;
            };
            let sum = totals
                .entry((transaction_name.clone(), op.clone()))
                .or_default();
            sum.0 += *count;
            sum.1 += *total;
        }
        let mut transactions: Vec<QueryTransaction> = totals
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
        transactions.truncate(LISTED as usize);

        let mut slowest = Vec::with_capacity(timed.len());
        for (id, at, ms, ..) in timed {
            let (transaction_id, trace_id, span_id, segment_id, description): Stored =
                sqlx::query_as(concat!(
                    "SELECT transaction_id, trace_id, span_id, ",
                    crate::span_hex_id!("segment_id"),
                    ", ",
                    crate::span_description!(),
                    " FROM spans WHERE id = $1"
                ))
                .bind(id)
                .fetch_optional(pool)
                .await?
                .unwrap_or_default();
            // A streamed span keeps no transaction id: the transaction it
            // ran in is its segment's root, from its trace and segment.
            let root = transaction_id.or_else(|| {
                Some(segment_root_id(
                    project_id,
                    trace_id.as_deref()?,
                    segment_id.as_deref().or(span_id.as_deref())?,
                ))
            });
            // The root may not have arrived yet: until it has, the call is
            // shown on its own rather than under a transaction no id names.
            let named: Option<(Uuid, String)> = match root {
                Some(root) => {
                    sqlx::query_as("SELECT id, transaction_name FROM transactions WHERE id = $1")
                        .bind(root)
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
                transaction_id: named.as_ref().map(|(id, _)| *id).or(transaction_id),
                transaction_name: named.map(|(_, transaction_name)| transaction_name),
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

    /// The window, as every query's page is read: no environment.
    fn window() -> QueriesFilter {
        QueriesFilter {
            environment: None,
            period_hours: 24,
            query: None,
            sort: QuerySort::default(),
            order: Default::default(),
        }
    }

    /// A `Uuid` as the blob literal sqlx keeps it as on SQLite, whatever the
    /// column is declared.
    fn blob(id: Uuid) -> String {
        format!("x'{}'", hex::encode(id.as_bytes()))
    }

    /// A span streamed for a segment keeps no transaction id: it is of the
    /// transaction its segment's root was stored as, from their trace and
    /// segment (#695). Its segment is kept as text on the rows written
    /// before the columns went compact, and as its 8 bytes after.
    #[tokio::test]
    async fn a_streamed_query_is_of_its_segments_root() {
        let pool = migrated().await;
        let at = Utc::now().to_rfc3339();
        let root = "a1b2c3d4e5f60718";
        let root_id = segment_root_id(1, "trace-1", root);
        let segment = u64::from_str_radix(root, 16).unwrap() as i64;
        let first = Uuid::from_u128(0x018f_0000_0000_7000_8000_0000_0000_0001);
        let second = Uuid::from_u128(0x018f_0000_0000_7000_8000_0000_0000_0002);
        for sql in [
            "INSERT INTO projects (id, name, slug, sentry_key) VALUES (1, 'p', 'p', 'k')".into(),
            "INSERT INTO query_shapes (project_id, query_group, shape) VALUES (1, 7, 'SELECT 1')"
                .into(),
            format!(
                "INSERT INTO transactions (id, event_id, project_id, transaction_name, op, \
                                          trace_id, span_id, timestamp, data) \
                 VALUES ({}, {}, 1, 'GET /invoices', 'http.server', \
                         'trace-1', '{root}', '{at}', '{{}}')",
                blob(root_id),
                blob(root_id)
            ),
            format!(
                "INSERT INTO spans (id, transaction_id, project_id, span_id, trace_id, \
                                    segment_id_int, query_group, start_timestamp, duration_ms, \
                                    data) \
                 VALUES ({}, NULL, 1, 'b000000000000001', 'trace-1', {segment}, 7, '{at}', \
                         12.5, '{{}}')",
                blob(first)
            ),
            format!(
                "INSERT INTO spans (id, transaction_id, project_id, span_id, trace_id, \
                                    segment_id, query_group, start_timestamp, duration_ms, data) \
                 VALUES ({}, NULL, 1, 'b000000000000002', 'trace-1', '{root}', 7, '{at}', 7.5, \
                         '{{}}')",
                blob(second)
            ),
        ] {
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .execute(&pool)
                .await
                .unwrap();
        }
        let detail = QueryService::detail(&pool, 1, &group_hex(7), &window())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            detail
                .transactions
                .iter()
                .map(|t| (t.transaction_name.as_str(), t.op.as_deref(), t.count))
                .collect::<Vec<_>>(),
            [("GET /invoices", Some("http.server"), 2)]
        );
        assert_eq!(detail.transactions[0].total_ms, 20.0);
        assert_eq!(detail.slowest.len(), 2);
        for call in &detail.slowest {
            assert_eq!(call.transaction_id, Some(root_id));
            assert_eq!(call.transaction_name.as_deref(), Some("GET /invoices"));
        }
    }

    /// A span kept with its transaction's id, as one sent in the transaction
    /// is, is still of that transaction.
    #[tokio::test]
    async fn a_transactions_query_is_of_its_transaction() {
        let pool = migrated().await;
        let at = Utc::now().to_rfc3339();
        let transaction = Uuid::from_u128(0x018f_0000_0000_7000_8000_0000_0000_00aa);
        let span = Uuid::from_u128(0x018f_0000_0000_7000_8000_0000_0000_00ab);
        for sql in [
            "INSERT INTO projects (id, name, slug, sentry_key) VALUES (1, 'p', 'p', 'k')".into(),
            "INSERT INTO query_shapes (project_id, query_group, shape) VALUES (1, 8, 'SELECT 2')"
                .into(),
            format!(
                "INSERT INTO transactions (id, event_id, project_id, transaction_name, op, \
                                          trace_id, span_id, timestamp, data) \
                 VALUES ({}, {}, 1, 'POST /orders', 'http.server', \
                         'trace-2', 'c000000000000001', '{at}', '{{}}')",
                blob(transaction),
                blob(transaction)
            ),
            format!(
                "INSERT INTO spans (id, transaction_id, project_id, span_id, trace_id, \
                                    query_group, start_timestamp, duration_ms, data) \
                 VALUES ({}, {}, 1, 'c000000000000002', 'trace-2', 8, '{at}', 3.0, '{{}}')",
                blob(span),
                blob(transaction)
            ),
        ] {
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .execute(&pool)
                .await
                .unwrap();
        }
        let detail = QueryService::detail(&pool, 1, &group_hex(8), &window())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(detail.transactions.len(), 1);
        assert_eq!(detail.transactions[0].transaction_name, "POST /orders");
        assert_eq!(detail.slowest[0].transaction_id, Some(transaction));
        assert_eq!(
            detail.slowest[0].transaction_name.as_deref(),
            Some("POST /orders")
        );
    }

    /// An endpoint is the runs it is made of: the `LISTED` cut picks the
    /// endpoints, never their runs, so twelve runs under one name are twelve
    /// and the one slow run still ranks first.
    #[tokio::test]
    async fn every_run_of_an_endpoint_is_summed_before_the_listed_cut() {
        let pool = migrated().await;
        let at = Utc::now().to_rfc3339();
        let mut statements = vec![
            "INSERT INTO projects (id, name, slug, sentry_key) VALUES (1, 'p', 'p', 'k')"
                .to_string(),
            "INSERT INTO query_shapes (project_id, query_group, shape) VALUES (1, 9, 'SELECT 3')"
                .to_string(),
        ];
        let runs = std::iter::repeat_n(("GET /invoices", 1.0_f64), 12)
            .chain(std::iter::once(("POST /orders", 50.0)));
        for (index, (name, ms)) in runs.enumerate() {
            let transaction =
                Uuid::from_u128(0x018f_0000_0000_7000_8000_0000_0000_0100 + index as u128);
            let span = Uuid::from_u128(0x018f_0000_0000_7000_8000_0000_0000_0200 + index as u128);
            let trace = format!("trace-{index}");
            statements.push(format!(
                "INSERT INTO transactions (id, event_id, project_id, transaction_name, op, \
                                          trace_id, span_id, timestamp, data) \
                 VALUES ({}, {}, 1, '{name}', 'http.server', '{trace}', 'd000000000000001', \
                         '{at}', '{{}}')",
                blob(transaction),
                blob(transaction)
            ));
            statements.push(format!(
                "INSERT INTO spans (id, transaction_id, project_id, span_id, trace_id, \
                                    query_group, start_timestamp, duration_ms, data) \
                 VALUES ({}, {}, 1, 'e000000000000001', '{trace}', 9, '{at}', {ms}, '{{}}')",
                blob(span),
                blob(transaction)
            ));
        }
        for statement in statements {
            sqlx::query(sqlx::AssertSqlSafe(statement))
                .execute(&pool)
                .await
                .unwrap();
        }
        let detail = QueryService::detail(&pool, 1, &group_hex(9), &window())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(detail.count, 13);
        assert_eq!(
            detail
                .transactions
                .iter()
                .map(|t| (t.transaction_name.as_str(), t.count))
                .collect::<Vec<_>>(),
            [("POST /orders", 1), ("GET /invoices", 12)]
        );
        assert_eq!(detail.transactions[0].total_ms, 50.0);
        assert_eq!(detail.transactions[1].total_ms, 12.0);
    }
    /// An endpoint whose runs came both in a transaction and streamed is one
    /// row: the runs named in SQL and those named by their segment's root add
    /// up under the same name.
    #[tokio::test]
    async fn an_endpoint_sent_both_ways_is_one_row() {
        let pool = migrated().await;
        let at = Utc::now().to_rfc3339();
        let root = "a1b2c3d4e5f60718";
        let streamed_root = segment_root_id(1, "trace-s", root);
        let sent = Uuid::from_u128(0x018f_0000_0000_7000_8000_0000_0000_0300);
        let first = Uuid::from_u128(0x018f_0000_0000_7000_8000_0000_0000_0301);
        let second = Uuid::from_u128(0x018f_0000_0000_7000_8000_0000_0000_0302);
        for sql in [
            "INSERT INTO projects (id, name, slug, sentry_key) VALUES (1, 'p', 'p', 'k')".into(),
            "INSERT INTO query_shapes (project_id, query_group, shape) VALUES (1, 10, 'SELECT 4')"
                .into(),
            format!(
                "INSERT INTO transactions (id, event_id, project_id, transaction_name, op, \
                                          trace_id, span_id, timestamp, data) \
                 VALUES ({}, {}, 1, 'GET /invoices', 'http.server', \
                         'trace-t', 'c000000000000001', '{at}', '{{}}'), \
                        ({}, {}, 1, 'GET /invoices', 'http.server', \
                         'trace-s', '{root}', '{at}', '{{}}')",
                blob(sent),
                blob(sent),
                blob(streamed_root),
                blob(streamed_root)
            ),
            format!(
                "INSERT INTO spans (id, transaction_id, project_id, span_id, trace_id, \
                                    segment_id, query_group, start_timestamp, duration_ms, data) \
                 VALUES ({}, {}, 1, 'b000000000000001', 'trace-t', NULL, 10, '{at}', 4.0, '{{}}'), \
                        ({}, NULL, 1, 'b000000000000002', 'trace-s', '{root}', 10, '{at}', 6.0, \
                         '{{}}')",
                blob(first),
                blob(sent),
                blob(second)
            ),
        ] {
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .execute(&pool)
                .await
                .unwrap();
        }
        let detail = QueryService::detail(&pool, 1, &group_hex(10), &window())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            detail
                .transactions
                .iter()
                .map(|t| (t.transaction_name.as_str(), t.count, t.total_ms))
                .collect::<Vec<_>>(),
            [("GET /invoices", 2, 10.0)]
        );
    }
}
