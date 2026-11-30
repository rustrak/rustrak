use actix_web::{web, HttpResponse};

use crate::auth::ApiActor;
use crate::db::DbPool;
use crate::error::{AppError, AppResult};
use crate::models::rbac::{Action, Resource};
use crate::pagination::OffsetPaginatedResponse;
use crate::services::performance::{PerformanceFilter, PerformanceService, SlowQuerySort};
use crate::services::transaction::TransactionKind;

/// The slice the performance overview reads.
#[derive(Debug, serde::Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::IntoParams))]
pub struct PerformanceQuery {
    /// Only these environments, comma-separated.
    pub environment: Option<String>,
    /// Only this window (`24h`, `7d`, `14d`...): 90 days at most, and 90 days
    /// if absent.
    pub period: Option<String>,
    /// Only web requests or only background jobs (`queue.*`); both when
    /// absent.
    #[cfg_attr(feature = "openapi", param(inline))]
    pub kind: Option<TransactionKind>,
}

impl PerformanceQuery {
    fn filter(&self) -> PerformanceFilter {
        PerformanceFilter {
            kind: self.kind,
            ..filter_of(&self.environment, &self.period)
        }
    }
}

/// Query parameters for the slow queries list (offset-based).
#[derive(Debug, serde::Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::IntoParams))]
pub struct SlowQueriesQuery {
    /// Page number (1-indexed, default: 1)
    #[serde(default = "crate::pagination::default_page")]
    #[cfg_attr(feature = "openapi", param(minimum = 1))]
    pub page: i64,
    /// Items per page (default: 20, max: 100)
    #[serde(default = "crate::pagination::default_per_page")]
    #[cfg_attr(feature = "openapi", param(minimum = 1, maximum = 100))]
    pub per_page: i64,
    /// Only these environments, comma-separated.
    pub environment: Option<String>,
    /// Only this window (`24h`, `7d`, `14d`...): 90 days at most, and 90 days
    /// if absent.
    pub period: Option<String>,
    /// Only the statements whose shape contains this, ignoring case.
    pub query: Option<String>,
    /// How to rank them; most database time in all by default.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", param(inline))]
    pub sort: SlowQuerySort,
}

/// The slice one statement's page reads.
#[derive(Debug, serde::Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::IntoParams))]
pub struct SlowQueryQuery {
    /// Only these environments, comma-separated.
    pub environment: Option<String>,
    /// Only this window (`24h`, `7d`, `14d`...): 90 days at most, and 90 days
    /// if absent.
    pub period: Option<String>,
}

/// A window's filter from the parts every read takes.
fn filter_of(environment: &Option<String>, period: &Option<String>) -> PerformanceFilter {
    PerformanceFilter {
        environment: environment.clone(),
        period_hours: crate::routes::period::window_hours(period.as_deref()),
        ..Default::default()
    }
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/performance",
    operation_id = "performance.getOverview",
    tag = "Performance",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        PerformanceQuery,
    ),
    responses(
        (status = 200, description = "The window's throughput, p50, p95 and failures, the previous window's, and the trend", body = crate::models::performance::PerformanceOverview),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Returns the project's transactions over the window at a glance: how many
/// ran, their p50 and p95, how many failed, the same for the window of the
/// same length before it when it fits in the 90 days read, and the trend
/// bucket by bucket.
pub async fn get_overview(
    pool: web::Data<DbPool>,
    path: web::Path<i32>,
    query: web::Query<PerformanceQuery>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();
    actor.require(Resource::Performance, Action::Read, Some(project_id))?;
    let overview =
        PerformanceService::overview(pool.get_ref(), project_id, &query.filter()).await?;
    Ok(HttpResponse::Ok().json(overview))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/performance/breakdown",
    operation_id = "performance.getBreakdown",
    tag = "Performance",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        PerformanceQuery,
    ),
    responses(
        (status = 200, description = "The transactions' time by category over the window and per bucket", body = crate::models::performance::TimeBreakdown),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Returns where the transactions' time goes over the window and bucket by
/// bucket: database, outgoing HTTP, cache, template rendering and the rest,
/// measured on a sample of up to 2000 transactions (`sampled` of `count`).
pub async fn get_breakdown(
    pool: web::Data<DbPool>,
    path: web::Path<i32>,
    query: web::Query<PerformanceQuery>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();
    actor.require(Resource::Performance, Action::Read, Some(project_id))?;
    let breakdown =
        PerformanceService::breakdown(pool.get_ref(), project_id, &query.filter()).await?;
    Ok(HttpResponse::Ok().json(breakdown))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/performance/queries",
    operation_id = "performance.listQueries",
    tag = "Performance",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        SlowQueriesQuery,
    ),
    responses(
        (status = 200, description = "Database statements by shape, the most database time first unless `sort` asks otherwise", body = inline(crate::pagination::OffsetPaginatedResponse<crate::models::performance::SlowQuery>)),
        (status = 400, description = "Invalid `per_page`", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Returns the database statements of the window grouped by shape (the same
/// SQL with different values is one), with their calls, time, mean, slowest
/// call and share of all database time, ranked by `sort`.
pub async fn list_queries(
    pool: web::Data<DbPool>,
    path: web::Path<i32>,
    query: web::Query<SlowQueriesQuery>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();
    actor.require(Resource::Performance, Action::Read, Some(project_id))?;
    let page = query.page.max(1);
    let per_page = crate::pagination::per_page(query.per_page)?;
    let filter = PerformanceFilter {
        query: query.query.clone(),
        sort: query.sort,
        ..filter_of(&query.environment, &query.period)
    };
    let (queries, total) =
        PerformanceService::queries(pool.get_ref(), project_id, &filter, page, per_page).await?;
    Ok(HttpResponse::Ok().json(OffsetPaginatedResponse::new(queries, total, page, per_page)))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/performance/queries/{query_id}",
    operation_id = "performance.getQuery",
    tag = "Performance",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("query_id" = String, Path, description = "The statement shape's id, as the list gives it"),
        SlowQueryQuery,
    ),
    responses(
        (status = 200, description = "The statement's figures, a sample, its trend, where it runs and its slowest calls", body = crate::models::performance::SlowQueryDetail),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "No call of it in the window", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Returns one database statement shape over the window: its figures with
/// p50 and p95, the slowest call's statement, its trend, the endpoints and
/// jobs it runs in and its slowest calls with their transactions.
pub async fn get_query(
    pool: web::Data<DbPool>,
    path: web::Path<(i32, String)>,
    query: web::Query<SlowQueryQuery>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let (project_id, query_id) = path.into_inner();
    actor.require(Resource::Performance, Action::Read, Some(project_id))?;
    let detail = PerformanceService::query(
        pool.get_ref(),
        project_id,
        &query_id,
        &filter_of(&query.environment, &query.period),
    )
    .await?
    .ok_or_else(|| AppError::NotFound(format!("No call of query {query_id} in the window")))?;
    Ok(HttpResponse::Ok().json(detail))
}

pub fn configure_project(cfg: &mut web::ServiceConfig) {
    cfg.route("/performance", web::get().to(get_overview))
        .route("/performance/breakdown", web::get().to(get_breakdown))
        .route("/performance/queries", web::get().to(list_queries))
        .route("/performance/queries/{query_id}", web::get().to(get_query));
}
