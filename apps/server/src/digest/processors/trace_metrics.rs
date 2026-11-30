use super::ProcessorCtx;
use crate::error::AppResult;
use crate::models::trace_metric::{Arrival, TraceMetricContainer};
use crate::protocol::{clamp, clamp_opt};
use bytes::Bytes;
use sha1::{Digest as _, Sha1};
use uuid::Uuid;

/// Processor for application metrics (Sentry "trace_metric" item type).
///
/// Expands the item container into one `trace_metrics` row per sample, the
/// way [`super::LogsProcessor`] stores logs: Relay's `TraceMetricsProcessor`
/// without PII scrubbing, user agent inference and attribute renames, which
/// Rustrak does for no item type yet.
pub struct TraceMetricsProcessor;

/// Rows per INSERT: 14 binds each, far under SQLite's and Postgres's limits.
const ROWS_PER_INSERT: usize = 256;

impl TraceMetricsProcessor {
    pub async fn process(&self, work: Bytes, ctx: &ProcessorCtx) -> AppResult<()> {
        self.process_sent(work, ctx, None).await
    }

    /// [`Self::process`] for an envelope whose `sent_at` header is known, so
    /// a device clock that is off is corrected as Relay does.
    pub async fn process_sent(
        &self,
        work: Bytes,
        ctx: &ProcessorCtx,
        sent_at: Option<chrono::DateTime<chrono::Utc>>,
    ) -> AppResult<()> {
        let arrival = Arrival {
            received_at: ctx.ingested_at,
            sent_at,
            client_ip: ctx.remote_addr.clone(),
        };
        let metrics = TraceMetricContainer::parse_arrived(&work, &arrival)?;
        if metrics.is_empty() {
            return Ok(());
        }

        // All or nothing, as for logs.
        let mut tx = ctx.pool.begin().await?;
        let container_hash = hex::encode(Sha1::digest(&work));

        let mut metrics = metrics.into_iter().enumerate().peekable();
        while metrics.peek().is_some() {
            let mut query = sqlx::QueryBuilder::new(
                "INSERT INTO trace_metrics (
                    id, project_id, dedupe_key,
                    trace_id, span_id,
                    name, metric_type, unit, value, attributes, environment,
                    timestamp, ingested_at, weight
                ) ",
            );
            query.push_values(
                metrics.by_ref().take(ROWS_PER_INSERT),
                |mut row, (index, metric)| {
                    let environment = super::logs::environment(&metric.attributes);
                    row.push_bind(Uuid::new_v4())
                        .push_bind(ctx.project_id)
                        .push_bind(format!("{container_hash}:{}:{index}", ctx.event_id))
                        .push_bind(clamp(&metric.trace_id, 64))
                        .push_bind(clamp_opt(metric.span_id, 32))
                        .push_bind(metric.name)
                        .push_bind(metric.metric_type.as_str())
                        .push_bind(metric.unit)
                        .push_bind(metric.value)
                        .push_bind(metric.attributes)
                        .push_bind(environment)
                        .push_bind(metric.timestamp)
                        .push_bind(ctx.ingested_at)
                        .push_bind(metric.weight);
                },
            );
            query.push(
                " ON CONFLICT (project_id, dedupe_key) WHERE dedupe_key IS NOT NULL DO NOTHING",
            );
            query.build().persistent(false).execute(&mut *tx).await?;
        }

        tx.commit().await?;
        Ok(())
    }
}
