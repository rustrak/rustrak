use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Utc};
use futures_util::TryStreamExt;
use sha2::{Digest, Sha256};
use sqlx::{QueryBuilder, Row};
use uuid::Uuid;

use crate::config::NPlusOneConfig;
use crate::db::DbPool;
use crate::db::dialect::{epoch, in_list, json_list, like_pattern, push_in_list, since_utc};
use crate::db::payload::Stored;
use crate::digest::performance::grouping_key;
use crate::error::{AppError, AppResult};
use crate::models::{
    OverviewFigures, SpanResponse, TimeBreakdownResponse, TransactionDetailResponse,
    TransactionOverviewResponse, TransactionPerformanceIssue, TransactionResponse,
    TransactionStatsResponse, TransactionTimeseriesPoint,
};
use crate::services::hash_grouping_key;
use crate::services::n_plus_one::{self, Trace};
use crate::services::scope::bucket_hours;
use crate::services::span::{span_data, span_object};
use crate::services::span_description::hex_id;
use sqlx::FromRow;

pub struct TransactionService;

/// The `FROM`/`WHERE` of a transaction's spans (`$1` the transaction, `$2`
/// its project). With no planner statistics SQLite read them through
/// `idx_spans_project_trace (project_id=?)`, every span of the project;
/// `INDEXED BY` (SQLite only) holds it to the transaction's own index, as
/// `services::span::TRACE_INDEX` does. Postgres picks it by itself.
#[cfg(feature = "postgres")]
macro_rules! spans_of_transaction {
    () => {
        "FROM spans WHERE transaction_id = $1 AND project_id = $2"
    };
}
#[cfg(not(feature = "postgres"))]
macro_rules! spans_of_transaction {
    () => {
        "FROM spans INDEXED BY idx_spans_transaction WHERE transaction_id = $1 AND project_id = $2"
    };
}

/// The spans streamed for a segment: `$1` the project, `$2` the trace, `$3`
/// and `$4` the segment's id as text and as its 8 bytes. A trace's own index
/// finds them, so no span pays for an index on its segment.
#[cfg(feature = "postgres")]
macro_rules! spans_of_segment {
    () => {
        "FROM spans WHERE project_id = $1 AND trace_id = $2 AND transaction_id IS NULL \
         AND (segment_id = $3 OR segment_id_int = $4)"
    };
}
#[cfg(not(feature = "postgres"))]
macro_rules! spans_of_segment {
    () => {
        "FROM spans INDEXED BY idx_spans_project_trace \
         WHERE project_id = $1 AND trace_id = $2 AND transaction_id IS NULL \
         AND (segment_id = $3 OR segment_id_int = $4)"
    };
}

/// The most spans of a segment a transaction is served with: what an SDK
/// puts in one transaction, and in one envelope of streamed spans.
const SEGMENT_SPANS: i64 = 1000;

/// The id of the transaction a segment's root span is stored as, made from
/// the span's own: the same root always gives the same id, so a root
/// delivered again is the same transaction.
///
/// Here rather than beside the ingest that writes the root
/// (`digest::processors::span_v2`), because the spans streamed for a segment
/// keep no transaction id of their own: this id, from their trace and
/// segment, is all a read has to find the transaction they ran in (#695).
pub(crate) fn segment_root_id(project_id: i32, trace_id: &str, span_id: &str) -> Uuid {
    // A version 8 UUID, since a bare hash has random version and variant
    // bits, and the client checks a transaction's id with a strict
    // `z.uuid()` that rejects most of them (#572).
    let hash = Sha256::digest(format!("{project_id}:{trace_id}:{span_id}"));
    let bytes: [u8; 16] = hash[..16].try_into().expect("16 bytes");
    uuid::Builder::from_custom_bytes(bytes).into_uuid()
}

/// The columns a [`SpanResponse`] is read from.
macro_rules! span_response_columns {
    () => {
        concat!(
            "SELECT id, transaction_id, span_id, trace_id, ",
            crate::span_hex_id!("parent_span_id"),
            ", op, ",
            crate::span_description!(),
            ", status, \
             start_timestamp, timestamp, duration_ms, exclusive_time_ms, \
             is_segment, ",
            crate::span_hex_id!("segment_id"),
            ", ",
            crate::span_scope!(),
            ", \
             gen_ai_operation_type, gen_ai_agent_name, \
             gen_ai_request_model, gen_ai_response_model, \
             gen_ai_tool_name, gen_ai_conversation_id, \
             gen_ai_usage_input_tokens, gen_ai_usage_output_tokens, gen_ai_usage_total_tokens "
        )
    };
}

/// Optional equality filters for the transaction list. A `None` field matches
/// every row; a `Some` value restricts to exact matches on the denormalized
/// column. Mirrors the op/status/environment/release facets Sentry exposes.
#[derive(Debug, Default, Clone)]
pub struct TransactionFilters {
    /// Exact transaction_name match — used to list one group's samples.
    pub name: Option<String>,
    pub op: Option<String>,
    pub status: Option<String>,
    pub environment: Option<String>,
    pub release: Option<String>,
    /// Only the last this many hours; all time when `None`.
    pub period_hours: Option<i64>,
    /// Longest first instead of newest first.
    pub slowest: bool,
}

impl TransactionFilters {
    /// `WHERE ...` for the project's transactions these filters keep, with
    /// only the filters asked for in the SQL (see `SpanFilters::push_where`).
    fn push_where(&self, qb: &mut QueryBuilder<crate::db::Db>, project_id: i32) {
        qb.push(" WHERE project_id = ").push_bind(project_id);
        for (column, value) in [
            ("transaction_name", &self.name),
            ("op", &self.op),
            ("status", &self.status),
        ] {
            if let Some(value) = value {
                qb.push(format!(" AND {column} = "))
                    .push_bind(value.clone());
            }
        }
        // Several, comma-separated, are any of them.
        for (column, value) in [
            ("environment", &self.environment),
            ("release", &self.release),
        ] {
            if let Some(list) = json_list(value.as_deref()) {
                qb.push(" AND ");
                push_in_list(qb, column, list);
            }
        }
        qb.push(" AND ")
            .push(since_utc("timestamp", self.period_hours));
    }
}

impl TransactionService {
    /// Lists transactions for a project with offset-based pagination, newest
    /// or slowest first, optionally filtered by name/op/status/environment/
    /// release and a window.
    ///
    /// Returns the page and how many rows match, counted no further than one
    /// past [`MAX_HITS`](crate::pagination::MAX_HITS).
    pub async fn list_offset(
        pool: &DbPool,
        project_id: i32,
        page: i64,
        per_page: i64,
        filters: &TransactionFilters,
    ) -> AppResult<(Vec<TransactionResponse>, i64)> {
        let offset = crate::pagination::offset(page, per_page);

        let mut count = QueryBuilder::new("SELECT COUNT(*) FROM (SELECT 1 FROM transactions");
        filters.push_where(&mut count, project_id);
        count
            .push(" LIMIT ")
            .push_bind(crate::pagination::MAX_HITS + 1)
            .push(") AS hits");
        let (hits,): (i64,) = count.build_query_as().fetch_one(pool).await?;

        let order = if filters.slowest {
            // NULL durations last on both backends, without NULLS LAST.
            "(duration_ms IS NULL), duration_ms DESC, id DESC"
        } else {
            "ingested_at DESC, id DESC"
        };
        // The page's ids first, then their rows: ranking by duration reads
        // every match, which idx_transactions_group_window answers without
        // the table as long as nothing but the ids is asked of it.
        let mut select = QueryBuilder::new(
            "SELECT id, event_id, transaction_name, \
                    timestamp, start_timestamp, duration_ms, \
                    platform, environment, release, ingested_at, status \
             FROM transactions WHERE id IN (SELECT id FROM transactions",
        );
        filters.push_where(&mut select, project_id);
        select
            .push(format!(" ORDER BY {order} LIMIT "))
            .push_bind(per_page)
            .push(" OFFSET ")
            .push_bind(offset)
            .push(format!(") ORDER BY {order}"));
        let rows = select.build().fetch_all(pool).await?;

        let transactions: Vec<TransactionResponse> = rows
            .iter()
            .map(|row| {
                let timestamp: DateTime<chrono::Utc> = row.get("timestamp");
                let start_timestamp: Option<DateTime<chrono::Utc>> = row.get("start_timestamp");
                TransactionResponse {
                    id: row.get("id"),
                    event_id: row.get("event_id"),
                    transaction_name: row.get("transaction_name"),
                    timestamp,
                    start_timestamp,
                    duration_ms: row.get("duration_ms"),
                    platform: row.get("platform"),
                    environment: row.get("environment"),
                    release: row.get("release"),
                    ingested_at: row.get("ingested_at"),
                    status: row.get("status"),
                }
            })
            .collect();

        Ok((transactions, hits))
    }

    /// Fetches a single transaction by its primary key, scoped to a project.
    ///
    /// Returns the summary fields plus the full Sentry payload (`data`) so the
    /// frontend can render the span waterfall and metrics. Only rows with
    /// `event_type = 'transaction'` are returned — an error event id yields
    /// NotFound, keeping the transaction namespace isolated.
    pub async fn get_by_id(
        pool: &DbPool,
        project_id: i32,
        id: Uuid,
    ) -> AppResult<TransactionDetailResponse> {
        let row = sqlx::query(
            r#"
            SELECT id, event_id, transaction_name,
                   timestamp, start_timestamp, duration_ms,
                   platform, environment, release, ingested_at, data, payload,
                   trace_id, span_id
            FROM transactions
            WHERE id = $1
              AND project_id = $2
            "#,
        )
        .bind(id)
        .bind(project_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Transaction {} not found", id)))?;

        let timestamp: DateTime<chrono::Utc> = row.get("timestamp");
        let start_timestamp: Option<DateTime<chrono::Utc>> = row.get("start_timestamp");
        let mut data: serde_json::Value = Stored::from_row(&row)?.read(pool).await?;
        if data.is_object() && data.get("spans").is_none() {
            let spans = Self::stored_spans(pool, project_id, id).await?;
            if !spans.is_empty() {
                data["spans"] = spans.into();
            }
        }
        // With none of its own, it is the root of a segment whose spans
        // were streamed (#552), or has none.
        let no_spans = |data: &serde_json::Value| {
            data.get("spans")
                .and_then(|spans| spans.as_array())
                .is_none_or(Vec::is_empty)
        };
        if let (true, true, Some(trace_id), Some(span_id)) = (
            data.is_object(),
            no_spans(&data),
            row.get::<Option<String>, _>("trace_id"),
            row.get::<Option<String>, _>("span_id"),
        ) {
            Self::add_segment(pool, project_id, &trace_id, &span_id, &mut data).await?;
        }

        Ok(TransactionDetailResponse {
            id: row.get("id"),
            event_id: row.get("event_id"),
            transaction_name: row.get("transaction_name"),
            timestamp,
            start_timestamp,
            duration_ms: row.get("duration_ms"),
            platform: row.get("platform"),
            environment: row.get("environment"),
            release: row.get("release"),
            ingested_at: row.get("ingested_at"),
            data,
        })
    }

    /// A transaction's `spans` as the SDK sent them, rebuilt from the rows
    /// they were stored in instead of the payload. Only compact rows carry a
    /// position (`SPAN_POSITION`): an AI root promoted from `contexts.trace`
    /// was never in `spans`.
    async fn stored_spans(
        pool: &DbPool,
        project_id: i32,
        transaction_id: Uuid,
    ) -> AppResult<Vec<serde_json::Value>> {
        let rows = sqlx::query(concat!(
            "SELECT id, span_id, ",
            crate::span_hex_id!("parent_span_id"),
            ", op, ",
            crate::span_description!(),
            ", status, ",
            crate::span_hex_id!("segment_id"),
            ", \
             start_timestamp, timestamp, exclusive_time_ms, tags, data, payload ",
            spans_of_transaction!()
        ))
        .bind(transaction_id)
        .bind(project_id)
        .fetch_all(pool)
        .await?;
        let mut spans: Vec<(u64, serde_json::Value)> = Vec::new();
        for row in &rows {
            match span_data(pool, row).await {
                Ok((Some(position), span)) => spans.push((position, span)),
                Ok((None, _)) => {}
                // One bad row must not fail the transaction it belongs to.
                Err(e) => log::error!(
                    "Span {} left out of transaction {transaction_id}: {e}",
                    row.get::<Uuid, _>("id")
                ),
            }
        }
        spans.sort_by_key(|(position, _)| *position);
        Ok(spans.into_iter().map(|(_, span)| span).collect())
    }

    /// Completes a transaction made from a segment's root with what its
    /// streamed spans hold: the others as its `spans`, in the order they
    /// started, and the root's own attributes as its trace data, request,
    /// user and measurements. Nothing the payload already has is replaced.
    ///
    /// Read here rather than copied into the payload when the root arrives,
    /// because a segment's spans come in any order: a web vital is sent when
    /// the page is left, long after its root.
    async fn add_segment(
        pool: &DbPool,
        project_id: i32,
        trace_id: &str,
        root: &str,
        data: &mut serde_json::Value,
    ) -> AppResult<()> {
        use serde_json::{Value, json};
        let rows = sqlx::query(concat!(
            "SELECT id, span_id, ",
            crate::span_hex_id!("parent_span_id"),
            ", op, ",
            crate::span_description!(),
            ", status, ",
            crate::span_hex_id!("segment_id"),
            ", \
             start_timestamp, timestamp, exclusive_time_ms, tags, data, payload ",
            spans_of_segment!(),
            " ORDER BY start_timestamp ASC, id ASC LIMIT $5"
        ))
        .bind(project_id)
        .bind(trace_id)
        .bind(root)
        .bind(hex_id(root))
        .bind(SEGMENT_SPANS + 1)
        .fetch_all(pool)
        .await?;

        let mut spans = Vec::with_capacity(rows.len());
        let mut measurements = serde_json::Map::new();
        for row in &rows {
            let span = match span_object(pool, row).await {
                Ok(span) => span,
                // One bad row must not fail the transaction it belongs to.
                Err(e) => {
                    log::error!(
                        "Span {} left out of its segment: {e}",
                        row.get::<Uuid, _>("id")
                    );
                    continue;
                }
            };
            let attributes = &span["data"];
            // Three of a page's vitals are attributes of its root; LCP, CLS
            // and INP are spans of their own.
            for vital in ["ttfb", "fp", "fcp", "lcp", "cls", "inp"] {
                let value = &attributes[format!("browser.web_vital.{vital}.value")];
                if value.is_number() && !measurements.contains_key(vital) {
                    measurements.insert(vital.to_string(), json!({ "value": value }));
                }
            }
            if span["span_id"] != root {
                spans.push(span);
                continue;
            }
            let named = |pairs: &[(&str, &str)]| -> Value {
                pairs
                    .iter()
                    .filter(|(_, attribute)| !attributes[*attribute].is_null())
                    .map(|(key, attribute)| (key.to_string(), attributes[*attribute].clone()))
                    .collect::<serde_json::Map<_, _>>()
                    .into()
            };
            let parts = [
                // As Sentry names a segment's request and user
                // (`spans/consumers/process_segments/shim.py`).
                (
                    "request",
                    named(&[("url", "url.full"), ("method", "http.request.method")]),
                ),
                (
                    "user",
                    named(&[
                        ("id", "user.id"),
                        ("email", "user.email"),
                        ("username", "user.name"),
                        ("ip_address", "user.ip_address"),
                    ]),
                ),
            ];
            for (key, part) in parts {
                if data.get(key).is_none() && part.as_object().is_some_and(|p| !p.is_empty()) {
                    data[key] = part;
                }
            }
            if let Some(trace) = data
                .pointer_mut("/contexts/trace")
                .filter(|t| t.is_object())
                && trace.get("data").is_none()
            {
                trace["data"] = attributes.clone();
            }
        }
        spans.truncate(SEGMENT_SPANS as usize);
        if !spans.is_empty() {
            data["spans"] = spans.into();
        }
        if data.get("measurements").is_none() && !measurements.is_empty() {
            data["measurements"] = measurements.into();
        }
        Ok(())
    }

    /// Lists the indexed spans extracted from a transaction, ordered by
    /// start_timestamp (waterfall order). Scoped to the project so a foreign
    /// transaction id yields an empty list rather than leaking spans.
    pub async fn list_spans(
        pool: &DbPool,
        project_id: i32,
        transaction_id: Uuid,
    ) -> AppResult<Vec<SpanResponse>> {
        // A missing/cross-project id is NotFound, not an empty list — keeps the
        // endpoint's documented 404 honest and matches get_by_id.
        let found: Option<(Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT trace_id, span_id FROM transactions WHERE id = $1 AND project_id = $2",
        )
        .bind(transaction_id)
        .bind(project_id)
        .fetch_optional(pool)
        .await?;
        let Some(segment) = found else {
            return Err(AppError::NotFound(format!(
                "Transaction {} not found",
                transaction_id
            )));
        };

        let mut rows = sqlx::query(concat!(
            span_response_columns!(),
            spans_of_transaction!(),
            " ORDER BY start_timestamp ASC, id ASC"
        ))
        .bind(transaction_id)
        .bind(project_id)
        .fetch_all(pool)
        .await?;
        // With none of its own, the ones streamed for its segment
        // ([`Self::add_segment`]), but for the root, which it is itself.
        if let (true, (Some(trace_id), Some(root))) = (rows.is_empty(), segment) {
            rows = sqlx::query(concat!(
                span_response_columns!(),
                spans_of_segment!(),
                " AND span_id <> $3 ORDER BY start_timestamp ASC, id ASC LIMIT $5"
            ))
            .bind(project_id)
            .bind(trace_id)
            .bind(&root)
            .bind(hex_id(&root))
            .bind(SEGMENT_SPANS)
            .fetch_all(pool)
            .await?;
        }

        let spans = rows
            .iter()
            .map(|row| SpanResponse {
                id: row.get("id"),
                transaction_id: row.get("transaction_id"),
                span_id: row.get("span_id"),
                trace_id: row.get("trace_id"),
                parent_span_id: row.get("parent_span_id"),
                op: row.get("op"),
                description: row.get("description"),
                status: row.get("status"),
                start_timestamp: row.get("start_timestamp"),
                timestamp: row.get("timestamp"),
                duration_ms: row.get("duration_ms"),
                exclusive_time_ms: row.get("exclusive_time_ms"),
                is_segment: row.get("is_segment"),
                segment_id: row.get("segment_id"),
                platform: row.get("platform"),
                release: row.get("release"),
                environment: row.get("environment"),
                gen_ai_operation_type: row.get("gen_ai_operation_type"),
                gen_ai_agent_name: row.get("gen_ai_agent_name"),
                gen_ai_request_model: row.get("gen_ai_request_model"),
                gen_ai_response_model: row.get("gen_ai_response_model"),
                gen_ai_tool_name: row.get("gen_ai_tool_name"),
                gen_ai_conversation_id: row.get("gen_ai_conversation_id"),
                gen_ai_usage_input_tokens: row.get("gen_ai_usage_input_tokens"),
                gen_ai_usage_output_tokens: row.get("gen_ai_usage_output_tokens"),
                gen_ai_usage_total_tokens: row.get("gen_ai_usage_total_tokens"),
            })
            .collect();

        Ok(spans)
    }

    /// The N+1 queries of a transaction, the slowest first, each with the
    /// performance issue it is grouped in. Found again from the stored spans
    /// with the detector the performance stage runs and the current
    /// settings: the hourly cap does not change what is marked, but a
    /// threshold changed since, or AI spans left out of storage, can mark
    /// an N+1 no issue was raised for, or miss one. A streamed segment is
    /// read as [`Self::get_by_id`] serves it, its first [`SEGMENT_SPANS`]
    /// spans by start time.
    pub async fn performance_issues(
        pool: &DbPool,
        config: &NPlusOneConfig,
        project_id: i32,
        transaction_id: Uuid,
    ) -> AppResult<Vec<TransactionPerformanceIssue>> {
        let transaction = Self::get_by_id(pool, project_id, transaction_id).await?;
        let spans = transaction
            .data
            .get("spans")
            .and_then(|s| s.as_array())
            .map_or(&[][..], Vec::as_slice);
        let problems = match Trace::from_transaction(&transaction.data, spans) {
            // CPU work, off the runtime as in the performance stage.
            Some(trace) if config.enabled => {
                let config = config.clone();
                tokio::task::spawn_blocking(move || n_plus_one::detect(&trace, &config))
                    .await
                    .map_err(|e| AppError::Internal(format!("N+1 detection failed: {e}")))?
            }
            _ => Vec::new(),
        };
        if problems.is_empty() {
            return Ok(Vec::new());
        }

        let hashes: Vec<String> = problems
            .iter()
            .map(|p| hash_grouping_key(&grouping_key(&p.fingerprint)))
            .collect();
        let mut query = QueryBuilder::<crate::db::Db>::new(
            "SELECT grouping_key_hash, issue_id FROM groupings WHERE project_id = ",
        );
        query
            .push_bind(project_id)
            .push(" AND grouping_key_hash IN (");
        let mut list = query.separated(", ");
        for hash in &hashes {
            list.push_bind(hash);
        }
        query.push(")");
        let issues: HashMap<String, Uuid> = query
            .build_query_as::<(String, Uuid)>()
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect();

        Ok(problems
            .into_iter()
            .zip(hashes)
            .map(|(problem, hash)| TransactionPerformanceIssue {
                issue_id: issues.get(&hash).copied(),
                problem,
            })
            .collect())
    }

    /// Endpoints -- one per (transaction_name, op) -- with how often they
    /// ran, how long they took and how much of the time they take in all,
    /// most time-consuming first by default, as New Relic and Elastic rank
    /// them: a fast endpoint called constantly can cost more than a slow one
    /// called once.
    ///
    /// Postgres computes the percentiles in SQL as ordered-set aggregates, so
    /// the page is one round trip. SQLite has no `percentile_cont`, so each
    /// group's durations come back and [`percentile_cont`] reproduces it --
    /// acceptable because SQLite deployments are single-node and small.
    pub async fn stats(
        pool: &DbPool,
        project_id: i32,
        page: i64,
        per_page: i64,
        filter: &StatsFilter,
    ) -> AppResult<(Vec<TransactionStatsResponse>, i64)> {
        let offset = crate::pagination::offset(page, per_page);
        let (stats, mut groups) =
            Self::grouped(pool, project_id, filter, None, per_page, offset, None).await?;
        // A page past the last has no row to carry the count.
        if stats.is_empty() && offset > 0 {
            groups = Self::totals(pool, project_id, filter).await?.0;
        }
        Ok((stats, groups))
    }

    /// One endpoint's figures in the same terms as [`Self::stats`], its share
    /// measured against every endpoint in the same window. `None` when it has
    /// no samples there.
    pub async fn stats_for_group(
        pool: &DbPool,
        project_id: i32,
        name: &str,
        op: Option<&str>,
        filter: &StatsFilter,
    ) -> AppResult<Option<TransactionStatsResponse>> {
        let (_, time) = Self::totals(pool, project_id, filter).await?;
        let (mut rows, _) =
            Self::grouped(pool, project_id, filter, Some((name, op)), 1, 0, Some(time)).await?;
        Ok(rows.pop())
    }

    /// How many endpoints the filter matches and the time they take in all.
    async fn totals(pool: &DbPool, project_id: i32, filter: &StatsFilter) -> AppResult<(i64, f64)> {
        let sql = format!(
            "SELECT COUNT(*), COALESCE(SUM(total), 0.0) FROM ( \
                 SELECT SUM(duration_ms) AS total FROM transactions \
                 WHERE project_id = $1 AND {} \
                 GROUP BY transaction_name, op \
             ) g",
            filter.condition()
        );
        let like = filter.like();
        let row: (i64, f64) = sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(project_id)
            .bind(filter.environments())
            .bind(filter.environments())
            .bind(like.as_deref())
            .bind(like.as_deref())
            .fetch_one(pool)
            .await?;
        Ok(row)
    }

    /// The groups the filter matches, or the one `group` names, in the
    /// filter's order, and how many groups the query matches in all. `time`
    /// is what a group's share is measured against: when `None`, the time
    /// of every group the query matches, read in the same pass.
    #[allow(clippy::too_many_arguments)]
    async fn grouped(
        pool: &DbPool,
        project_id: i32,
        filter: &StatsFilter,
        group: Option<(&str, Option<&str>)>,
        limit: i64,
        offset: i64,
        time: Option<f64>,
    ) -> AppResult<(Vec<TransactionStatsResponse>, i64)> {
        #[cfg(feature = "postgres")]
        let percentiles = ", percentile_cont(0.50) WITHIN GROUP (ORDER BY duration_ms) AS p50, \
                             percentile_cont(0.95) WITHIN GROUP (ORDER BY duration_ms) AS p95, \
                             percentile_cont(0.99) WITHIN GROUP (ORDER BY duration_ms) AS p99";
        #[cfg(not(feature = "postgres"))]
        let percentiles = "";
        let (only, limit_at) = match group {
            Some(_) => (
                "AND transaction_name = $6 AND (op = $7 OR (op IS NULL AND $8 IS NULL))",
                9,
            ),
            None => ("", 6),
        };
        let sql = format!(
            "SELECT transaction_name, op, COUNT(*) AS cnt, {FAILS} AS fails, \
                    SUM(duration_ms) AS total, AVG(duration_ms) AS avg, \
                    MAX(timestamp) AS last_seen, \
                    COUNT(*) OVER () AS groups, \
                    SUM(SUM(duration_ms)) OVER () AS time {percentiles} \
             FROM transactions \
             WHERE project_id = $1 AND {} {only} \
             GROUP BY transaction_name, op \
             ORDER BY {} {}, transaction_name ASC, op ASC \
             LIMIT ${limit_at} OFFSET ${}",
            filter.condition(),
            filter.sort.order(),
            filter.order,
            limit_at + 1,
        );
        let like = filter.like();
        let mut query = sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(project_id)
            .bind(filter.environments())
            .bind(filter.environments())
            .bind(like.as_deref())
            .bind(like.as_deref());
        if let Some((name, op)) = group {
            query = query.bind(name).bind(op).bind(op);
        }
        let rows = query.bind(limit).bind(offset).fetch_all(pool).await?;

        let groups = rows.first().map_or(0, |row| row.get("groups"));
        let time = time.unwrap_or_else(|| rows.first().map_or(0.0, |row| row.get("time")));
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            let transaction_name: String = row.get("transaction_name");
            let op: Option<String> = row.get("op");
            let count: i64 = row.get("cnt");
            let failures: i64 = row.get("fails");
            let total_ms: f64 = row.get("total");

            #[cfg(feature = "postgres")]
            let [p50_ms, p95_ms, p99_ms] =
                ["p50", "p95", "p99"].map(|c| row.get::<Option<f64>, _>(c).unwrap_or(0.0));
            #[cfg(not(feature = "postgres"))]
            let [p50_ms, p95_ms, p99_ms] = {
                let mut durations = Self::group_durations(
                    pool,
                    project_id,
                    &transaction_name,
                    op.as_deref(),
                    filter,
                )
                .await?;
                durations.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                [0.50, 0.95, 0.99].map(|p| percentile_cont(&durations, p))
            };

            out.push(TransactionStatsResponse {
                transaction_name,
                op,
                count,
                p50_ms,
                p95_ms,
                p99_ms,
                failure_rate: if count > 0 {
                    failures as f64 / count as f64
                } else {
                    0.0
                },
                avg_ms: row.get("avg"),
                total_ms,
                time_share: if time > 0.0 { total_ms / time } else { 0.0 },
                last_seen: row.get("last_seen"),
            });
        }
        Ok((out, groups))
    }

    /// The durations of one (name, op) group under the filter.
    #[cfg(not(feature = "postgres"))]
    async fn group_durations(
        pool: &DbPool,
        project_id: i32,
        name: &str,
        op: Option<&str>,
        filter: &StatsFilter,
    ) -> AppResult<Vec<f64>> {
        let sql = format!(
            "SELECT duration_ms FROM transactions \
             WHERE project_id = $1 AND {} \
               AND transaction_name = $6 AND (op = $7 OR (op IS NULL AND $8 IS NULL))",
            filter.condition()
        );
        let like = filter.like();
        let rows: Vec<(f64,)> = sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(project_id)
            .bind(filter.environments())
            .bind(filter.environments())
            .bind(like.as_deref())
            .bind(like.as_deref())
            .bind(name)
            .bind(op)
            .bind(op)
            .fetch_all(pool)
            .await?;
        Ok(rows.into_iter().map(|(d,)| d).collect())
    }

    /// One endpoint over the last `period_hours`, or since its oldest call
    /// when `None`, bucket by bucket with no gaps: how often it ran and
    /// failed, and its p50 and p95.
    // ponytail: reads every sample of one endpoint in the window and buckets
    // them here, which is portable; move the bucketing into SQL if an
    // endpoint's window ever holds millions of samples.
    pub async fn group_timeseries(
        pool: &DbPool,
        project_id: i32,
        name: &str,
        op: Option<&str>,
        environment: Option<&str>,
        period_hours: Option<i64>,
    ) -> AppResult<Vec<TransactionTimeseriesPoint>> {
        let sql = format!(
            "SELECT timestamp, duration_ms, status FROM transactions \
             WHERE project_id = $1 AND transaction_name = $2 \
               AND (op = $3 OR (op IS NULL AND $4 IS NULL)) \
               AND duration_ms IS NOT NULL AND ($5 IS NULL OR {}) AND {}",
            in_list("environment", 6),
            since_utc("timestamp", period_hours)
        );
        let rows: Vec<Sample> = sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(project_id)
            .bind(name)
            .bind(op)
            .bind(op)
            .bind(json_list(environment))
            .bind(json_list(environment))
            .fetch_all(pool)
            .await?;

        let now = Utc::now().timestamp();
        // All time: back to the oldest call, and never under a day.
        let period_hours = period_hours.unwrap_or_else(|| {
            let oldest = rows.iter().map(|(ts, ..)| ts.timestamp()).min();
            oldest.map_or(24, |ts| ((now - ts) / 3600 + 1).max(24))
        });
        Ok(series(&rows, period_hours, now))
    }

    /// Where one endpoint's time goes over its latest calls in the window
    /// (see [`TimeBreakdownResponse`]).
    pub async fn breakdown(
        pool: &DbPool,
        project_id: i32,
        name: &str,
        op: Option<&str>,
        filter: &StatsFilter,
    ) -> AppResult<TimeBreakdownResponse> {
        let sql = format!(
            "SELECT id, start_timestamp, timestamp, trace_id, span_id FROM transactions \
             WHERE project_id = $1 AND {} \
               AND transaction_name = $6 AND (op = $7 OR (op IS NULL AND $8 IS NULL)) \
             ORDER BY timestamp DESC LIMIT $9",
            filter.condition()
        );
        type Call = (
            Uuid,
            DateTime<Utc>,
            DateTime<Utc>,
            Option<String>,
            Option<String>,
        );
        let calls: Vec<Call> = sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(project_id)
            .bind(filter.environments())
            .bind(filter.environments())
            .bind(None::<String>)
            .bind(None::<String>)
            .bind(name)
            .bind(op)
            .bind(op)
            .bind(BREAKDOWN_SAMPLE)
            .fetch_all(pool)
            .await?;
        if calls.is_empty() {
            return Ok(TimeBreakdownResponse::default());
        }

        let mut query = QueryBuilder::new(
            "SELECT transaction_id, op, start_timestamp, timestamp FROM spans \
             WHERE start_timestamp IS NOT NULL AND timestamp IS NOT NULL \
               AND transaction_id IN (",
        );
        let mut ids = query.separated(", ");
        for (id, ..) in &calls {
            ids.push_bind(*id);
        }
        query.push(")");
        type TimedSpan = (Uuid, Option<String>, DateTime<Utc>, DateTime<Utc>);
        let mut spans: Vec<TimedSpan> = query.build_query_as().fetch_all(pool).await?;
        // A call made from a streamed segment has none of its own: its
        // spans are the segment's ([`Self::add_segment`]), but for the root,
        // which is the call itself. Sentry breaks a segment down the same way.
        // One read per such call, 500 at most: join them if streamed segments
        // ever make most calls.
        let with_spans: HashSet<Uuid> = spans.iter().map(|(id, ..)| *id).collect();
        for (id, _, _, trace_id, root) in &calls {
            let (Some(trace_id), Some(root)) = (trace_id, root) else {
                continue;
            };
            if with_spans.contains(id) {
                continue;
            }
            let segment: Vec<(Option<String>, DateTime<Utc>, DateTime<Utc>)> =
                sqlx::query_as(concat!(
                    "SELECT op, start_timestamp, timestamp ",
                    spans_of_segment!(),
                    " AND span_id <> $3 AND start_timestamp IS NOT NULL \
                     AND timestamp IS NOT NULL LIMIT $5"
                ))
                .bind(project_id)
                .bind(trace_id)
                .bind(root)
                .bind(hex_id(root))
                .bind(SEGMENT_SPANS)
                .fetch_all(pool)
                .await?;
            spans.extend(
                segment
                    .into_iter()
                    .map(|(op, start, end)| (*id, op, start, end)),
            );
        }
        let mut by_call: HashMap<Uuid, Vec<(usize, i64, i64)>> = HashMap::new();
        for (id, op, start, end) in spans {
            if let Some(category) = span_category(op.as_deref()) {
                by_call.entry(id).or_default().push((
                    category,
                    start.timestamp_micros(),
                    end.timestamp_micros(),
                ));
            }
        }

        // Microseconds per category, then all of them together.
        // The duration in the same microseconds, so the parts add up to it.
        let mut sums = [0i64; 5];
        let mut total = 0i64;
        for (id, start, end, ..) in &calls {
            let (start, end) = (start.timestamp_micros(), end.timestamp_micros());
            let spans = by_call.remove(id).unwrap_or_default();
            let clamp = |s: &(usize, i64, i64)| (s.1.max(start), s.2.min(end));
            for (category, sum) in sums.iter_mut().enumerate().take(4) {
                *sum += covered(spans.iter().filter(|s| s.0 == category).map(clamp));
            }
            sums[4] += covered(spans.iter().map(clamp));
            total += end - start;
        }
        let n = calls.len() as f64;
        let avg = |micros: i64| micros as f64 / 1000.0 / n;
        let avg_ms = avg(total);
        Ok(TimeBreakdownResponse {
            sampled: calls.len() as i64,
            avg_ms,
            db_ms: avg(sums[0]),
            http_ms: avg(sums[1]),
            cache_ms: avg(sums[2]),
            template_ms: avg(sums[3]),
            app_ms: (avg_ms - avg(sums[4])).max(0.0),
        })
    }

    /// The whole project over the filter's window, against the window of
    /// the same length just before it, and the window's trend.
    ///
    /// Each sample comes back as three numbers and only its duration is
    /// kept, which exact percentiles need: 8 bytes a transaction. Read as
    /// rows of a time, a duration and a status, 4M transactions held 1 GB.
    // Still one duration per transaction of both windows, and reading them
    // is most of the time (1.9 s for 4M, the SQL alone 0.6 s): percentiles
    // computed in the database bound both if a window outgrows that.
    pub async fn overview(
        pool: &DbPool,
        project_id: i32,
        filter: &OverviewFilter,
    ) -> AppResult<TransactionOverviewResponse> {
        let hours = filter.period_hours;
        let sql = format!(
            "SELECT {}, duration_ms, CASE WHEN {FAILED} THEN 1 ELSE 0 END FROM transactions \
             WHERE project_id = $1 AND duration_ms IS NOT NULL \
               AND ($2 IS NULL OR {}) AND {} AND {}",
            epoch("timestamp"),
            in_list("environment", 3),
            filter.kind.condition(),
            since_utc("timestamp", Some(hours * 2))
        );
        let environments = json_list(filter.environment.as_deref());
        let mut rows = sqlx::query_as::<_, (i64, f64, i32)>(sqlx::AssertSqlSafe(&*sql))
            .bind(project_id)
            .bind(environments.as_deref())
            .bind(environments.as_deref())
            .fetch(pool);

        let now = Utc::now().timestamp();
        let start = now - hours * 3600;
        let mut trend = Trend::new(hours, now);
        let mut previous = Window::default();
        while let Some((at, duration, failed)) = rows.try_next().await? {
            if at >= start {
                trend.add(at, duration, failed == 1);
            } else {
                previous.add(duration, failed == 1);
            }
        }
        let (series, current) = trend.finish();
        Ok(TransactionOverviewResponse {
            series,
            current: current.figures(),
            previous: previous.figures(),
        })
    }
}

/// A transaction as the trends read it: when it ended, how long it took
/// and its trace status.
pub(crate) type Sample = (DateTime<Utc>, f64, Option<String>);

/// Samples bucket by bucket over the last `period_hours`, every bucket
/// present, oldest first: how many ran and failed, and their p50 and p95.
pub(crate) fn series(
    rows: &[Sample],
    period_hours: i64,
    now: i64,
) -> Vec<TransactionTimeseriesPoint> {
    let mut trend = Trend::new(period_hours, now);
    for (timestamp, duration, status) in rows {
        trend.add(
            timestamp.timestamp(),
            *duration,
            is_failure(status.as_deref()),
        );
    }
    trend.points()
}

/// The durations and failures of some samples.
#[derive(Default)]
struct Window {
    durations: Vec<f64>,
    failures: i64,
}

impl Window {
    fn add(&mut self, duration: f64, failed: bool) {
        self.durations.push(duration);
        self.failures += i64::from(failed);
    }

    fn sort(&mut self) {
        self.durations.sort_by(f64::total_cmp);
    }

    fn figures(mut self) -> OverviewFigures {
        self.sort();
        let count = self.durations.len() as i64;
        OverviewFigures {
            count,
            failure_rate: if count == 0 {
                0.0
            } else {
                self.failures as f64 / count as f64
            },
            p50_ms: percentile_cont(&self.durations, 0.50),
            p95_ms: percentile_cont(&self.durations, 0.95),
        }
    }
}

/// The samples of the last `period_hours` bucket by bucket, every bucket
/// present.
struct Trend {
    interval: i64,
    now: i64,
    buckets: BTreeMap<i64, Window>,
}

impl Trend {
    fn new(period_hours: i64, now: i64) -> Self {
        let interval = bucket_hours(period_hours) * 3600;
        let mut trend = Self {
            interval,
            now,
            buckets: BTreeMap::new(),
        };
        let mut at = trend.align(now - period_hours * 3600);
        while at <= trend.align(now) {
            trend.buckets.insert(at, Window::default());
            at += interval;
        }
        trend
    }

    fn align(&self, epoch: i64) -> i64 {
        epoch.div_euclid(self.interval) * self.interval
    }

    /// A sample that ended at `epoch` seconds. A clock running ahead still
    /// counts, in the current bucket, as the stats count it.
    fn add(&mut self, epoch: i64, duration: f64, failed: bool) {
        let at = self.align(epoch.min(self.now));
        if let Some(window) = self.buckets.get_mut(&at) {
            window.add(duration, failed);
        }
    }

    /// The trend, oldest bucket first.
    fn points(self) -> Vec<TransactionTimeseriesPoint> {
        self.buckets
            .into_iter()
            .map(|(at, mut window)| point(at, &mut window))
            .collect()
    }

    /// The trend, oldest bucket first, and all its samples.
    fn finish(self) -> (Vec<TransactionTimeseriesPoint>, Window) {
        let total = self.buckets.values().map(|w| w.durations.len()).sum();
        let mut all = Window {
            durations: Vec::with_capacity(total),
            failures: 0,
        };
        let mut points = Vec::with_capacity(self.buckets.len());
        for (at, mut window) in self.buckets {
            points.push(point(at, &mut window));
            all.failures += window.failures;
            all.durations.append(&mut window.durations);
        }
        (points, all)
    }
}

/// One bucket of a trend, its samples sorted.
fn point(at: i64, window: &mut Window) -> TransactionTimeseriesPoint {
    window.sort();
    TransactionTimeseriesPoint {
        bucket: DateTime::from_timestamp(at, 0).unwrap_or_default(),
        count: window.durations.len() as i64,
        failures: window.failures,
        p50_ms: percentile_cont(&window.durations, 0.50),
        p95_ms: percentile_cont(&window.durations, 0.95),
    }
}

/// The latest calls a breakdown is read from: enough for a steady average,
/// few enough that their spans are read in one go.
const BREAKDOWN_SAMPLE: i64 = 500;

/// A span's breakdown category by its op: database, outgoing HTTP, cache,
/// templates; `None` for the rest, which counts as the app's own time.
/// `view.*` is not rendering: Rails names its whole controller action
/// `view.process_action.action_controller`, Django its view `view.render`.
fn span_category(op: Option<&str>) -> Option<usize> {
    let op = op?;
    let is = |prefix: &str| op == prefix || op.starts_with(&format!("{prefix}."));
    if is("db") {
        Some(0)
    } else if is("http") && op != "http.server" {
        Some(1)
    } else if is("cache") {
        Some(2)
    } else if is("template") {
        Some(3)
    } else {
        None
    }
}

/// How long a set of intervals covers, overlaps counted once.
fn covered(intervals: impl Iterator<Item = (i64, i64)>) -> i64 {
    let mut intervals: Vec<_> = intervals.filter(|(s, e)| e > s).collect();
    intervals.sort_unstable();
    let mut total = 0;
    let mut current: Option<(i64, i64)> = None;
    for (s, e) in intervals {
        match current {
            Some((cs, ce)) if s <= ce => current = Some((cs, ce.max(e))),
            _ => {
                if let Some((cs, ce)) = current {
                    total += ce - cs;
                }
                current = Some((s, e));
            }
        }
    }
    total + current.map_or(0, |(s, e)| e - s)
}

/// Which transactions a read counts: all of them, the web requests a
/// server answers, or the background jobs a worker runs.
#[derive(Debug, Default, Clone, Copy, serde::Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum TransactionKind {
    #[default]
    All,
    /// `http.server`, the one op Sentry's backend overview counts as a request.
    Web,
    /// Any `queue.*` op: `queue.process`, `queue.task.celery` and the like.
    Jobs,
}

impl TransactionKind {
    /// Its condition on `op`, as SQL.
    fn condition(self) -> &'static str {
        match self {
            Self::All => "1 = 1",
            Self::Web => "op = 'http.server'",
            Self::Jobs => "op LIKE 'queue.%'",
        }
    }
}

/// What narrows the overview.
#[derive(Debug, Clone)]
pub struct OverviewFilter {
    pub environment: Option<String>,
    pub period_hours: i64,
    pub kind: TransactionKind,
}

/// Builds one group's response from a row whose percentiles were already
/// computed by the database (Postgres path). `p50`/`p95`/`p99` are nullable in
/// the row type only because `percentile_cont` is; the `duration_ms IS NOT
/// NULL` filter means a group that produced a row always has values.
/// A failed sample: a trace status other than the ones Sentry counts as
/// neither a success nor a failure (`ok`, `cancelled`, `unknown`), so the
/// **Failures** figures match Sentry's for the same data. As SQL, [`FAILS`].
fn is_failure(status: Option<&str>) -> bool {
    status.is_some_and(|s| !matches!(s, "ok" | "cancelled" | "unknown"))
}

/// How many samples failed, as an aggregate.
const FAILS: &str = "SUM(CASE WHEN status IS NOT NULL AND status NOT IN ('ok', 'cancelled', 'unknown') THEN 1 ELSE 0 END)";

/// Whether a sample failed, as a condition.
const FAILED: &str = "status IS NOT NULL AND status NOT IN ('ok', 'cancelled', 'unknown')";

/// How the endpoints are ranked.
#[derive(Debug, Default, Clone, Copy, serde::Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum StatsSort {
    /// Most time taken in all, calls times duration.
    #[default]
    TimeSpent,
    /// Most called.
    Count,
    /// Slowest on average.
    Avg,
    /// Most often failing.
    FailureRate,
}

impl StatsSort {
    fn order(self) -> &'static str {
        match self {
            Self::TimeSpent => "SUM(duration_ms)",
            Self::Count => "COUNT(*)",
            Self::Avg => "AVG(duration_ms)",
            Self::FailureRate => {
                "SUM(CASE WHEN status IS NOT NULL AND status NOT IN ('ok', 'cancelled', 'unknown') THEN 1 ELSE 0 END) * 1.0 / COUNT(*)"
            }
        }
    }
}

/// What narrows the endpoint stats.
#[derive(Debug, Default, Clone)]
pub struct StatsFilter {
    pub environment: Option<String>,
    pub period_hours: Option<i64>,
    /// Keeps the endpoints whose name contains it, ignoring case.
    pub query: Option<String>,
    pub sort: StatsSort,
    pub order: crate::pagination::SortOrder,
    pub kind: TransactionKind,
}

impl StatsFilter {
    /// The condition after `project_id = $1`, binding `$2..=$5`: the
    /// environments ([`Self::environments`]) twice and [`Self::like`] twice.
    fn condition(&self) -> String {
        format!(
            "duration_ms IS NOT NULL AND ($2 IS NULL OR {}) \
             AND ($4 IS NULL OR LOWER(transaction_name) LIKE $5 ESCAPE '\\') AND {} AND {}",
            in_list("environment", 3),
            since_utc("timestamp", self.period_hours),
            self.kind.condition()
        )
    }

    /// The environments, comma-separated, as the JSON list `in_list` binds.
    fn environments(&self) -> Option<String> {
        json_list(self.environment.as_deref())
    }

    /// The query as a LIKE pattern, its own `%`, `_` and `\` taken literally.
    fn like(&self) -> Option<String> {
        like_pattern(self.query.as_deref())
    }
}

/// Continuous percentile over a pre-sorted slice (linear interpolation between
/// closest ranks), matching Postgres `percentile_cont`. `p` is in [0.0, 1.0].
///
/// `pub(crate)` so other services needing the same dual-backend-portable
/// percentile math (e.g. `services::span`) can reuse it instead of
/// re-deriving it.
pub(crate) fn percentile_cont(sorted: &[f64], p: f64) -> f64 {
    match sorted.len() {
        0 => 0.0,
        1 => sorted[0],
        n => {
            let rank = p * (n - 1) as f64;
            let lo = rank.floor() as usize;
            let hi = rank.ceil() as usize;
            if lo == hi {
                sorted[lo]
            } else {
                let frac = rank - lo as f64;
                sorted[lo] + (sorted[hi] - sorted[lo]) * frac
            }
        }
    }
}

#[cfg(all(test, not(feature = "postgres")))]
mod tests {
    /// A migrated database that was never analyzed, as a new install's is,
    /// reads a transaction's spans through their own index.
    #[tokio::test]
    async fn a_transactions_spans_are_read_through_its_index_without_statistics() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        crate::db::run_migrations(&pool).await.unwrap();
        let rows: Vec<(i64, i64, i64, String)> = sqlx::query_as(concat!(
            "EXPLAIN QUERY PLAN SELECT data ",
            spans_of_transaction!()
        ))
        .fetch_all(&pool)
        .await
        .unwrap();
        let plan: Vec<String> = rows.into_iter().map(|r| r.3).collect();
        assert!(
            plan.iter().any(|p| p.contains("idx_spans_transaction ")),
            "{plan:?}"
        );
    }

    /// And a segment's through its trace's, where the planner's own choice
    /// without statistics is not known to be it.
    #[tokio::test]
    async fn a_segments_spans_are_read_through_its_traces_index() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        crate::db::run_migrations(&pool).await.unwrap();
        let rows: Vec<(i64, i64, i64, String)> = sqlx::query_as(concat!(
            "EXPLAIN QUERY PLAN SELECT data ",
            spans_of_segment!()
        ))
        .fetch_all(&pool)
        .await
        .unwrap();
        let plan: Vec<String> = rows.into_iter().map(|r| r.3).collect();
        assert!(
            plan.iter()
                .any(|p| p.contains("idx_spans_project_trace (project_id=? AND trace_id=?)")),
            "{plan:?}"
        );
    }
}
