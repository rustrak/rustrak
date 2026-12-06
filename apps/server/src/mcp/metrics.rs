use actix_web::web;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{tool, tool_router};

use super::{InProject, RustrakMcp, reply};
use crate::routes::trace_metrics;

#[tool_router(router = metric_tools, vis = "pub(super)")]
impl RustrakMcp {
    #[tool(
        description = "List the application metrics a Rustrak project sends (Sentry metrics: counters, gauges and distributions), each with its type, unit, sample count in the window and latest sample. Use it to find a metric's exact name and type before querying it. Optional window like 24h (default 90 days) and environment.",
        annotations(read_only_hint = true)
    )]
    async fn list_metrics(
        &self,
        Parameters(a): Parameters<InProject<trace_metrics::ListMetricsQuery>>,
    ) -> CallToolResult {
        reply(async {
            trace_metrics::list_metrics(
                self.pool(),
                web::Path::from(a.project_id),
                web::Query(a.rest),
                self.actor(),
            )
            .await
        })
        .await
    }

    #[tool(
        description = "Aggregate one application metric over time, bucket by bucket. name and type (counter, gauge, distribution) identify the metric. aggregate is one or more, comma separated, each its own series: sum, per_second or per_minute for a counter; min, max, avg, sum, count, per_second or per_minute for a gauge; any of those plus p50, p75, p90, p95, p99 for a distribution. group_by splits it by an attribute (the values with most samples, five series in all, one value at least per aggregate); query filters by attributes as space-separated key:value pairs.",
        annotations(read_only_hint = true)
    )]
    async fn get_metric_timeseries(
        &self,
        Parameters(a): Parameters<InProject<trace_metrics::MetricTimeseriesQuery>>,
    ) -> CallToolResult {
        reply(async {
            trace_metrics::get_metric_timeseries(
                self.pool(),
                web::Path::from(a.project_id),
                web::Query(a.rest),
                self.actor(),
            )
            .await
        })
        .await
    }

    #[tool(
        description = "List the samples of one application metric, newest first or sorted by value or time (sort: -timestamp, timestamp, -value, value), each with its value, attributes and the trace_id/span_id it was recorded in, to jump from a spike to the traces behind it. Same name, type, query, period and environment as get_metric_timeseries, with offset pagination.",
        annotations(read_only_hint = true)
    )]
    async fn list_metric_samples(
        &self,
        Parameters(a): Parameters<InProject<trace_metrics::MetricSamplesQuery>>,
    ) -> CallToolResult {
        reply(async {
            trace_metrics::list_metric_samples(
                self.pool(),
                web::Path::from(a.project_id),
                web::Query(a.rest),
                self.actor(),
            )
            .await
        })
        .await
    }

    #[tool(
        description = "Summarize a Rustrak project's application metrics over a window: how many metrics and samples it holds against the window just before, samples per bucket by type (counter, gauge, distribution), and each metric's samples per bucket, to see which metric got busy or went quiet. Optional window like 24h (default 90 days) and environment.",
        annotations(read_only_hint = true)
    )]
    async fn get_metrics_overview(
        &self,
        Parameters(a): Parameters<InProject<trace_metrics::ListMetricsQuery>>,
    ) -> CallToolResult {
        reply(async {
            trace_metrics::get_metrics_overview(
                self.pool(),
                web::Path::from(a.project_id),
                web::Query(a.rest),
                self.actor(),
            )
            .await
        })
        .await
    }

    #[tool(
        description = "Fold one application metric over the whole window into one value per aggregate: the figures behind a chart, or with group_by a table of the attribute's values (up to 50, most samples first), each with every aggregate. Same name, type, unit, aggregate, group_by, query, period and environment as get_metric_timeseries.",
        annotations(read_only_hint = true)
    )]
    async fn get_metric_aggregates(
        &self,
        Parameters(a): Parameters<InProject<trace_metrics::MetricTimeseriesQuery>>,
    ) -> CallToolResult {
        reply(async {
            trace_metrics::get_metric_aggregates(
                self.pool(),
                web::Path::from(a.project_id),
                web::Query(a.rest),
                self.actor(),
            )
            .await
        })
        .await
    }
}
