use super::ProcessorCtx;
use crate::db::DbPool;
use crate::db::payload::{Column, Encoder, NO_DATA};
use crate::error::{AppError, AppResult};
use crate::models::SpanColumns;
use crate::protocol::{clamp_opt, extract_timestamp, infer_span_op, is_stale};
use crate::services::gen_ai::{GenAiColumns, extract_gen_ai_columns, is_ai_span};
use crate::services::query_shape::group_of;
use crate::services::span_description::hex_id;
use crate::services::web_vitals::{PageVitals, Targets, Vital, reports_vitals, span_browser};
use bytes::Bytes;
use chrono::{DateTime, DurationRound, TimeDelta, Utc};
use uuid::Uuid;

pub struct SpanProcessor;

/// One row of the `spans` table, whichever producer it came from: a
/// standalone span item, a v2 container entry, or a transaction's child.
pub(crate) struct SpanRow {
    pub transaction_id: Option<Uuid>,
    pub span_id: Option<String>,
    pub trace_id: Option<String>,
    pub start_timestamp: Option<DateTime<Utc>>,
    pub timestamp: Option<DateTime<Utc>>,
    pub duration_ms: Option<f64>,
    pub exclusive_time_ms: Option<f64>,
    pub op: Option<String>,
    pub gen_ai: GenAiColumns,
    pub parent_span_id: Option<String>,
    pub description: Option<String>,
    /// The stored copy this span's description is read from, when it is not
    /// in `description` (see `services::span_description`).
    pub description_id: Option<i64>,
    /// The query's shape, for a database span (`services::query_shape`).
    pub query_shape: Option<String>,
    pub status: Option<String>,
    pub segment_id: Option<String>,
    pub is_segment: bool,
    pub platform: Option<String>,
    pub release: Option<String>,
    pub environment: Option<String>,
    pub tags: Option<serde_json::Value>,
    pub data: serde_json::Value,
}

impl SpanRow {
    /// The row of one span object, from its own fields only: a producer that
    /// knows more (a transaction's id, trace and scope) sets it afterwards.
    /// `data` keeps only what the columns do not ([`SpanColumns::compact`]);
    /// `position` is the span's index in its transaction's `spans`.
    pub(crate) fn from_span(mut span: serde_json::Value, position: usize) -> Self {
        // To the nearest microsecond, which both backends keep: a float the
        // SDK wrote as `.123456` parses to the f64 just below or above it,
        // and `epoch_to_utc` truncates `.12345588` to `.123455`.
        let micros = |key| {
            extract_timestamp(&span, key)
                .map(|t| t.duration_round(TimeDelta::microseconds(1)).unwrap_or(t))
        };
        let start_timestamp = micros("start_timestamp");
        let timestamp = micros("timestamp");
        let duration_ms = match (start_timestamp, timestamp) {
            (Some(st), Some(ts)) => (ts - st)
                .num_microseconds()
                .map(|us| (us as f64 / 1000.0).max(0.0)),
            _ => None,
        };
        // Relay's span `op` max_chars is 128.
        let op = text(&span, "op", 128);
        // gen_ai.* normalization + cost, on the span's own `data` attributes
        // bag. Mutates it in place, so it runs before `span` moves into `data`.
        let gen_ai = match span.get_mut("data") {
            Some(span_data) => extract_gen_ai_columns(span_data, op.as_deref()),
            None => GenAiColumns::default(),
        };
        let columns = SpanColumns {
            span_id: text(&span, "span_id", 32),
            parent_span_id: text(&span, "parent_span_id", 32),
            op,
            description: span
                .get("description")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            status: text(&span, "status", 32),
            segment_id: text(&span, "segment_id", 32),
            start_timestamp,
            timestamp,
            // Relay's exclusive_time is already in milliseconds.
            exclusive_time_ms: span.get("exclusive_time").and_then(|v| v.as_f64()),
            // The spec promises an object; anything else is dropped.
            tags: span.get("tags").filter(|t| t.is_object()).cloned(),
        };
        let query_shape = crate::services::query_shape::of_span(
            columns.op.as_deref(),
            columns.description.as_deref(),
            // `db.system` is the older name of `db.system.name`.
            span.get("data")
                .and_then(|d| d.get("db.system").or_else(|| d.get("db.system.name")))
                .and_then(|v| v.as_str()),
        );
        let trace_id = text(&span, "trace_id", 64);
        let is_segment = span
            .get("is_segment")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let platform = text(&span, "platform", 64);
        let release = text(&span, "release", 200);
        let environment = text(&span, "environment", 64);
        let data = columns.compact(span, position);
        let SpanColumns {
            span_id,
            parent_span_id,
            op,
            description,
            status,
            segment_id,
            start_timestamp,
            timestamp,
            exclusive_time_ms,
            tags,
        } = columns;
        Self {
            transaction_id: None,
            span_id,
            trace_id,
            start_timestamp,
            timestamp,
            duration_ms,
            exclusive_time_ms,
            op,
            gen_ai,
            parent_span_id,
            description,
            description_id: None,
            query_shape,
            status,
            segment_id,
            is_segment,
            platform,
            release,
            environment,
            tags,
            data,
        }
    }
}

impl SpanRow {
    /// An AI span, by what the span itself says: the test [`encode_span_rows`]
    /// leaves them out by when a project has agents off.
    pub(crate) fn is_ai(&self) -> bool {
        self.gen_ai.operation_type.is_some()
            || is_ai_span(&serde_json::Value::Null, self.op.as_deref())
    }

    /// Reads the description from its stored copy instead of this row.
    pub(crate) fn refer_to(&mut self, description_id: i64) {
        self.description = None;
        self.description_id = Some(description_id);
    }
}

/// Rows per INSERT. A span is 35 binds, so 256 stays well under both SQLite's
/// 32,766 and Postgres's 65,535 bind limits.
const SPAN_ROWS_PER_INSERT: usize = 256;

/// The rows to insert, each with its payload compressed, before the write's
/// transaction begins: nothing is read or compressed under SQLite's write
/// lock.
///
/// With `keep_ai_spans` false -- the project turned agents off -- every AI
/// span is left out here, the one place all three span producers go
/// through, and the rest of the trace is stored as usual.
pub(crate) async fn encode_span_rows(
    pool: &DbPool,
    project_id: i32,
    keep_ai_spans: bool,
    mut rows: Vec<SpanRow>,
) -> AppResult<Vec<(SpanRow, Vec<u8>)>> {
    // An AI span by its attributes, or by its `op` alone when it came
    // without a `data` bag: the same test Relay applies (`is_ai_span`).
    // Before anything of a span is stored, its description included.
    rows.retain(|row| keep_ai_spans || !row.is_ai());
    crate::services::span_description::intern(pool, project_id, &mut rows).await?;
    crate::services::query_shape::remember(pool, project_id, &rows).await?;
    let encoder = Encoder::current(pool, Column::Spans).await?;
    let mut compressor = encoder.compressor();
    Ok(rows
        .into_iter()
        .map(|row| {
            let payload = compressor.encode(row.data.to_string().as_bytes());
            (row, payload)
        })
        .collect())
}

/// Inserts `rows`, as [`encode_span_rows`] made them, with one multi-row
/// INSERT per [`SPAN_ROWS_PER_INSERT`], inside the caller's transaction.
/// One statement per span was one database
/// round trip per span, on the ingest path the SDK waits on: a transaction
/// with 1,000 spans spent most of its time there.
///
/// A standalone span already stored under the same trace and span id is
/// skipped, which makes an SDK retry a no-op. The conflict target is a partial
/// index on `transaction_id IS NULL`, so a transaction's children never match.
pub(crate) async fn insert_span_rows(
    conn: &mut <crate::db::Db as sqlx::Database>::Connection,
    project_id: i32,
    rows: Vec<(SpanRow, Vec<u8>)>,
) -> AppResult<()> {
    let mut rows = rows.into_iter().peekable();
    while rows.peek().is_some() {
        let mut query = sqlx::QueryBuilder::new(
            r#"INSERT INTO spans (
                id, transaction_id, project_id,
                span_id, trace_id, parent_span_id,
                op, description, description_id, query_group, status,
                start_timestamp, timestamp, duration_ms, exclusive_time_ms,
                is_segment, segment_id, parent_span_id_int, segment_id_int,
                platform, release, environment,
                tags, data, payload,
                gen_ai_operation_type, gen_ai_agent_name,
                gen_ai_request_model, gen_ai_response_model,
                gen_ai_tool_name, gen_ai_conversation_id,
                gen_ai_usage_input_tokens, gen_ai_usage_output_tokens, gen_ai_usage_total_tokens,
                gen_ai_usage_cached_input_tokens, gen_ai_usage_reasoning_output_tokens
            ) "#,
        );
        query.push_values(
            rows.by_ref().take(SPAN_ROWS_PER_INSERT),
            |mut row, (span, payload)| {
                // An id of the usual form is kept as its 8 bytes, and not
                // as text as well.
                let parent = span.parent_span_id.as_deref().and_then(hex_id);
                let segment = span.segment_id.as_deref().and_then(hex_id);
                row.push_bind(Uuid::new_v4())
                    .push_bind(span.transaction_id)
                    .push_bind(project_id)
                    .push_bind(span.span_id)
                    .push_bind(span.trace_id)
                    .push_bind(span.parent_span_id.filter(|_| parent.is_none()))
                    .push_bind(span.op)
                    .push_bind(span.description)
                    .push_bind(span.description_id)
                    .push_bind(span.query_shape.as_deref().map(group_of))
                    .push_bind(span.status)
                    .push_bind(span.start_timestamp)
                    .push_bind(span.timestamp)
                    .push_bind(span.duration_ms)
                    .push_bind(span.exclusive_time_ms)
                    .push_bind(span.is_segment)
                    .push_bind(span.segment_id.filter(|_| segment.is_none()))
                    .push_bind(parent)
                    .push_bind(segment)
                    .push_bind(span.platform)
                    .push_bind(span.release)
                    .push_bind(span.environment)
                    .push_bind(span.tags.map(sqlx::types::Json))
                    .push_bind(NO_DATA)
                    .push_bind(payload)
                    .push_bind(span.gen_ai.operation_type)
                    .push_bind(span.gen_ai.agent_name)
                    .push_bind(span.gen_ai.request_model)
                    .push_bind(span.gen_ai.response_model)
                    .push_bind(span.gen_ai.tool_name)
                    .push_bind(span.gen_ai.conversation_id)
                    .push_bind(span.gen_ai.usage_input_tokens)
                    .push_bind(span.gen_ai.usage_output_tokens)
                    .push_bind(span.gen_ai.usage_total_tokens)
                    .push_bind(span.gen_ai.usage_cached_input_tokens)
                    .push_bind(span.gen_ai.usage_reasoning_output_tokens);
            },
        );
        query.push(
            " ON CONFLICT (project_id, trace_id, span_id)
                WHERE transaction_id IS NULL
                  AND trace_id IS NOT NULL
                  AND span_id IS NOT NULL DO NOTHING",
        );
        query.build().persistent(false).execute(&mut *conn).await?;
    }
    Ok(())
}

/// A string field cut to its VARCHAR column, which Postgres enforces.
pub(crate) fn text(data: &serde_json::Value, key: &str, max_chars: usize) -> Option<String> {
    clamp_opt(
        data.get(key).and_then(|v| v.as_str()).map(str::to_string),
        max_chars,
    )
}

/// Bound parsed-span memory while batching.
const SPAN_BATCH_CHUNK: usize = 64;

impl SpanProcessor {
    /// Parses and validates one standalone span payload (Relay's legacy
    /// "span" schema — one flat span object per envelope item).
    fn parse_item(
        work: &[u8],
        scrub: &crate::ingest::scrub::Scrub,
    ) -> AppResult<(SpanRow, Option<PageVitals>)> {
        let mut data: serde_json::Value = serde_json::from_slice(work)
            .map_err(|e| AppError::Validation(format!("Invalid span JSON: {e}")))?;
        scrub.value(crate::pii::Item::Span, &mut data);

        // span_id and trace_id are required for a standalone span to be
        // accepted.
        for key in ["span_id", "trace_id"] {
            if data
                .get(key)
                .and_then(|v| v.as_str())
                .is_none_or(str::is_empty)
            {
                return Err(AppError::Validation(format!("span missing {key}")));
            }
        }

        // Relay turns a span item into a v2 span, whose attributes are its
        // `data`, then its `tags`, without the empty values and with `kind`
        // as `sentry.kind` (relay-spans/src/v1_to_v2.rs). With no `op`, or an
        // empty one, a `sentry.op` among them is the op, and without that one
        // is inferred. After the checks above, so `data` is an object.
        if data["op"].as_str().is_none_or(str::is_empty) {
            let attribute = |name: &str| {
                let filled =
                    |value: &&serde_json::Value| !value.is_null() && value.as_str() != Some("");
                let top = (name == "sentry.kind").then(|| data.get("kind")).flatten();
                top.filter(filled)
                    .or_else(|| data.get("data")?.get(name).filter(filled))
                    .or_else(|| data.get("tags")?.get(name).filter(filled))
            };
            let op = match attribute("sentry.op") {
                Some(op) => op.as_str().map(str::to_string),
                None => Some(infer_span_op(attribute)),
            };
            if let Some(op) = op {
                data["op"] = op.into();
            }
        }

        // Relay's `TimestampProcessor` removes a span from before 1970.
        if is_stale(&data, "start_timestamp") || is_stale(&data, "timestamp") {
            return Err(AppError::Validation(
                "span timestamp is before 1970".to_string(),
            ));
        }

        // Both timestamps are required — Relay's `validate_standalone_span`
        // rejects the span outright when either is absent.
        let start_timestamp = extract_timestamp(&data, "start_timestamp")
            .ok_or_else(|| AppError::Validation("span missing start_timestamp".to_string()))?;
        let timestamp = extract_timestamp(&data, "timestamp")
            .ok_or_else(|| AppError::Validation("span missing timestamp".to_string()))?;

        // Mirrors Relay's DiscardReason::Timestamp.
        if start_timestamp > timestamp {
            return Err(AppError::Validation(
                "span start_timestamp is after timestamp".to_string(),
            ));
        }

        let vitals = Self::vitals(&data, timestamp);
        Ok((SpanRow::from_span(data, 0), vitals))
    }

    /// The INP of an interaction's span, or the LCP or CLS of a page's span
    /// when the SDK sends those on their own, for the page in `transaction`.
    fn vitals(span: &serde_json::Value, timestamp: DateTime<Utc>) -> Option<PageVitals> {
        let op = span["op"].as_str()?;
        if !reports_vitals(op) {
            return None;
        }
        let interaction = op
            .starts_with("ui.interaction.")
            .then(|| span["description"].as_str())
            .flatten();
        let attributes = &span["data"];
        let attribute = |name: &str| attributes[name].as_str().map(str::to_string);
        Some(PageVitals {
            page: attributes["transaction"].as_str()?.to_string(),
            browser: span_browser(attributes),
            environment: attribute("environment"),
            release: attribute("release"),
            trace_id: span["trace_id"].as_str().map(str::to_string),
            span_id: span["span_id"].as_str()?.to_string(),
            // A standalone LCP or CLS names its page load; an interaction
            // is none.
            pageload_span_id: attribute("sentry.pageload.span_id"),
            transaction_id: None,
            timestamp,
            vitals: Vital::from_measurements(&span["measurements"]),
            targets: Targets::read(attributes, "", interaction),
            url: None,
            connection: attribute("effectiveConnectionType"),
        })
    }

    /// Writes one chunk in one transaction.
    async fn insert_all(
        &self,
        ctx: &ProcessorCtx,
        parsed: Vec<(SpanRow, Option<PageVitals>)>,
    ) -> AppResult<()> {
        let (spans, vitals): (Vec<_>, Vec<_>) = parsed.into_iter().unzip();
        let rows = encode_span_rows(&ctx.pool, ctx.project_id, ctx.keep_ai_spans, spans).await?;
        let mut tx = ctx.pool.begin().await?;
        insert_span_rows(&mut tx, ctx.project_id, rows).await?;
        for vitals in vitals.iter().flatten() {
            vitals.insert(&mut tx, ctx.project_id).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Writes items in transactions of at most [`SPAN_BATCH_CHUNK`],
    /// interleaving parse and write so only one chunk's trees are alive;
    /// malformed items are skipped (the old per-item tolerance).
    pub async fn process_batch(&self, items: Vec<Bytes>, ctx: &ProcessorCtx) -> AppResult<()> {
        let mut chunk = Vec::with_capacity(SPAN_BATCH_CHUNK);
        for work in items {
            match Self::parse_item(&work, &ctx.scrub) {
                Ok(item) => {
                    chunk.push(item);
                    if chunk.len() == SPAN_BATCH_CHUNK {
                        self.insert_all(ctx, std::mem::take(&mut chunk)).await?;
                    }
                }
                Err(e) => log::warn!("span item rejected: {e:?}"),
            }
        }
        if !chunk.is_empty() {
            self.insert_all(ctx, chunk).await?;
        }
        Ok(())
    }
}

impl SpanProcessor {
    /// Stores a standalone span payload into `spans` with
    /// `transaction_id = NULL`. Mirrors `TransactionProcessor::insert_span`'s
    /// column extraction so both producers write a consistent row shape.
    /// Single items share the batched write path.
    pub async fn process(&self, work: Bytes, ctx: &ProcessorCtx) -> AppResult<()> {
        let item = Self::parse_item(&work, &ctx.scrub)?;
        self.insert_all(ctx, vec![item]).await
    }
}

#[cfg(test)]
mod tests {
    use super::SpanProcessor;

    #[test]
    fn parse_item_validates_shape() {
        assert!(SpanProcessor::parse_item(br#"{}"#, &Default::default()).is_err());
        assert!(
            SpanProcessor::parse_item(
                br#"{"span_id":"s","trace_id":"t","start_timestamp":1.0,"timestamp":2.0}"#,
                &Default::default()
            )
            .is_ok()
        );
    }

    #[test]
    fn parse_item_drops_non_object_tags() {
        let span = |tags: &str| {
            let item = format!(
                r#"{{"span_id":"s","trace_id":"t","start_timestamp":1.0,"timestamp":2.0,"tags":{tags}}}"#
            );
            SpanProcessor::parse_item(item.as_bytes(), &Default::default())
                .unwrap()
                .0
                .tags
        };
        assert_eq!(span(r#"[["k","v"]]"#), None);
        assert_eq!(span(r#"{"k":"v"}"#), Some(serde_json::json!({"k": "v"})));
    }
}
