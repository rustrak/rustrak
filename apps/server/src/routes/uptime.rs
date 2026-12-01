use actix_web::{web, HttpResponse};
use uuid::Uuid;

use crate::auth::ApiActor;
use crate::db::DbPool;
use crate::error::AppResult;
use crate::models::rbac::{Action, Resource};
use crate::models::uptime::{CreateUptimeMonitor, UpdateUptimeMonitor};
#[cfg(feature = "openapi")]
use crate::models::uptime::{UptimeCheckResponse, UptimeMonitorResponse};
use crate::pagination::OffsetPaginatedResponse;
use crate::services::uptime::UptimeService;

/// Query parameters for listing a monitor's checks.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::IntoParams))]
pub struct ListChecksQuery {
    /// Page number (1-indexed, default: 1)
    #[serde(default = "crate::pagination::default_page")]
    pub page: i64,
    /// Items per page (default: 50, max: 100)
    #[serde(default = "default_per_page")]
    #[cfg_attr(feature = "openapi", param(minimum = 1, maximum = 100))]
    pub per_page: i64,
}

fn default_per_page() -> i64 {
    50
}

#[cfg(feature = "openapi")]
use utoipa::OpenApi;

/// Lists a project's uptime monitors.
#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/uptime",
    operation_id = "uptime.list",
    tag = "Uptime",
    params(("project_id" = i32, Path, description = "Project ID")),
    responses(
        (status = 200, description = "Every uptime monitor of the project", body = Vec<UptimeMonitorResponse>),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Lacks the uptime permission", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn list_uptime_monitors(
    pool: web::Data<DbPool>,
    path: web::Path<i32>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();
    actor.require(Resource::Uptime, Action::Read, Some(project_id))?;
    let monitors = UptimeService::list(&pool, project_id).await?;
    Ok(HttpResponse::Ok().json(monitors))
}

/// Creates an uptime monitor in a project.
#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/api/projects/{project_id}/uptime",
    operation_id = "uptime.create",
    tag = "Uptime",
    params(("project_id" = i32, Path, description = "Project ID")),
    request_body = CreateUptimeMonitor,
    responses(
        (status = 201, description = "Created", body = UptimeMonitorResponse),
        (status = 400, description = "Invalid name, environment or config", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Lacks the uptime permission", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn create_uptime_monitor(
    pool: web::Data<DbPool>,
    path: web::Path<i32>,
    body: AppResult<web::Json<CreateUptimeMonitor>>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();
    actor.require(Resource::Uptime, Action::Create, Some(project_id))?;
    let monitor = UptimeService::create(&pool, project_id, body?.into_inner()).await?;
    Ok(HttpResponse::Created().json(monitor))
}

/// Gets one uptime monitor.
#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/uptime/{monitor_id}",
    operation_id = "uptime.get",
    tag = "Uptime",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("monitor_id" = Uuid, Path, description = "Uptime monitor ID"),
    ),
    responses(
        (status = 200, description = "The monitor", body = UptimeMonitorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Lacks the uptime permission", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn get_uptime_monitor(
    pool: web::Data<DbPool>,
    path: web::Path<(i32, Uuid)>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let (project_id, id) = path.into_inner();
    actor.require(Resource::Uptime, Action::Read, Some(project_id))?;
    let monitor = UptimeService::get(&pool, project_id, id).await?;
    Ok(HttpResponse::Ok().json(monitor))
}

/// Updates an uptime monitor.
#[cfg_attr(feature = "openapi", utoipa::path(
    put,
    path = "/api/projects/{project_id}/uptime/{monitor_id}",
    operation_id = "uptime.update",
    tag = "Uptime",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("monitor_id" = Uuid, Path, description = "Uptime monitor ID"),
    ),
    request_body = UpdateUptimeMonitor,
    responses(
        (status = 200, description = "Updated", body = UptimeMonitorResponse),
        (status = 400, description = "Invalid name, environment or config", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Lacks the uptime permission", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn update_uptime_monitor(
    pool: web::Data<DbPool>,
    path: web::Path<(i32, Uuid)>,
    body: AppResult<web::Json<UpdateUptimeMonitor>>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let (project_id, id) = path.into_inner();
    actor.require(Resource::Uptime, Action::Update, Some(project_id))?;
    let monitor = UptimeService::update(&pool, project_id, id, body?.into_inner()).await?;
    Ok(HttpResponse::Ok().json(monitor))
}

/// Deletes an uptime monitor and its checks.
#[cfg_attr(feature = "openapi", utoipa::path(
    delete,
    path = "/api/projects/{project_id}/uptime/{monitor_id}",
    operation_id = "uptime.delete",
    tag = "Uptime",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("monitor_id" = Uuid, Path, description = "Uptime monitor ID"),
    ),
    responses(
        (status = 204, description = "Deleted with its checks; its issues stay"),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Lacks the uptime permission", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn delete_uptime_monitor(
    pool: web::Data<DbPool>,
    path: web::Path<(i32, Uuid)>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let (project_id, id) = path.into_inner();
    actor.require(Resource::Uptime, Action::Delete, Some(project_id))?;
    UptimeService::delete(&pool, project_id, id).await?;
    Ok(HttpResponse::NoContent().finish())
}

/// Lists an uptime monitor's checks, newest first.
#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/uptime/{monitor_id}/checks",
    operation_id = "uptime.listChecks",
    tag = "Uptime",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("monitor_id" = Uuid, Path, description = "Uptime monitor ID"),
        ListChecksQuery,
    ),
    responses(
        (status = 200, description = "Checks, newest first", body = inline(crate::pagination::OffsetPaginatedResponse<UptimeCheckResponse>)),
        (status = 400, description = "per_page out of range", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Lacks the uptime permission", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn list_uptime_checks(
    pool: web::Data<DbPool>,
    path: web::Path<(i32, Uuid)>,
    query: web::Query<ListChecksQuery>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let (project_id, id) = path.into_inner();
    actor.require(Resource::Uptime, Action::Read, Some(project_id))?;
    let page = query.page.max(1);
    let per_page = crate::pagination::per_page(query.per_page)?;
    let (items, total) = UptimeService::list_checks(&pool, project_id, id, page, per_page).await?;
    Ok(HttpResponse::Ok().json(OffsetPaginatedResponse::new(items, total, page, per_page)))
}

#[cfg(feature = "openapi")]
#[derive(OpenApi)]
#[openapi(paths(
    list_uptime_monitors,
    create_uptime_monitor,
    get_uptime_monitor,
    update_uptime_monitor,
    delete_uptime_monitor,
    list_uptime_checks
))]
pub struct UptimeApi;

pub fn configure_project(cfg: &mut web::ServiceConfig) {
    cfg.route("/uptime", web::get().to(list_uptime_monitors))
        .route("/uptime", web::post().to(create_uptime_monitor))
        .route("/uptime/{monitor_id}", web::get().to(get_uptime_monitor))
        .route("/uptime/{monitor_id}", web::put().to(update_uptime_monitor))
        .route(
            "/uptime/{monitor_id}",
            web::delete().to(delete_uptime_monitor),
        )
        .route(
            "/uptime/{monitor_id}/checks",
            web::get().to(list_uptime_checks),
        );
}
