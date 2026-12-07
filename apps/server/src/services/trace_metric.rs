//! Reads over `trace_metrics`: the metrics a project sends, one metric's
//! aggregate over time, its samples and its attribute keys. Aggregations
//! are Sentry's (Explore → Metrics), computed at read time from the stored
//! samples, as Sentry's EAP does.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use sqlx::{QueryBuilder, Row};

use crate::db::dialect::{bucket, epoch, push_compare_utc};
use crate::db::{Db, DbPool};
use crate::error::{AppError, AppResult, FieldErrorCode};
use crate::models::trace_metric::{
    MetricAggregate, MetricAggregateRow, MetricAggregates, MetricPoint, MetricSample,
    MetricSampleSort, MetricSeries, MetricSummary, MetricTimeseries, MetricTrend, MetricType,
    MetricsOverview, MetricsVolumePoint, MetricsWindow,
};

pub struct TraceMetricService;

/// The SQL that folds samples into `aggregate`, every percentile aside.
/// Each sample counts as its `weight`, the samples it stands for, as Sentry
/// extrapolates sampled metrics; min and max are what was seen. A counter's
/// rate is of its sum; a gauge's or distribution's, of how many samples it
/// got (Sentry's `per_second(value)`).
fn fold(aggregate: MetricAggregate, metric_type: MetricType) -> &'static str {
    use MetricAggregate::*;
    let rate_of_sum = metric_type == MetricType::Counter;
    match aggregate {
        Sum => "SUM(value * weight)",
        Min => "MIN(value)",
        Max => "MAX(value)",
        Avg => "SUM(value * weight) / SUM(weight)",
        Count => "SUM(weight)",
        PerSecond | PerMinute if rate_of_sum => "SUM(value * weight)",
        PerSecond | PerMinute => "SUM(weight)",
        P50 | P75 | P90 | P95 | P99 => unreachable!("percentiles have their own pass"),
    }
}

/// Bucket width for a window: minutes for the last hour, five for the last
/// six, so a spike within them can be seen; hours past that, as the other
/// project charts.
fn interval_seconds(period_hours: i64) -> i64 {
    match period_hours {
        ..=1 => 60,
        2..=6 => 300,
        _ => crate::services::log::volume_bucket_hours(period_hours) * 3600,
    }
}

/// A bucket's start, in epoch seconds, and its group.
type Bucket = (i64, Option<String>);

/// The series a grouped query keeps: Sentry's top five, which is also the
/// colours a chart has. Several aggregates share them, one group at least.
const TOP_SERIES: usize = 5;

/// The groups an aggregates table keeps.
const TOP_ROWS: usize = 50;

/// A bucket width no timestamp reaches: every sample falls in bucket 0, so
/// the bucketed passes fold the whole window.
const WHOLE_WINDOW: i64 = 1 << 40;

/// What a rate divides by over `seconds`: the window's seconds or minutes.
fn per(aggregate: MetricAggregate, seconds: i64) -> f64 {
    match aggregate {
        MetricAggregate::PerSecond => seconds as f64,
        MetricAggregate::PerMinute => seconds as f64 / 60.0,
        _ => 1.0,
    }
}

/// Sums, counts and rates of nothing are 0; anything else is no value.
fn empty(aggregate: MetricAggregate) -> Option<f64> {
    use MetricAggregate::*;
    matches!(aggregate, Sum | Count | PerSecond | PerMinute).then_some(0.0)
}

/// The rows the attribute keys are read from: the newest ones.
const ATTRIBUTE_SAMPLE: i64 = 1000;

/// What narrows the samples a read covers.
#[derive(Debug, Clone)]
pub struct MetricFilters {
    /// The window, in hours back from now.
    pub period_hours: i64,
    pub environment: Option<String>,
    /// `key:value` pairs the attributes must all hold.
    pub attributes: Vec<(String, String)>,
    /// A window of its own, `[start, end)`, instead of the last
    /// `period_hours`: a monitor reads the minutes up to its run.
    pub between: Option<(DateTime<Utc>, DateTime<Utc>)>,
}

/// One metric: its name, type and unit, as Sentry identifies one.
#[derive(Debug, Clone)]
pub struct MetricKey {
    pub name: String,
    pub metric_type: MetricType,
    /// `none` for the samples sent without a unit; absent for any unit.
    pub unit: Option<String>,
}

/// Parses a search of `key:value` pairs, space separated, a value quoted
/// when it holds a space (`route:"/api/users"`). All of them must hold.
pub fn parse_query(query: Option<&str>) -> AppResult<Vec<(String, String)>> {
    let invalid = |message: String| {
        AppError::Validation(message).with_field("query", FieldErrorCode::Invalid)
    };
    let mut pairs = Vec::new();
    let mut rest = query.unwrap_or("").trim_start();
    while !rest.is_empty() {
        let (key, after) = rest
            .split_once(':')
            .filter(|(key, _)| !key.is_empty() && !key.contains(char::is_whitespace))
            .ok_or_else(|| invalid(format!("`{rest}` is not a key:value filter")))?;
        // A key is a JSON path member on SQLite, where a quote cannot be
        // escaped.
        if key.contains('"') {
            return Err(invalid(format!("`{key}` is not an attribute name")));
        }
        let (value, after) = match after.strip_prefix('"') {
            Some(quoted) => quoted
                .split_once('"')
                .ok_or_else(|| invalid(format!("`{key}` has an unclosed quote")))?,
            None => after.split_once(char::is_whitespace).unwrap_or((after, "")),
        };
        pairs.push((key.to_string(), value.to_string()));
        rest = after.trim_start();
    }
    Ok(pairs)
}

/// An attribute's value as text, `key` bound: a string as itself, any other
/// JSON value as its JSON text (`200`, `true`), and NULL when absent.
fn push_attribute(qb: &mut QueryBuilder<Db>, key: &str) {
    #[cfg(feature = "postgres")]
    {
        qb.push("(attributes -> ");
        qb.push_bind(key.to_string());
        qb.push("::text ->> 'value')");
    }
    #[cfg(not(feature = "postgres"))]
    {
        let path = format!("$.\"{key}\".value");
        qb.push("(CASE json_type(attributes, ");
        qb.push_bind(path.clone());
        qb.push(") WHEN 'text' THEN json_extract(attributes, ");
        qb.push_bind(path.clone());
        qb.push(") ELSE attributes -> ");
        qb.push_bind(path);
        qb.push(" END)");
    }
}

/// `FROM trace_metrics WHERE ...` for `project_id`, the metric (when one is
/// named) and `filters`.
fn push_from(
    qb: &mut QueryBuilder<Db>,
    project_id: i32,
    metric: Option<&MetricKey>,
    filters: &MetricFilters,
) {
    qb.push(" FROM trace_metrics WHERE project_id = ");
    qb.push_bind(project_id);
    if let Some(metric) = metric {
        qb.push(" AND name = ");
        qb.push_bind(metric.name.clone());
        qb.push(" AND metric_type = ");
        qb.push_bind(metric.metric_type.as_str());
        match metric.unit.as_deref() {
            None => {}
            Some("none") => {
                qb.push(" AND unit IS NULL");
            }
            Some(unit) => {
                qb.push(" AND unit = ");
                qb.push_bind(unit.to_owned());
            }
        }
    }
    qb.push(" AND ");
    match filters.between {
        Some((start, end)) => {
            push_compare_utc(qb, "timestamp", ">=", start);
            qb.push(" AND ");
            push_compare_utc(qb, "timestamp", "<", end);
        }
        None => {
            let start = Utc::now() - chrono::Duration::hours(filters.period_hours);
            push_compare_utc(qb, "timestamp", ">=", start);
        }
    }
    if let Some(environment) = &filters.environment {
        qb.push(" AND environment = ");
        qb.push_bind(environment.clone());
    }
    for (key, value) in &filters.attributes {
        qb.push(" AND ");
        push_attribute(qb, key);
        qb.push(" = ");
        qb.push_bind(value.clone());
    }
}

/// `CAST(.. AS <float>)`, so every aggregate reads back as an `f64`.
#[cfg(feature = "postgres")]
const FLOAT: &str = "DOUBLE PRECISION";
#[cfg(not(feature = "postgres"))]
const FLOAT: &str = "REAL";

/// `expr` rounded down to an integer, as SQL.
fn floor(expr: &str) -> String {
    #[cfg(feature = "postgres")]
    return format!("FLOOR({expr})");
    #[cfg(not(feature = "postgres"))]
    return format!("CAST({expr} AS INTEGER)");
}

impl TraceMetricService {
    /// The metrics a project sent in the window, by name then type.
    pub async fn list(
        pool: &DbPool,
        project_id: i32,
        filters: &MetricFilters,
    ) -> AppResult<Vec<MetricSummary>> {
        let mut qb = QueryBuilder::<Db>::new(
            "SELECT name, metric_type, unit, COUNT(*) AS count, \
             MAX(timestamp) AS last_seen",
        );
        push_from(&mut qb, project_id, None, filters);
        qb.push(
            " GROUP BY name, metric_type, unit \
             ORDER BY name, metric_type, unit IS NOT NULL, unit",
        );
        let rows = qb.build().fetch_all(pool).await?;
        rows.iter()
            .map(|row| {
                Ok(MetricSummary {
                    name: row.get("name"),
                    metric_type: MetricType::parse(row.get("metric_type"))?,
                    unit: row.get("unit"),
                    count: row.get("count"),
                    last_seen: row.get::<DateTime<Utc>, _>("last_seen"),
                })
            })
            .collect()
    }

    /// The window's samples per bucket, by type and by metric, against the
    /// window of the same length before it.
    pub async fn overview(
        pool: &DbPool,
        project_id: i32,
        filters: &MetricFilters,
    ) -> AppResult<MetricsOverview> {
        let interval = interval_seconds(filters.period_hours);
        let period = chrono::Duration::hours(filters.period_hours);
        let now = Utc::now();
        let align = |ts: i64| ts.div_euclid(interval) * interval;
        let first = align((now - period).timestamp());
        let last = align(now.timestamp());
        let mut series = Vec::new();
        let mut at = first;
        while at <= last {
            series.push(MetricsVolumePoint {
                bucket: crate::db::dialect::bucket_time(at)?,
                counter: 0,
                gauge: 0,
                distribution: 0,
            });
            at += interval;
        }

        let mut qb = QueryBuilder::<Db>::new(
            "SELECT name, metric_type, unit, at, COUNT(*) AS n, MAX(ts) AS last_seen \
             FROM (SELECT name, metric_type, unit, timestamp AS ts, ",
        );
        qb.push(bucket("timestamp", interval));
        qb.push(" AS at");
        push_from(&mut qb, project_id, None, filters);
        qb.push(
            ") AS t GROUP BY name, metric_type, unit, at \
             ORDER BY name, metric_type, unit IS NOT NULL, unit",
        );
        let rows = qb.build().fetch_all(pool).await?;

        let mut current = MetricsWindow::default();
        let mut trends: Vec<MetricTrend> = Vec::new();
        for row in &rows {
            let name: String = row.get("name");
            let metric_type = MetricType::parse(row.get("metric_type"))?;
            let unit: Option<String> = row.get("unit");
            let n: i64 = row.get("n");
            let seen: DateTime<Utc> = row.get("last_seen");
            current.samples += n;
            current.last_seen = current.last_seen.max(Some(seen));
            let same = trends
                .last()
                .is_some_and(|t| t.name == name && t.metric_type == metric_type && t.unit == unit);
            if !same {
                trends.push(MetricTrend {
                    name,
                    metric_type,
                    unit,
                    counts: vec![0; series.len()],
                });
            }
            // A sample stamped in the future is counted, but has no bucket.
            let at: i64 = row.get("at");
            let Ok(i) = usize::try_from((at - first) / interval) else {
                continue;
            };
            let Some(point) = series.get_mut(i) else {
                continue;
            };
            *match metric_type {
                MetricType::Counter => &mut point.counter,
                MetricType::Gauge => &mut point.gauge,
                MetricType::Distribution => &mut point.distribution,
            } += n;
            if let Some(trend) = trends.last_mut() {
                trend.counts[i] += n;
            }
        }
        current.metrics = trends.len() as i64;

        let before = MetricFilters {
            between: Some((now - period - period, now - period)),
            ..filters.clone()
        };
        let summaries = Self::list(pool, project_id, &before).await?;
        let previous = MetricsWindow {
            metrics: summaries.len() as i64,
            samples: summaries.iter().map(|m| m.count).sum(),
            last_seen: summaries.iter().map(|m| m.last_seen).max(),
        };

        Ok(MetricsOverview {
            interval_seconds: interval,
            current,
            previous,
            series,
            trends,
        })
    }

    /// Each of `aggregates` of `metric` bucket by bucket over the window,
    /// with no gaps in the buckets: one series per aggregate, or, with
    /// `group_by`, per aggregate and value of that attribute, those with most
    /// samples, five series in all.
    pub async fn timeseries(
        pool: &DbPool,
        project_id: i32,
        metric: &MetricKey,
        aggregates: &[MetricAggregate],
        group_by: Option<&str>,
        filters: &MetricFilters,
    ) -> AppResult<MetricTimeseries> {
        let interval = interval_seconds(filters.period_hours);
        let groups: Vec<Option<String>> = match group_by {
            Some(key) => {
                let top = (TOP_SERIES / aggregates.len().max(1)).max(1);
                Self::top_groups(pool, project_id, metric, key, top, filters).await?
            }
            None => vec![None],
        };
        let now = Utc::now().timestamp();
        let align = |ts: i64| ts.div_euclid(interval) * interval;
        let first = align(now - filters.period_hours * 3600);
        let last = align(now);

        let mut series = Vec::new();
        for &aggregate in aggregates {
            let values = Self::folded(
                pool, project_id, metric, aggregate, group_by, &groups, interval, filters,
            )
            .await?;
            let per = per(aggregate, interval);
            for group in &groups {
                let mut points = Vec::new();
                let mut at = first;
                while at <= last {
                    let value = values
                        .get(&(at, group.clone()))
                        .map(|v| v / per)
                        .or(empty(aggregate));
                    points.push(MetricPoint {
                        bucket: crate::db::dialect::bucket_time(at)?,
                        value,
                    });
                    at += interval;
                }
                series.push(MetricSeries {
                    aggregate,
                    group: group.clone(),
                    points,
                });
            }
        }
        Ok(MetricTimeseries {
            interval_seconds: interval,
            series,
        })
    }

    /// Each of `aggregates` of `metric` over the whole window: one row, or,
    /// with `group_by`, one per value of that attribute, the 50 with most
    /// samples, most first.
    pub async fn aggregates(
        pool: &DbPool,
        project_id: i32,
        metric: &MetricKey,
        aggregates: &[MetricAggregate],
        group_by: Option<&str>,
        filters: &MetricFilters,
    ) -> AppResult<MetricAggregates> {
        let groups = match group_by {
            Some(key) => Self::top_groups(pool, project_id, metric, key, TOP_ROWS, filters).await?,
            None => vec![None],
        };
        let seconds = (filters.period_hours * 3600).max(1);
        let mut columns = Vec::new();
        for &aggregate in aggregates {
            columns.push(
                Self::folded(
                    pool,
                    project_id,
                    metric,
                    aggregate,
                    group_by,
                    &groups,
                    WHOLE_WINDOW,
                    filters,
                )
                .await?,
            );
        }
        let rows = groups
            .into_iter()
            .map(|group| MetricAggregateRow {
                values: aggregates
                    .iter()
                    .zip(&columns)
                    .map(|(&aggregate, values)| {
                        values
                            .get(&(0, group.clone()))
                            .map(|v| v / per(aggregate, seconds))
                            .or(empty(aggregate))
                    })
                    .collect(),
                group,
            })
            .collect();
        Ok(MetricAggregates { rows })
    }

    /// `aggregate` per bucket and group, a rate not yet divided by its time.
    #[allow(clippy::too_many_arguments)]
    async fn folded(
        pool: &DbPool,
        project_id: i32,
        metric: &MetricKey,
        aggregate: MetricAggregate,
        group_by: Option<&str>,
        groups: &[Option<String>],
        interval: i64,
        filters: &MetricFilters,
    ) -> AppResult<BTreeMap<Bucket, f64>> {
        if aggregate.quantile().is_some() {
            Self::percentiles(
                pool, project_id, metric, aggregate, group_by, groups, interval, filters,
            )
            .await
        } else {
            Self::simple(
                pool, project_id, metric, aggregate, group_by, groups, interval, filters,
            )
            .await
        }
    }

    /// The `top` values of `key` with most samples, a missing value being a
    /// group of its own, which loses ties.
    async fn top_groups(
        pool: &DbPool,
        project_id: i32,
        metric: &MetricKey,
        key: &str,
        top: usize,
        filters: &MetricFilters,
    ) -> AppResult<Vec<Option<String>>> {
        let mut qb = QueryBuilder::<Db>::new("SELECT grp, COUNT(*) AS n FROM (SELECT ");
        push_attribute(&mut qb, key);
        qb.push(" AS grp");
        push_from(&mut qb, project_id, Some(metric), filters);
        qb.push(") AS t GROUP BY grp ORDER BY n DESC, grp IS NULL, grp LIMIT ");
        qb.push_bind(top as i64);
        let rows = qb.build().fetch_all(pool).await?;
        Ok(rows.iter().map(|row| row.get("grp")).collect())
    }

    /// `SELECT <bucket> AS at, <group> AS grp, value` over the samples of
    /// `groups`.
    fn push_samples(
        qb: &mut QueryBuilder<Db>,
        project_id: i32,
        metric: &MetricKey,
        group_by: Option<&str>,
        groups: &[Option<String>],
        interval: i64,
        filters: &MetricFilters,
    ) {
        qb.push(format!(
            "SELECT ({} / {interval}) * {interval} AS at, ",
            epoch("timestamp")
        ));
        match group_by {
            Some(key) => push_attribute(qb, key),
            None => {
                qb.push("NULL");
            }
        }
        qb.push(" AS grp, value, weight");
        push_from(qb, project_id, Some(metric), filters);
        if let Some(key) = group_by {
            // Only the top groups' rows, so a high-cardinality attribute
            // costs no more than five values do.
            let named: Vec<&String> = groups.iter().flatten().collect();
            qb.push(" AND (");
            if named.is_empty() {
                qb.push("1 = 0");
            } else {
                push_attribute(qb, key);
                qb.push(" IN (");
                let mut list = qb.separated(", ");
                for value in named {
                    list.push_bind(value.clone());
                }
                qb.push(")");
            }
            if groups.contains(&None) {
                qb.push(" OR ");
                push_attribute(qb, key);
                qb.push(" IS NULL");
            }
            qb.push(")");
        }
    }

    /// Every aggregate but the percentiles, in one grouped pass.
    #[allow(clippy::too_many_arguments)]
    async fn simple(
        pool: &DbPool,
        project_id: i32,
        metric: &MetricKey,
        aggregate: MetricAggregate,
        group_by: Option<&str>,
        groups: &[Option<String>],
        interval: i64,
        filters: &MetricFilters,
    ) -> AppResult<BTreeMap<Bucket, f64>> {
        let fold = fold(aggregate, metric.metric_type);
        let mut qb = QueryBuilder::<Db>::new(format!(
            "SELECT at, grp, CAST({fold} AS {FLOAT}) AS v FROM ("
        ));
        Self::push_samples(
            &mut qb, project_id, metric, group_by, groups, interval, filters,
        );
        qb.push(") AS t GROUP BY at, grp");
        let rows = qb.build().fetch_all(pool).await?;
        Ok(rows
            .iter()
            .map(|row| ((row.get("at"), row.get("grp")), row.get("v")))
            .collect())
    }

    /// A percentile per bucket and group, interpolated between ranks as
    /// `percentile_cont` is. The database ranks the samples and returns only
    /// the few around the quantile, so no bucket's values are held here.
    #[allow(clippy::too_many_arguments)]
    async fn percentiles(
        pool: &DbPool,
        project_id: i32,
        metric: &MetricKey,
        aggregate: MetricAggregate,
        group_by: Option<&str>,
        groups: &[Option<String>],
        interval: i64,
        filters: &MetricFilters,
    ) -> AppResult<BTreeMap<Bucket, f64>> {
        let q = aggregate.quantile().expect("a percentile");
        // The rank of the quantile, ±1 for the float rounding the database
        // and Rust may disagree on: the two values around it are among them.
        let rank = floor(&format!("{q} * (n - 1)"));
        let mut qb = QueryBuilder::<Db>::new(
            "SELECT at, grp, value, rn, n FROM (SELECT at, grp, value, \
             ROW_NUMBER() OVER (PARTITION BY at, grp ORDER BY value) - 1 AS rn, \
             COUNT(*) OVER (PARTITION BY at, grp) AS n FROM (",
        );
        Self::push_samples(
            &mut qb, project_id, metric, group_by, groups, interval, filters,
        );
        qb.push(format!(
            ") AS samples) AS ranked WHERE rn BETWEEN {rank} - 1 AND {rank} + 2"
        ));
        let rows = qb.build().fetch_all(pool).await?;

        // Per bucket and group: its sample count, and the values by rank.
        let mut ranked: BTreeMap<Bucket, (i64, BTreeMap<i64, f64>)> = BTreeMap::new();
        for row in &rows {
            let entry = ranked
                .entry((row.get("at"), row.get("grp")))
                .or_insert_with(|| (row.get("n"), BTreeMap::new()));
            entry.1.insert(row.get("rn"), row.get("value"));
        }
        Ok(ranked
            .into_iter()
            .filter_map(|(key, (n, values))| {
                let rank = q * (n - 1) as f64;
                let lo = rank.floor() as i64;
                let low = *values.get(&lo)?;
                let high = values.get(&(lo + 1)).copied().unwrap_or(low);
                Some((key, low + (high - low) * (rank - lo as f64)))
            })
            .collect())
    }

    /// `aggregate` of `metric` over the whole of `filters.between`: what a
    /// monitor compares with its threshold. A sum, count or rate of nothing
    /// is 0; any other aggregate of nothing is `None`.
    pub async fn window_value(
        pool: &DbPool,
        project_id: i32,
        metric: &MetricKey,
        aggregate: MetricAggregate,
        filters: &MetricFilters,
    ) -> AppResult<Option<f64>> {
        use MetricAggregate::*;
        let seconds = filters
            .between
            .map_or(filters.period_hours * 3600, |(start, end)| {
                (end - start).num_seconds()
            })
            .max(1) as f64;
        if let Some(q) = aggregate.quantile() {
            let rank = floor(&format!("{q} * (n - 1)"));
            let mut qb = QueryBuilder::<Db>::new(
                "SELECT value, rn, n FROM (SELECT value, \
                 ROW_NUMBER() OVER (ORDER BY value) - 1 AS rn, \
                 COUNT(*) OVER () AS n FROM (SELECT value",
            );
            push_from(&mut qb, project_id, Some(metric), filters);
            qb.push(format!(
                ") AS samples) AS ranked WHERE rn BETWEEN {rank} - 1 AND {rank} + 2"
            ));
            let rows: Vec<(f64, i64, i64)> = qb.build_query_as().fetch_all(pool).await?;
            let Some(&(_, _, n)) = rows.first() else {
                return Ok(None);
            };
            let values: BTreeMap<i64, f64> = rows.iter().map(|(v, rn, _)| (*rn, *v)).collect();
            let rank = q * (n - 1) as f64;
            let lo = rank.floor() as i64;
            let Some(&low) = values.get(&lo) else {
                return Ok(None);
            };
            let high = values.get(&(lo + 1)).copied().unwrap_or(low);
            return Ok(Some(low + (high - low) * (rank - lo as f64)));
        }
        let fold = fold(aggregate, metric.metric_type);
        let mut qb = QueryBuilder::<Db>::new(format!("SELECT CAST({fold} AS {FLOAT})"));
        push_from(&mut qb, project_id, Some(metric), filters);
        let (value,): (Option<f64>,) = qb.build_query_as().fetch_one(pool).await?;
        let counts = matches!(aggregate, Sum | Count | PerSecond | PerMinute);
        let value = if counts {
            Some(value.unwrap_or(0.0))
        } else {
            value
        };
        Ok(value.map(|v| match aggregate {
            PerSecond => v / seconds,
            PerMinute => v / (seconds / 60.0),
            _ => v,
        }))
    }

    /// One page of `metric`'s samples in `sort` order, and how many there
    /// are.
    pub async fn samples(
        pool: &DbPool,
        project_id: i32,
        metric: &MetricKey,
        filters: &MetricFilters,
        sort: MetricSampleSort,
        page: i64,
        per_page: i64,
    ) -> AppResult<(Vec<MetricSample>, i64)> {
        let mut count = QueryBuilder::<Db>::new("SELECT COUNT(*)");
        push_from(&mut count, project_id, Some(metric), filters);
        let (total,): (i64,) = count.build_query_as().fetch_one(pool).await?;

        let mut qb = QueryBuilder::<Db>::new(
            "SELECT id, name, metric_type, unit, value, trace_id, span_id, attributes, \
             environment, timestamp",
        );
        push_from(&mut qb, project_id, Some(metric), filters);
        qb.push(match sort {
            MetricSampleSort::NewestFirst => " ORDER BY timestamp DESC, id DESC",
            MetricSampleSort::OldestFirst => " ORDER BY timestamp, id",
            MetricSampleSort::LargestFirst => " ORDER BY value DESC, id DESC",
            MetricSampleSort::SmallestFirst => " ORDER BY value, id",
        });
        qb.push(" LIMIT ");
        qb.push_bind(per_page);
        qb.push(" OFFSET ");
        qb.push_bind(crate::pagination::offset(page.max(1), per_page));
        let rows = qb.build().fetch_all(pool).await?;
        let samples = rows
            .iter()
            .map(|row| {
                Ok(MetricSample {
                    id: row.get("id"),
                    name: row.get("name"),
                    metric_type: MetricType::parse(row.get("metric_type"))?,
                    unit: row.get("unit"),
                    value: row.get("value"),
                    trace_id: row.get("trace_id"),
                    span_id: row.get("span_id"),
                    attributes: row.get("attributes"),
                    environment: row.get("environment"),
                    timestamp: row.get("timestamp"),
                })
            })
            .collect::<AppResult<_>>()?;
        Ok((samples, total))
    }

    /// The attribute keys `metric`'s newest samples carry, sorted.
    pub async fn attributes(
        pool: &DbPool,
        project_id: i32,
        metric: &MetricKey,
        filters: &MetricFilters,
    ) -> AppResult<Vec<String>> {
        #[cfg(feature = "postgres")]
        let keys = "jsonb_object_keys(t.attributes) AS k(key)";
        #[cfg(not(feature = "postgres"))]
        let keys = "json_each(t.attributes) AS k";
        let mut qb =
            QueryBuilder::<Db>::new("SELECT DISTINCT k.key AS key FROM (SELECT attributes");
        push_from(&mut qb, project_id, Some(metric), filters);
        qb.push(" ORDER BY timestamp DESC LIMIT ");
        qb.push_bind(ATTRIBUTE_SAMPLE);
        qb.push(format!(") AS t, {keys} ORDER BY key"));
        let rows = qb.build().fetch_all(pool).await?;
        Ok(rows.iter().map(|row| row.get("key")).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::parse_query;

    #[test]
    fn a_query_is_key_value_pairs() {
        let pairs = |q| parse_query(Some(q)).unwrap();
        assert_eq!(pairs(""), vec![]);
        assert_eq!(
            pairs("  queue:emails   retry:false "),
            vec![
                ("queue".to_string(), "emails".to_string()),
                ("retry".to_string(), "false".to_string())
            ]
        );
        assert_eq!(
            pairs(r#"route:"/a b" sentry.release:1.0"#),
            vec![
                ("route".to_string(), "/a b".to_string()),
                ("sentry.release".to_string(), "1.0".to_string())
            ]
        );
        assert_eq!(pairs("k:"), vec![("k".to_string(), String::new())]);
        for bad in ["queue", ":v", r#"k:"open"#, r#"a"b:c"#] {
            assert!(parse_query(Some(bad)).is_err(), "{bad}");
        }
    }
}
