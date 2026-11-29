//! The performance overview and the slow queries: the project's figures over
//! a window, where its transactions spend their time, and its database
//! statements grouped by shape.
//!
//! Everything is read from `transactions` and `spans` as they are, with no
//! table of its own:
//!
//! - **Figures and trend** come from `transactions`, as the endpoint list's
//!   do. No index of it starts with `(project_id, timestamp)`, so the window
//!   alone does not bound the read.
//! - **The time breakdown** reads the spans of a sample of the window's
//!   transactions through `idx_spans_transaction`: at most [`SAMPLED`] in
//!   all, spread over the buckets. Picking the sample reads the transactions
//!   as the figures do; only the span read is bounded. A segment's streamed
//!   spans are not tied to its transaction, so they are not read.
//! - **Slow queries** read every database span of the window, grouped by raw
//!   statement in SQL and merged by [`fingerprint`] here. SQLite is held to
//!   `idx_spans_project_start`; PostgreSQL plans the read itself. Neither
//!   that index nor `idx_spans_project_op` holds a span's duration, so the
//!   read grows with the window's database spans.

use std::collections::HashMap;

use chrono::{DateTime, Duration, Utc};
use futures_util::TryStreamExt;
use sha2::{Digest, Sha256};
use sqlx::{QueryBuilder, Row};
use uuid::Uuid;

use crate::db::dialect::{epoch, json_list, push_compare_utc, push_in_list, since_utc};
use crate::db::{Db, DbPool};
use crate::error::AppResult;
use crate::models::performance::{
    PerformanceFigures, PerformanceOverview, SlowQuery, SlowQueryDetail, SlowQueryEndpoint,
    SlowQueryPoint, SlowQuerySample, TimeBreakdown, TimeBreakdownPoint, TimeByCategory,
};
use crate::models::TransactionTimeseriesPoint;
use crate::routes::period::MAX_WINDOW_HOURS;
use crate::services::scope::bucket_hours;
use crate::services::sql_fingerprint::fingerprint;
#[cfg(not(feature = "postgres"))]
use crate::services::transaction::is_failure;
#[cfg(feature = "postgres")]
use crate::services::transaction::FAILS;
use crate::services::transaction::{percentile_cont, TransactionKind};

pub struct PerformanceService;

/// The most transactions the time breakdown reads span by span.
const SAMPLED: i64 = 2000;

/// Transactions or descriptions asked for in one `IN (...)`.
const CHUNK: usize = 500;

/// How many of a statement's slowest calls its page lists.
const SLOWEST: usize = 10;

/// What narrows a read of the overview.
#[derive(Debug, Clone, Default)]
pub struct PerformanceFilter {
    /// Any of these environments, comma-separated.
    pub environment: Option<String>,
    /// Only web requests or only background jobs.
    pub kind: Option<TransactionKind>,
    /// The window, in hours.
    pub period_hours: i64,
    /// The slow queries only: the shapes containing it, ignoring case.
    pub query: Option<String>,
    /// The slow queries only: how they are ranked.
    pub sort: SlowQuerySort,
}

impl PerformanceFilter {
    /// `AND ...` for the transactions it keeps, after their project.
    fn push_transactions(&self, qb: &mut QueryBuilder<Db>) {
        qb.push(" AND duration_ms IS NOT NULL");
        if let Some(list) = json_list(self.environment.as_deref()) {
            qb.push(" AND ");
            push_in_list(qb, "environment", list);
        }
        if let Some(kind) = self.kind {
            qb.push(" AND ").push(kind.condition());
        }
    }

    /// `AND ...` for the database spans of the window it keeps, after their
    /// project. A transaction's spans carry no environment of their own
    /// (`span_scope!`), so they are kept by their transaction's; a span
    /// streamed on its own carries one.
    fn push_spans(&self, qb: &mut QueryBuilder<Db>, project_id: i32) {
        qb.push(" AND ")
            .push(since_utc("start_timestamp", Some(self.period_hours)))
            .push(" AND ")
            .push(ops_of(&[Category::Database]))
            .push(" AND duration_ms IS NOT NULL");
        if let Some(list) = json_list(self.environment.as_deref()) {
            qb.push(" AND (");
            push_in_list(qb, "environment", list.clone());
            qb.push(
                " OR (environment IS NULL AND EXISTS (SELECT 1 FROM transactions t \
                 WHERE t.id = spans.transaction_id AND t.project_id = ",
            )
            .push_bind(project_id)
            .push(" AND ");
            push_in_list(qb, "t.environment", list);
            qb.push(")))");
        }
    }
}

/// How the slow queries are ranked.
#[derive(Debug, Default, Clone, Copy, serde::Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SlowQuerySort {
    /// Most database time in all.
    #[default]
    Impact,
    /// Most called.
    Throughput,
    /// Slowest on average.
    Mean,
    /// Slowest single call.
    Max,
}

/// The `FROM` of a read over a window's spans. SQLite has no statistics to
/// pick the window's index by itself (see `SpanFilters::from`).
#[cfg(feature = "postgres")]
const SPANS_OF_WINDOW: &str = " FROM spans";
#[cfg(not(feature = "postgres"))]
const SPANS_OF_WINDOW: &str = " FROM spans INDEXED BY idx_spans_project_start";

/// The `FROM` of a read over given transactions' spans.
#[cfg(feature = "postgres")]
const SPANS_OF_TRANSACTIONS: &str = " FROM spans";
#[cfg(not(feature = "postgres"))]
const SPANS_OF_TRANSACTIONS: &str = " FROM spans INDEXED BY idx_spans_transaction";

impl PerformanceService {
    /// The project's figures over the window and the window before it, and
    /// its calls, failures, p50 and p95 bucket by bucket.
    pub async fn overview(
        pool: &DbPool,
        project_id: i32,
        filter: &PerformanceFilter,
    ) -> AppResult<PerformanceOverview> {
        let now = Utc::now();
        let hours = filter.period_hours;
        let with_previous = 2 * hours <= MAX_WINDOW_HOURS;
        let start = now - Duration::hours(hours);
        let from = if with_previous {
            now - Duration::hours(2 * hours)
        } else {
            start
        };

        #[cfg(not(feature = "postgres"))]
        {
            let mut qb = QueryBuilder::new(
                "SELECT timestamp, duration_ms, status FROM transactions WHERE project_id = ",
            );
            qb.push_bind(project_id);
            filter.push_transactions(&mut qb);
            qb.push(" AND ");
            push_compare_utc(&mut qb, "timestamp", ">=", from);
            let rows: Vec<(DateTime<Utc>, f64, Option<String>)> =
                qb.build_query_as().fetch_all(pool).await?;
            let samples: Vec<TransactionSample> = rows
                .into_iter()
                .map(|(at, duration_ms, status)| TransactionSample {
                    at,
                    duration_ms,
                    failed: is_failure(status.as_deref()),
                })
                .collect();
            Ok(overview_of(&samples, now, hours, with_previous))
        }

        #[cfg(feature = "postgres")]
        {
            // One pass for both windows and the buckets: the windows'
            // figures grouped by `cur`, the buckets by `b`, which the
            // previous window's rows have none of.
            let buckets = Buckets::new(now, hours);
            let mut qb = QueryBuilder::new(format!(
                "SELECT GROUPING(b) AS by_window, cur, b, COUNT(*) AS cnt, {FAILS} AS fails, \
                        SUM(duration_ms) AS total, \
                        percentile_cont(0.50) WITHIN GROUP (ORDER BY duration_ms) AS p50, \
                        percentile_cont(0.95) WITHIN GROUP (ORDER BY duration_ms) AS p95 \
                 FROM (SELECT duration_ms, status, timestamp >= "
            ));
            qb.push_bind(start)
                .push(" AS cur, CASE WHEN timestamp >= ")
                .push_bind(start)
                .push(" THEN ")
                .push(buckets.sql())
                .push(" END AS b FROM transactions WHERE project_id = ")
                .push_bind(project_id);
            filter.push_transactions(&mut qb);
            qb.push(" AND ");
            push_compare_utc(&mut qb, "timestamp", ">=", from);
            qb.push(") t GROUP BY GROUPING SETS ((cur), (b))");
            let rows = qb.build().fetch_all(pool).await?;

            let mut current = PerformanceFigures::default();
            let mut previous = PerformanceFigures::default();
            let mut by_bucket: HashMap<i64, (i64, i64, f64, f64)> = HashMap::new();
            for row in &rows {
                let count: i64 = row.get("cnt");
                let failures: i64 = row.get("fails");
                let total: f64 = row.get::<Option<f64>, _>("total").unwrap_or(0.0);
                let p50: f64 = row.get::<Option<f64>, _>("p50").unwrap_or(0.0);
                let p95: f64 = row.get::<Option<f64>, _>("p95").unwrap_or(0.0);
                if row.get::<i32, _>("by_window") == 1 {
                    let figures = figures(count, failures, total, p50, p95, hours);
                    match row.get::<Option<bool>, _>("cur") {
                        Some(true) => current = figures,
                        Some(false) => previous = figures,
                        None => {}
                    }
                } else if let Some(b) = row.get::<Option<i64>, _>("b") {
                    by_bucket.insert(b, (count, failures, p50, p95));
                }
            }
            let points = buckets.points(|at, bucket| {
                let (count, failures, p50_ms, p95_ms) = by_bucket.remove(&at).unwrap_or_default();
                TransactionTimeseriesPoint {
                    bucket,
                    count,
                    failures,
                    p50_ms,
                    p95_ms,
                }
            });
            Ok(PerformanceOverview {
                current,
                previous: with_previous.then_some(previous),
                points,
            })
        }
    }

    /// Where the window's transactions spend their time, by category, over
    /// the window and bucket by bucket.
    ///
    /// Each bucket's split is measured on up to `SAMPLED / buckets` of its
    /// transactions, picked at random (by their random id), and applied to
    /// the bucket's whole time, which is exact.
    pub async fn breakdown(
        pool: &DbPool,
        project_id: i32,
        filter: &PerformanceFilter,
    ) -> AppResult<TimeBreakdown> {
        let now = Utc::now();
        let hours = filter.period_hours;
        let buckets = Buckets::new(now, hours);
        let per_bucket = SAMPLED / buckets.starts().len().max(1) as i64;

        let b = buckets.sql();
        let mut qb = QueryBuilder::new(format!(
            "SELECT id, timestamp, duration_ms, b, cnt, total FROM ( \
                 SELECT id, timestamp, duration_ms, {b} AS b, \
                        ROW_NUMBER() OVER (PARTITION BY {b} ORDER BY id) AS rn, \
                        COUNT(*) OVER (PARTITION BY {b}) AS cnt, \
                        SUM(duration_ms) OVER (PARTITION BY {b}) AS total \
                 FROM transactions WHERE project_id = "
        ));
        qb.push_bind(project_id);
        filter.push_transactions(&mut qb);
        qb.push(" AND ");
        push_compare_utc(&mut qb, "timestamp", ">=", now - Duration::hours(hours));
        qb.push(") s WHERE rn <= ").push_bind(per_bucket);
        let rows = qb.build().fetch_all(pool).await?;

        // Per bucket: its count and time, exact, and what the sample of it
        // spent per category.
        let mut samples: HashMap<i64, BucketSample> = HashMap::new();
        let mut sampled: HashMap<Uuid, (i64, DateTime<Utc>, f64)> = HashMap::new();
        for row in &rows {
            let b: i64 = row.get("b");
            let entry = samples.entry(b).or_insert_with(|| BucketSample {
                count: row.get("cnt"),
                total_ms: row.get("total"),
                ..Default::default()
            });
            let duration_ms: f64 = row.get("duration_ms");
            entry.sample_ms += duration_ms;
            sampled.insert(row.get("id"), (b, row.get("timestamp"), duration_ms));
        }

        let mut spans: HashMap<Uuid, Vec<CategorisedSpan>> = HashMap::new();
        let ids: Vec<Uuid> = sampled.keys().copied().collect();
        each_in(
            pool,
            project_id,
            &format!(
                "SELECT transaction_id, op, start_timestamp, timestamp{SPANS_OF_TRANSACTIONS}"
            ),
            Some(&format!(
                "start_timestamp IS NOT NULL AND timestamp IS NOT NULL AND {}",
                ops_of(&Category::ORDER)
            )),
            "transaction_id",
            &ids,
            |row| {
                let op: Option<String> = row.get("op");
                if let Some(category) = op.as_deref().and_then(Category::of) {
                    spans.entry(row.get("transaction_id")).or_default().push((
                        category,
                        row.get("start_timestamp"),
                        row.get("timestamp"),
                    ));
                }
            },
        )
        .await?;

        for (id, (b, end, duration_ms)) in &sampled {
            let begin = *end - Duration::microseconds((duration_ms * 1000.0).round() as i64);
            let ms =
                |at: &DateTime<Utc>| (*at - begin).num_microseconds().unwrap_or(0) as f64 / 1000.0;
            let offsets: Vec<(Category, f64, f64)> = spans
                .get(id)
                .map(|spans| {
                    spans
                        .iter()
                        .map(|(category, start, stop)| (*category, ms(start), ms(stop)))
                        .collect()
                })
                .unwrap_or_default();
            let time = attribute(*duration_ms, &offsets);
            if let Some(entry) = samples.get_mut(b) {
                entry.sample.add(&time);
            }
        }

        let mut window = TimeByCategory::default();
        let mut count = 0;
        let points = buckets.points(|at, bucket| {
            let (bucket_count, time) = samples
                .get(&at)
                .map_or((0, TimeByCategory::default()), |b| (b.count, b.scaled()));
            count += bucket_count;
            window.add(&time);
            TimeBreakdownPoint {
                bucket,
                count: bucket_count,
                time,
            }
        });

        Ok(TimeBreakdown {
            count,
            sampled: sampled.len() as i64,
            time: window,
            points,
        })
    }

    /// The window's database statements by shape, ranked by the filter's
    /// `sort`, the ones whose shape contains its `query` only; and how many
    /// shapes that is.
    pub async fn queries(
        pool: &DbPool,
        project_id: i32,
        filter: &PerformanceFilter,
        page: i64,
        per_page: i64,
    ) -> AppResult<(Vec<SlowQuery>, i64)> {
        let shapes = Self::shapes(pool, project_id, filter).await?;
        let mut all = shapes.ranked(filter.sort, window_minutes(filter.period_hours));
        let search = filter.query.as_deref().map(str::trim);
        if let Some(search) = search.filter(|s| !s.is_empty()) {
            let search = search.to_lowercase();
            all.retain(|q| q.query.to_lowercase().contains(&search));
        }
        let total = all.len() as i64;
        let offset = crate::pagination::offset(page, per_page) as usize;
        let page = all
            .into_iter()
            .skip(offset)
            .take(per_page as usize)
            .collect();
        Ok((page, total))
    }

    /// Every database span of the window, grouped by raw statement in SQL
    /// and by shape here.
    async fn shapes(
        pool: &DbPool,
        project_id: i32,
        filter: &PerformanceFilter,
    ) -> AppResult<Shapes> {
        let mut qb = QueryBuilder::new(
            "SELECT description_id, description, op, COUNT(*) AS calls, \
                    SUM(duration_ms) AS total, MAX(duration_ms) AS slowest",
        );
        qb.push(SPANS_OF_WINDOW)
            .push(" WHERE project_id = ")
            .push_bind(project_id);
        filter.push_spans(&mut qb, project_id);
        qb.push(" GROUP BY description_id, description, op");

        let mut shapes = Shapes::default();
        // A stored description's text is read once its id is known.
        let mut stored: HashMap<i64, Vec<RawGroup>> = HashMap::new();
        let mut rows = qb.build().fetch(pool);
        while let Some(row) = rows.try_next().await? {
            let group = RawGroup {
                op: row.get::<Option<String>, _>("op").unwrap_or_default(),
                calls: row.get("calls"),
                total_ms: row.get::<Option<f64>, _>("total").unwrap_or(0.0),
                max_ms: row.get::<Option<f64>, _>("slowest").unwrap_or(0.0),
            };
            shapes.database_ms += group.total_ms;
            match (
                row.get::<Option<String>, _>("description"),
                row.get::<Option<i64>, _>("description_id"),
            ) {
                (Some(text), _) => shapes.add(&fingerprint(&text), &group),
                (None, Some(id)) => stored.entry(id).or_default().push(group),
                (None, None) => {}
            }
        }
        drop(rows);

        let ids: Vec<i64> = stored.keys().copied().collect();
        each_in(
            pool,
            project_id,
            "SELECT id, text FROM span_descriptions",
            None,
            "id",
            &ids,
            |row| {
                let shape = fingerprint(&row.get::<String, _>("text"));
                for group in stored.remove(&row.get("id")).unwrap_or_default() {
                    shapes.add(&shape, &group);
                }
            },
        )
        .await?;
        Ok(shapes)
    }

    /// One statement shape over the window, by its [`query_id`]; `None` when
    /// no call of it ran there.
    pub async fn query(
        pool: &DbPool,
        project_id: i32,
        id: &str,
        filter: &PerformanceFilter,
    ) -> AppResult<Option<SlowQueryDetail>> {
        let buckets = Buckets::new(Utc::now(), filter.period_hours);

        // The stored descriptions of this shape, out of the project's
        // `MAX_PER_PROJECT` at most.
        let mut shape: Option<String> = None;
        let mut of_shape = |text: &str| {
            let fingerprint = fingerprint(text);
            let matches = !fingerprint.is_empty() && query_id(&fingerprint) == id;
            if matches && shape.is_none() {
                shape = Some(fingerprint);
            }
            matches
        };
        let mut stored: HashMap<i64, String> = HashMap::new();
        {
            let mut rows =
                sqlx::query("SELECT id, text FROM span_descriptions WHERE project_id = $1")
                    .bind(project_id)
                    .fetch(pool);
            while let Some(row) = rows.try_next().await? {
                let text: String = row.get("text");
                if of_shape(&text) {
                    stored.insert(row.get("id"), text);
                }
            }
        }

        let mut qb = QueryBuilder::new(
            "SELECT id, transaction_id, description_id, description, op, \
                    start_timestamp, duration_ms",
        );
        qb.push(SPANS_OF_WINDOW)
            .push(" WHERE project_id = ")
            .push_bind(project_id);
        filter.push_spans(&mut qb, project_id);

        let mut calls = QueryCalls::default();
        let mut rows = qb.build().fetch(pool);
        while let Some(row) = rows.try_next().await? {
            let duration_ms: f64 = row.get("duration_ms");
            calls.database_ms += duration_ms;
            let text: Option<String> = row.get("description");
            let matches = match (&text, row.get::<Option<i64>, _>("description_id")) {
                (Some(text), _) => of_shape(text),
                (None, Some(stored_id)) => stored.contains_key(&stored_id),
                (None, None) => false,
            };
            if !matches {
                continue;
            }
            calls.add(QueryCall {
                span_id: row.get("id"),
                transaction_id: row.get("transaction_id"),
                op: row.get::<Option<String>, _>("op").unwrap_or_default(),
                text,
                description_id: row.get("description_id"),
                start: row.get("start_timestamp"),
                duration_ms,
            });
        }
        drop(rows);
        let Some(shape) = shape.filter(|_| !calls.durations.is_empty()) else {
            return Ok(None);
        };

        // The endpoints and jobs they ran in, by the transactions' names.
        let transaction_ids: Vec<Uuid> = calls.by_transaction.keys().copied().collect();
        let mut names: HashMap<Uuid, (String, Option<String>)> = HashMap::new();
        each_in(
            pool,
            project_id,
            "SELECT id, transaction_name, op FROM transactions",
            None,
            "id",
            &transaction_ids,
            |row| {
                names.insert(row.get("id"), (row.get("transaction_name"), row.get("op")));
            },
        )
        .await?;

        // The slowest call's statement, as it ran.
        let sample = match (&calls.slowest_text, calls.slowest_description_id) {
            (Some(text), _) => text.clone(),
            (None, Some(stored_id)) => stored.remove(&stored_id).unwrap_or_default(),
            (None, None) => String::new(),
        };

        Ok(Some(calls.detail(shape, sample, &names, &buckets)))
    }
}

/// Each row of `select` in the project, where `condition` holds, whose
/// `column` is one of `ids`, asked for [`CHUNK`] of them at a time. `select`
/// reads up to its `WHERE`.
async fn each_in<T>(
    pool: &DbPool,
    project_id: i32,
    select: &str,
    condition: Option<&str>,
    column: &str,
    ids: &[T],
    mut each: impl FnMut(<Db as sqlx::Database>::Row),
) -> AppResult<()>
where
    T: Copy + Send + sqlx::Type<Db> + for<'q> sqlx::Encode<'q, Db> + 'static,
{
    for chunk in ids.chunks(CHUNK) {
        let mut qb = QueryBuilder::new(select);
        qb.push(" WHERE project_id = ").push_bind(project_id);
        if let Some(condition) = condition {
            qb.push(" AND ").push(condition);
        }
        qb.push(" AND ").push(column).push(" IN (");
        let mut list = qb.separated(", ");
        for id in chunk {
            list.push_bind(*id);
        }
        qb.push(")");
        let mut rows = qb.build().fetch(pool);
        while let Some(row) = rows.try_next().await? {
            each(row);
        }
    }
    Ok(())
}

/// The id a statement shape is addressed by: 16 hex digits of its SHA-256.
/// A shape can be kilobytes long; its id fits a URL.
pub fn query_id(shape: &str) -> String {
    hex::encode(&Sha256::digest(shape.as_bytes())[..8])
}

/// A span of a category, from its start to its end.
type CategorisedSpan = (Category, DateTime<Utc>, DateTime<Utc>);

/// What a span's time counts as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Category {
    Database,
    Http,
    Cache,
    View,
}

impl Category {
    /// In the order they win time from each other: what runs inside a
    /// template or a cache read (a query, a request) is counted as that, not
    /// as rendering or caching.
    const ORDER: [Category; 4] = [Self::Database, Self::Http, Self::Cache, Self::View];

    /// How each category's ops start: `db.sql.active_record`, `db.query`,
    /// `db.redis`... and `db` alone are the database's.
    const PREFIXES: [(Category, &str); 4] = [
        (Self::Database, "db."),
        (Self::Http, "http.client"),
        (Self::Cache, "cache."),
        (Self::View, "template."),
    ];

    /// The category of a span's op, if it has one. `view.*` is not
    /// rendering: Rails names its whole controller action
    /// `view.process_action.action_controller`, and Django a view function
    /// `view.render`; their own time is the application's.
    pub fn of(op: &str) -> Option<Self> {
        if op == "db" {
            return Some(Self::Database);
        }
        Self::PREFIXES
            .iter()
            .find(|(_, prefix)| op.starts_with(prefix))
            .map(|(category, _)| *category)
    }
}

/// The spans of `categories`, as a condition on `op`: [`Category::of`] in SQL.
fn ops_of(categories: &[Category]) -> String {
    let mut ops: Vec<String> = Category::PREFIXES
        .iter()
        .filter(|(category, _)| categories.contains(category))
        .map(|(_, prefix)| format!("op LIKE '{prefix}%'"))
        .collect();
    if categories.contains(&Category::Database) {
        ops.push("op = 'db'".to_string());
    }
    format!("({})", ops.join(" OR "))
}

/// How a transaction of `duration_ms` spent it, from its categorised spans
/// as (category, start, end) in milliseconds from its start.
///
/// By time, not by parent: SDKs do not nest spans the way the code runs
/// (sentry-ruby puts a template and the queries it runs side by side under
/// the controller action). Each instant goes to the first category of
/// [`Category::ORDER`] with a span running then, and the instants with none
/// to `other`, so the parts add up to the duration. Spans are cut to the
/// transaction, and overlapping spans of one category count once.
pub fn attribute(duration_ms: f64, spans: &[(Category, f64, f64)]) -> TimeByCategory {
    let duration_ms = duration_ms.max(0.0);
    let mut covered: Vec<(f64, f64)> = Vec::new();
    let mut time = TimeByCategory::default();
    for category in Category::ORDER {
        let own = union(
            spans
                .iter()
                .filter(|(c, ..)| *c == category)
                .map(|(_, start, end)| (start.max(0.0), end.min(duration_ms)))
                .filter(|(start, end)| end > start)
                .collect(),
        );
        let exclusive = length_outside(&own, &covered);
        match category {
            Category::Database => time.database_ms = exclusive,
            Category::Http => time.http_ms = exclusive,
            Category::Cache => time.cache_ms = exclusive,
            Category::View => time.view_ms = exclusive,
        }
        covered.extend(own);
        covered = union(covered);
    }
    let spent: f64 = covered.iter().map(|(s, e)| e - s).sum();
    time.other_ms = (duration_ms - spent).max(0.0);
    time
}

/// Intervals merged where they overlap, in order.
fn union(mut intervals: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f64, f64)> = Vec::with_capacity(intervals.len());
    for (start, end) in intervals {
        match out.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => out.push((start, end)),
        }
    }
    out
}

/// How much of `intervals` lies outside `covered`, both merged and in order.
fn length_outside(intervals: &[(f64, f64)], covered: &[(f64, f64)]) -> f64 {
    let mut total = 0.0;
    for &(start, end) in intervals {
        let mut at = start;
        for &(c_start, c_end) in covered {
            if c_end <= at || c_start >= end {
                continue;
            }
            if c_start > at {
                total += c_start - at;
            }
            at = at.max(c_end);
            if at >= end {
                break;
            }
        }
        if at < end {
            total += end - at;
        }
    }
    total
}

impl TimeByCategory {
    fn add(&mut self, other: &TimeByCategory) {
        self.database_ms += other.database_ms;
        self.http_ms += other.http_ms;
        self.cache_ms += other.cache_ms;
        self.view_ms += other.view_ms;
        self.other_ms += other.other_ms;
    }
}

/// One bucket of the breakdown: its count and time, and its sample's split.
#[derive(Debug, Default)]
struct BucketSample {
    count: i64,
    total_ms: f64,
    /// The sampled transactions' duration added up.
    sample_ms: f64,
    sample: TimeByCategory,
}

impl BucketSample {
    /// The bucket's time split as its sample's is.
    fn scaled(&self) -> TimeByCategory {
        if self.sample_ms <= 0.0 {
            return TimeByCategory {
                other_ms: self.total_ms,
                ..Default::default()
            };
        }
        let scale = self.total_ms / self.sample_ms;
        let mut time = TimeByCategory {
            database_ms: self.sample.database_ms * scale,
            http_ms: self.sample.http_ms * scale,
            cache_ms: self.sample.cache_ms * scale,
            view_ms: self.sample.view_ms * scale,
            other_ms: 0.0,
        };
        time.other_ms =
            (self.total_ms - time.database_ms - time.http_ms - time.cache_ms - time.view_ms)
                .max(0.0);
        time
    }
}

/// The calls of one raw statement, as SQL grouped them.
#[derive(Debug, Clone)]
pub struct RawGroup {
    pub op: String,
    pub calls: i64,
    pub total_ms: f64,
    pub max_ms: f64,
}

/// Raw statements merged by shape, and the time every database call took.
#[derive(Debug, Default)]
pub struct Shapes {
    /// Every database span's time in the window, described or not.
    pub database_ms: f64,
    shapes: HashMap<String, Shape>,
}

#[derive(Debug, Default)]
struct Shape {
    calls: i64,
    total_ms: f64,
    max_ms: f64,
    ops: HashMap<String, i64>,
}

impl Shapes {
    /// Counts `group`'s calls under `shape`. The caller adds its time to
    /// [`Self::database_ms`], which also holds the calls of no shape.
    pub fn add(&mut self, shape: &str, group: &RawGroup) {
        if shape.is_empty() {
            return;
        }
        let entry = self.shapes.entry(shape.to_string()).or_default();
        entry.calls += group.calls;
        entry.total_ms += group.total_ms;
        entry.max_ms = entry.max_ms.max(group.max_ms);
        *entry.ops.entry(group.op.clone()).or_default() += group.calls;
    }

    /// Every shape, ranked by `sort`, then by shape.
    pub fn ranked(&self, sort: SlowQuerySort, window_minutes: f64) -> Vec<SlowQuery> {
        let mut out: Vec<SlowQuery> = self
            .shapes
            .iter()
            .map(|(query, shape)| SlowQuery {
                id: query_id(query),
                query: query.clone(),
                op: most_frequent(&shape.ops),
                calls: shape.calls,
                per_minute: shape.calls as f64 / window_minutes,
                total_ms: shape.total_ms,
                mean_ms: shape.total_ms / shape.calls.max(1) as f64,
                max_ms: shape.max_ms,
                impact: share(shape.total_ms, self.database_ms),
            })
            .collect();
        let key = |q: &SlowQuery| match sort {
            SlowQuerySort::Impact => q.total_ms,
            SlowQuerySort::Throughput => q.calls as f64,
            SlowQuerySort::Mean => q.mean_ms,
            SlowQuerySort::Max => q.max_ms,
        };
        out.sort_by(|a, b| {
            key(b)
                .total_cmp(&key(a))
                .then_with(|| a.query.cmp(&b.query))
        });
        out
    }
}

/// The op seen most, the first by name on a tie.
fn most_frequent(ops: &HashMap<String, i64>) -> String {
    ops.iter()
        .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
        .map(|(op, _)| op.clone())
        .unwrap_or_default()
}

fn share(part: f64, whole: f64) -> f64 {
    if whole > 0.0 {
        part / whole
    } else {
        0.0
    }
}

/// One call of the statement a query's page is about.
struct QueryCall {
    span_id: Uuid,
    transaction_id: Option<Uuid>,
    op: String,
    text: Option<String>,
    description_id: Option<i64>,
    start: DateTime<Utc>,
    duration_ms: f64,
}

/// The calls of one statement shape, as a query's page reads them.
#[derive(Default)]
struct QueryCalls {
    /// Every database call's time in the window, the denominator of impact.
    database_ms: f64,
    durations: Vec<f64>,
    ops: HashMap<String, i64>,
    /// (calls, time) per transaction; spans streamed on their own have none.
    by_transaction: HashMap<Uuid, (i64, f64)>,
    slowest: Vec<SlowQuerySample>,
    slowest_text: Option<String>,
    slowest_description_id: Option<i64>,
    slowest_ms: Option<f64>,
    starts: Vec<i64>,
}

impl QueryCalls {
    fn add(&mut self, call: QueryCall) {
        self.durations.push(call.duration_ms);
        *self.ops.entry(call.op).or_default() += 1;
        self.starts.push(call.start.timestamp());
        if let Some(id) = call.transaction_id {
            let entry = self.by_transaction.entry(id).or_default();
            entry.0 += 1;
            entry.1 += call.duration_ms;
        }
        if self.slowest_ms.is_none_or(|ms| call.duration_ms > ms) {
            self.slowest_ms = Some(call.duration_ms);
            self.slowest_text = call.text;
            self.slowest_description_id = call.description_id;
        }
        self.slowest.push(SlowQuerySample {
            span_id: call.span_id,
            transaction_id: call.transaction_id,
            transaction_name: None,
            duration_ms: call.duration_ms,
            start_timestamp: call.start,
        });
        if self.slowest.len() > SLOWEST * 4 {
            self.keep_slowest();
        }
    }

    fn keep_slowest(&mut self) {
        self.slowest.sort_by(|a, b| {
            b.duration_ms
                .total_cmp(&a.duration_ms)
                .then_with(|| b.start_timestamp.cmp(&a.start_timestamp))
        });
        self.slowest.truncate(SLOWEST);
    }

    fn detail(
        mut self,
        shape: String,
        sample: String,
        names: &HashMap<Uuid, (String, Option<String>)>,
        buckets: &Buckets,
    ) -> SlowQueryDetail {
        let calls = self.durations.len() as i64;
        let total_ms = sum(&self.durations);
        let mut sorted = self.durations.clone();
        sorted.sort_by(f64::total_cmp);

        let mut by_bucket: HashMap<i64, Vec<f64>> = HashMap::new();
        for (at, duration) in self.starts.iter().zip(&self.durations) {
            by_bucket
                .entry(buckets.of(*at))
                .or_default()
                .push(*duration);
        }
        let points = buckets.points(|at, bucket| {
            let mut durations = by_bucket.remove(&at).unwrap_or_default();
            durations.sort_by(f64::total_cmp);
            let calls = durations.len() as i64;
            SlowQueryPoint {
                bucket,
                calls,
                mean_ms: sum(&durations) / calls.max(1) as f64,
                p95_ms: percentile_cont(&durations, 0.95),
            }
        });

        let mut endpoints: HashMap<(String, Option<String>), SlowQueryEndpoint> = HashMap::new();
        for (id, (calls, time)) in &self.by_transaction {
            let Some((name, op)) = names.get(id) else {
                continue;
            };
            let entry = endpoints
                .entry((name.clone(), op.clone()))
                .or_insert_with(|| SlowQueryEndpoint {
                    transaction_name: name.clone(),
                    op: op.clone(),
                    calls: 0,
                    transactions: 0,
                    total_ms: 0.0,
                    share: 0.0,
                });
            entry.calls += calls;
            entry.transactions += 1;
            entry.total_ms += time;
        }
        let mut endpoints: Vec<SlowQueryEndpoint> = endpoints
            .into_values()
            .map(|mut e| {
                e.share = share(e.total_ms, total_ms);
                e
            })
            .collect();
        endpoints.sort_by(|a, b| {
            b.total_ms
                .total_cmp(&a.total_ms)
                .then_with(|| a.transaction_name.cmp(&b.transaction_name))
        });

        self.keep_slowest();
        for sample in &mut self.slowest {
            sample.transaction_name = sample
                .transaction_id
                .and_then(|id| names.get(&id))
                .map(|(name, _)| name.clone());
        }

        SlowQueryDetail {
            summary: SlowQuery {
                id: query_id(&shape),
                query: shape,
                op: most_frequent(&self.ops),
                calls,
                per_minute: calls as f64 / window_minutes(buckets.hours),
                total_ms,
                mean_ms: total_ms / calls.max(1) as f64,
                max_ms: sorted.last().copied().unwrap_or(0.0),
                impact: share(total_ms, self.database_ms),
            },
            p50_ms: percentile_cont(&sorted, 0.50),
            p95_ms: percentile_cont(&sorted, 0.95),
            sample,
            points,
            endpoints,
            samples: self.slowest,
        }
    }
}

/// A transaction as the overview reads it.
#[derive(Debug, Clone, Copy)]
pub struct TransactionSample {
    pub at: DateTime<Utc>,
    pub duration_ms: f64,
    pub failed: bool,
}

/// The overview of `samples`: those from the last `hours` before `now` are
/// the window, and with `with_previous` the ones of the `hours` before it
/// are the previous window.
pub fn overview_of(
    samples: &[TransactionSample],
    now: DateTime<Utc>,
    hours: i64,
    with_previous: bool,
) -> PerformanceOverview {
    let start = now - Duration::hours(hours);
    let buckets = Buckets::new(now, hours);
    let mut by_bucket: HashMap<i64, (Vec<f64>, i64)> = HashMap::new();
    let (mut current, mut previous) = (Vec::new(), Vec::new());
    let (mut current_failed, mut previous_failed) = (0, 0);
    for sample in samples {
        if sample.at >= start {
            current.push(sample.duration_ms);
            current_failed += i64::from(sample.failed);
            let (durations, failures) = by_bucket
                .entry(buckets.of(sample.at.timestamp()))
                .or_default();
            durations.push(sample.duration_ms);
            *failures += i64::from(sample.failed);
        } else {
            previous.push(sample.duration_ms);
            previous_failed += i64::from(sample.failed);
        }
    }
    let of = |mut durations: Vec<f64>, failures: i64| {
        durations.sort_by(f64::total_cmp);
        let total = sum(&durations);
        figures(
            durations.len() as i64,
            failures,
            total,
            percentile_cont(&durations, 0.50),
            percentile_cont(&durations, 0.95),
            hours,
        )
    };
    PerformanceOverview {
        current: of(current, current_failed),
        previous: with_previous.then(|| of(previous, previous_failed)),
        points: buckets.points(|at, bucket| {
            let (mut durations, failures) = by_bucket.remove(&at).unwrap_or_default();
            durations.sort_by(f64::total_cmp);
            TransactionTimeseriesPoint {
                bucket,
                count: durations.len() as i64,
                failures,
                p50_ms: percentile_cont(&durations, 0.50),
                p95_ms: percentile_cont(&durations, 0.95),
            }
        }),
    }
}

fn figures(
    count: i64,
    failures: i64,
    total_ms: f64,
    p50_ms: f64,
    p95_ms: f64,
    hours: i64,
) -> PerformanceFigures {
    PerformanceFigures {
        count,
        failures,
        per_minute: count as f64 / window_minutes(hours),
        p50_ms,
        p95_ms,
        avg_ms: total_ms / count.max(1) as f64,
        total_ms,
    }
}

/// The buckets of a window of `hours` up to `now`, cut as the endpoint
/// page's trend cuts them (`group_timeseries`): aligned to their length,
/// the empty ones included, and a clock running ahead counted in the
/// current one.
struct Buckets {
    /// `now`, in epoch seconds.
    now: i64,
    hours: i64,
    /// A bucket's length, in seconds.
    secs: i64,
}

impl Buckets {
    fn new(now: DateTime<Utc>, hours: i64) -> Self {
        Self {
            now: now.timestamp(),
            hours,
            secs: bucket_hours(hours) * 3600,
        }
    }

    /// Where each bucket starts, oldest first, in epoch seconds.
    fn starts(&self) -> Vec<i64> {
        let mut at = self.of(self.now - self.hours * 3600);
        let mut out = Vec::new();
        while at <= self.now {
            out.push(at);
            at += self.secs;
        }
        out
    }

    /// The start of the bucket a time, in epoch seconds, counts in.
    fn of(&self, at: i64) -> i64 {
        at.min(self.now).div_euclid(self.secs) * self.secs
    }

    /// [`Self::of`] a transaction's `timestamp`, as SQL.
    fn sql(&self) -> String {
        #[cfg(feature = "postgres")]
        let least = "LEAST";
        #[cfg(not(feature = "postgres"))]
        let least = "MIN";
        let secs = self.secs;
        format!(
            "({least}({}, {}) / {secs} * {secs})",
            epoch("timestamp"),
            self.now
        )
    }

    /// One point per bucket, from its start in epoch seconds and as a time.
    fn points<T>(&self, mut point: impl FnMut(i64, DateTime<Utc>) -> T) -> Vec<T> {
        self.starts()
            .into_iter()
            .map(|at| point(at, DateTime::from_timestamp(at, 0).unwrap_or_default()))
            .collect()
    }
}

/// Added up from `0.0`: an empty `Iterator::sum` of floats is `-0.0`.
fn sum(values: &[f64]) -> f64 {
    values.iter().fold(0.0, |total, value| total + value)
}

fn window_minutes(hours: i64) -> f64 {
    (hours.max(1) * 60) as f64
}
