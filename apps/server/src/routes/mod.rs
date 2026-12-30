pub mod agents;
pub mod alerts;
pub mod auth;
pub mod dashboard;
pub mod events;
pub mod gitea;
pub mod github;
pub mod gitlab;
pub mod health;
pub mod ingest;
pub mod invitations;
pub mod issues;
pub mod logs;
pub mod mcp;
pub mod members;
pub mod metric_monitors;
pub mod metrics;
pub mod monitors;
pub mod oauth;
pub mod period;
pub mod plugins;
pub mod projects;
pub mod releases;
pub mod replays;
mod repository;
pub mod roles;
pub mod saved_views;
pub mod schedules;
pub mod sentry_api;
pub mod sessions;
pub mod sidebar;
pub mod sourcemaps;
pub mod spans;
pub mod stats;
pub mod storage;
pub mod team;
pub mod telemetry;
pub mod tokens;
pub mod trace_metrics;
pub mod traces;
pub mod transactions;
pub mod two_factor;
pub mod uptime;
pub mod web_vitals;

use actix_web::web;

/// Every API route. A project's routes share the one
/// `/api/projects/{project_id}` scope and register plain resources in it, so
/// no module can shadow another's paths whatever the order.
pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.configure(health::configure)
        .configure(metrics::configure)
        .configure(mcp::configure)
        .configure(oauth::configure)
        .configure(auth::configure)
        .configure(projects::configure)
        .configure(issues::configure)
        .configure(tokens::configure)
        .configure(team::configure)
        .configure(invitations::configure)
        .configure(roles::configure)
        .configure(saved_views::configure)
        .configure(sidebar::configure)
        .configure(alerts::configure)
        .configure(gitea::configure)
        .configure(github::configure)
        .configure(gitlab::configure)
        .configure(releases::configure)
        .configure(schedules::configure)
        .configure(sourcemaps::configure)
        .configure(sentry_api::configure)
        .configure(storage::configure)
        .configure(telemetry::configure)
        .configure(ingest::configure)
        .configure(plugins::configure)
        .service(
            web::scope("/api/projects/{project_id}")
                .configure(projects::configure_project)
                .configure(agents::configure_project)
                .configure(alerts::configure_project)
                .configure(events::configure_project)
                .configure(gitea::configure_project)
                .configure(github::configure_project)
                .configure(gitlab::configure_project)
                .configure(issues::configure_project)
                .configure(logs::configure_project)
                .configure(metric_monitors::configure_project)
                .configure(members::configure_project)
                .configure(saved_views::configure_project)
                .configure(monitors::configure_project)
                .configure(uptime::configure_project)
                .configure(plugins::configure_project)
                .configure(releases::configure_project)
                .configure(replays::configure_project)
                .configure(sessions::configure_project)
                .configure(spans::configure_project)
                .configure(stats::configure_project)
                .configure(trace_metrics::configure_project)
                .configure(traces::configure_project)
                .configure(transactions::configure_project)
                .configure(web_vitals::configure_project),
        );
}
