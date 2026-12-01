use actix_web::web;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::schemars::{self, JsonSchema};
use rmcp::{tool, tool_router};
use serde::Deserialize;
use uuid::Uuid;

use super::{done, reply, InProject, ProjectArgs, RustrakMcp};
use crate::models::uptime::{CreateUptimeMonitor, UpdateUptimeMonitor};
use crate::routes::uptime;

#[derive(Deserialize, JsonSchema)]
pub struct UptimeMonitorArgs {
    /// Project ID
    project_id: i32,
    /// Uptime monitor ID
    monitor_id: Uuid,
}

impl UptimeMonitorArgs {
    fn path(&self) -> web::Path<(i32, Uuid)> {
        web::Path::from((self.project_id, self.monitor_id))
    }
}

/// An uptime monitor and the handler's own query or body for it.
#[derive(Deserialize, JsonSchema)]
pub struct OnUptimeMonitor<T> {
    #[serde(flatten)]
    monitor: UptimeMonitorArgs,
    #[serde(flatten)]
    rest: T,
}

#[tool_router(router = uptime_tools, vis = "pub(super)")]
impl RustrakMcp {
    #[tool(
        description = "List the uptime monitors of a project (Sentry Uptime Monitoring): each URL Rustrak requests on an interval, with its config (header values masked), whether it is active or disabled, and its uptime_status: the monitor's health (failed after downtime_threshold failed checks in a row, ok again after recovery_threshold successful ones), not the state of its issue.",
        annotations(read_only_hint = true)
    )]
    async fn list_uptime_monitors(&self, Parameters(a): Parameters<ProjectArgs>) -> CallToolResult {
        reply(uptime::list_uptime_monitors(
            self.pool(),
            web::Path::from(a.project_id),
            self.actor(),
        ))
        .await
    }

    #[tool(
        description = "Get one uptime monitor: its URL, method, interval, timeout, thresholds, uptime_status and when it was last and will next be checked.",
        annotations(read_only_hint = true)
    )]
    async fn get_uptime_monitor(
        &self,
        Parameters(a): Parameters<UptimeMonitorArgs>,
    ) -> CallToolResult {
        reply(uptime::get_uptime_monitor(
            self.pool(),
            a.path(),
            self.actor(),
        ))
        .await
    }

    #[tool(
        description = "List the checks of an uptime monitor, newest first: status (success or failure), the reason a check failed (timeout, dns_error, tls_error, connection_error, redirect_error or failure for a non-2xx answer), the HTTP status code, duration and trace_id.",
        annotations(read_only_hint = true)
    )]
    async fn list_uptime_checks(
        &self,
        Parameters(a): Parameters<OnUptimeMonitor<uptime::ListChecksQuery>>,
    ) -> CallToolResult {
        reply(async {
            uptime::list_uptime_checks(
                self.pool(),
                a.monitor.path(),
                web::Query(a.rest),
                self.actor(),
            )
            .await
        })
        .await
    }

    #[tool(
        description = "Create an uptime monitor: Rustrak requests the URL every interval_seconds (60, 300, 600, 1200, 1800 or 3600) and opens an issue after downtime_threshold consecutive failures (default 3), resolving it after recovery_threshold successes (default 1). url, interval_seconds and timeout_ms are required.",
        annotations(destructive_hint = false)
    )]
    async fn create_uptime_monitor(
        &self,
        Parameters(a): Parameters<InProject<CreateUptimeMonitor>>,
    ) -> CallToolResult {
        reply(async {
            uptime::create_uptime_monitor(
                self.pool(),
                web::Path::from(a.project_id),
                Ok(web::Json(a.rest)),
                self.actor(),
            )
            .await
        })
        .await
    }

    #[tool(
        description = "Rename, reconfigure, disable or enable an uptime monitor. Config fields left out keep their value; a header value sent as \"****\" keeps the stored one. A disabled monitor runs no checks.",
        annotations(destructive_hint = false)
    )]
    async fn update_uptime_monitor(
        &self,
        Parameters(a): Parameters<OnUptimeMonitor<UpdateUptimeMonitor>>,
    ) -> CallToolResult {
        reply(async {
            uptime::update_uptime_monitor(
                self.pool(),
                a.monitor.path(),
                Ok(web::Json(a.rest)),
                self.actor(),
            )
            .await
        })
        .await
    }

    #[tool(
        description = "Permanently delete an uptime monitor and its checks. The issues it opened stay.",
        annotations(destructive_hint = true)
    )]
    async fn delete_uptime_monitor(
        &self,
        Parameters(a): Parameters<UptimeMonitorArgs>,
    ) -> CallToolResult {
        done(
            uptime::delete_uptime_monitor(self.pool(), a.path(), self.actor()),
            format!("Uptime monitor {} deleted.", a.monitor_id),
        )
        .await
    }
}
