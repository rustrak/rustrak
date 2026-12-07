use actix_web::web;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;

use super::{RustrakMcp, reply};
use crate::routes::traces;

/// A project and one of its traces.
#[derive(Deserialize, JsonSchema)]
pub(super) struct TraceArgs {
    /// Project ID
    project_id: i32,
    /// The trace's id, 32 hex digits
    trace_id: String,
}

#[tool_router(router = trace_tools, vis = "pub(super)")]
impl RustrakMcp {
    #[tool(
        description = "Count what a Rustrak project stored for one trace: its errors, logs, spans and application metrics, to know where to look next from a metric sample, a log or a span. A count the token cannot read comes back null.",
        annotations(read_only_hint = true)
    )]
    async fn get_trace_summary(&self, Parameters(a): Parameters<TraceArgs>) -> CallToolResult {
        reply(async {
            traces::get_trace_summary(
                self.pool(),
                web::Path::from((a.project_id, a.trace_id)),
                self.actor(),
            )
            .await
        })
        .await
    }
}
