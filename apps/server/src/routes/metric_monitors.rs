use actix_web::{HttpResponse, web};
use uuid::Uuid;

use crate::auth::ApiActor;
use crate::db::DbPool;
use crate::error::AppResult;
#[cfg(feature = "openapi")]
use crate::models::metric_monitor::MetricMonitor;
use crate::models::metric_monitor::MetricMonitorInput;
use crate::models::rbac::{Action, Resource};
use crate::services::metric_monitor::MetricMonitorService;

#[cfg(feature = "openapi")]
use utoipa::OpenApi;

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/metric-monitors",
    operation_id = "metricMonitors.list",
    tag = "Metric monitors",
    params(("project_id" = i32, Path, description = "Project ID")),
    responses(
        (status = 200, description = "The project's metric monitors, by name", body = Vec<MetricMonitor>),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Lists a project's metric monitors, each with where it stood at its last
/// evaluation.
pub async fn list_metric_monitors(
    pool: web::Data<DbPool>,
    path: web::Path<i32>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();
    actor.require(Resource::Monitors, Action::Read, Some(project_id))?;
    // A monitor reads its metric and shows its value.
    actor.require(Resource::Metrics, Action::Read, Some(project_id))?;
    let monitors = MetricMonitorService::list(pool.get_ref(), project_id).await?;
    Ok(HttpResponse::Ok().json(monitors))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/metric-monitors/{monitor_id}",
    operation_id = "metricMonitors.get",
    tag = "Metric monitors",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("monitor_id" = Uuid, Path, description = "Metric monitor ID"),
    ),
    responses(
        (status = 200, description = "The metric monitor", body = MetricMonitor),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Returns one metric monitor.
pub async fn get_metric_monitor(
    pool: web::Data<DbPool>,
    path: web::Path<(i32, Uuid)>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let (project_id, id) = path.into_inner();
    actor.require(Resource::Monitors, Action::Read, Some(project_id))?;
    // A monitor reads its metric and shows its value.
    actor.require(Resource::Metrics, Action::Read, Some(project_id))?;
    let monitor = MetricMonitorService::get(pool.get_ref(), project_id, id).await?;
    Ok(HttpResponse::Ok().json(monitor))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/api/projects/{project_id}/metric-monitors",
    operation_id = "metricMonitors.create",
    tag = "Metric monitors",
    params(("project_id" = i32, Path, description = "Project ID")),
    request_body = MetricMonitorInput,
    responses(
        (status = 201, description = "The monitor, evaluated from the next minute", body = MetricMonitor),
        (status = 400, description = "A field the evaluator could not run", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Creates a metric monitor: a threshold on a metric query, read over its
/// window, every minute for a short one and up to every 15 for a day.
/// Crossing it opens an issue.
pub async fn create_metric_monitor(
    pool: web::Data<DbPool>,
    path: web::Path<i32>,
    // Before the body: an anonymous caller is a 401, not a 400 on its JSON.
    actor: ApiActor,
    body: web::Json<MetricMonitorInput>,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();
    actor.require(Resource::Monitors, Action::Create, Some(project_id))?;
    // A monitor reads its metric and shows its value.
    actor.require(Resource::Metrics, Action::Read, Some(project_id))?;
    let input = body.into_inner().validate()?;
    // An owner may name any project; one that is not there is not found.
    crate::services::ProjectService::get_by_id(pool.get_ref(), project_id).await?;
    let monitor = MetricMonitorService::create(pool.get_ref(), project_id, input).await?;
    Ok(HttpResponse::Created().json(monitor))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    put,
    path = "/api/projects/{project_id}/metric-monitors/{monitor_id}",
    operation_id = "metricMonitors.update",
    tag = "Metric monitors",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("monitor_id" = Uuid, Path, description = "Metric monitor ID"),
    ),
    request_body = MetricMonitorInput,
    responses(
        (status = 200, description = "The monitor as it now is", body = MetricMonitor),
        (status = 400, description = "A field the evaluator could not run", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Replaces a metric monitor's query and rule. Where it stands is kept until
/// its next evaluation.
pub async fn update_metric_monitor(
    pool: web::Data<DbPool>,
    path: web::Path<(i32, Uuid)>,
    // Before the body: an anonymous caller is a 401, not a 400 on its JSON.
    actor: ApiActor,
    body: web::Json<MetricMonitorInput>,
) -> AppResult<HttpResponse> {
    let (project_id, id) = path.into_inner();
    actor.require(Resource::Monitors, Action::Update, Some(project_id))?;
    // A monitor reads its metric and shows its value.
    actor.require(Resource::Metrics, Action::Read, Some(project_id))?;
    let input = body.into_inner().validate()?;
    let monitor = MetricMonitorService::update(pool.get_ref(), project_id, id, input).await?;
    Ok(HttpResponse::Ok().json(monitor))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    delete,
    path = "/api/projects/{project_id}/metric-monitors/{monitor_id}",
    operation_id = "metricMonitors.delete",
    tag = "Metric monitors",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("monitor_id" = Uuid, Path, description = "Metric monitor ID"),
    ),
    responses(
        (status = 204, description = "Deleted; its issue stays"),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Deletes a metric monitor. The issue its breaches opened stays.
pub async fn delete_metric_monitor(
    pool: web::Data<DbPool>,
    path: web::Path<(i32, Uuid)>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let (project_id, id) = path.into_inner();
    actor.require(Resource::Monitors, Action::Delete, Some(project_id))?;
    // A monitor reads its metric and shows its value.
    actor.require(Resource::Metrics, Action::Read, Some(project_id))?;
    MetricMonitorService::delete(pool.get_ref(), project_id, id).await?;
    Ok(HttpResponse::NoContent().finish())
}

#[cfg(feature = "openapi")]
#[derive(OpenApi)]
#[openapi(paths(
    list_metric_monitors,
    get_metric_monitor,
    create_metric_monitor,
    update_metric_monitor,
    delete_metric_monitor
))]
pub struct MetricMonitorsApi;

pub fn configure_project(cfg: &mut web::ServiceConfig) {
    cfg.route("/metric-monitors", web::get().to(list_metric_monitors))
        .route("/metric-monitors", web::post().to(create_metric_monitor))
        .route(
            "/metric-monitors/{monitor_id}",
            web::get().to(get_metric_monitor),
        )
        .route(
            "/metric-monitors/{monitor_id}",
            web::put().to(update_metric_monitor),
        )
        .route(
            "/metric-monitors/{monitor_id}",
            web::delete().to(delete_metric_monitor),
        );
}
