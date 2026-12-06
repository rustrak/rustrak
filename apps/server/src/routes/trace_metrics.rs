use actix_web::{HttpResponse, web};

use crate::auth::ApiActor;
use crate::db::DbPool;
use crate::error::AppResult;
use crate::models::rbac::{Action, Resource};
use crate::models::trace_metric::{
    MetricAggregate as Aggregate, MetricSampleSort, MetricType as Type,
};
#[cfg(feature = "openapi")]
use crate::models::trace_metric::{
    MetricAggregates, MetricSample, MetricSummary, MetricTimeseries, MetricType, MetricsOverview,
};
use crate::pagination::OffsetPaginatedResponse;
use crate::services::trace_metric::{MetricFilters, MetricKey, TraceMetricService, parse_query};

#[cfg(feature = "openapi")]
use utoipa::OpenApi;

/// The window and environment every metrics read takes.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::IntoParams))]
pub struct ListMetricsQuery {
    /// Only this window (`24h`, `7d`...); the last 90 days if absent.
    pub period: Option<String>,
    /// Only the samples sent from this environment.
    pub environment: Option<String>,
}

/// One metric's aggregate over time, or over the whole window.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::IntoParams))]
pub struct MetricTimeseriesQuery {
    /// The metric's name.
    pub name: String,
    /// The metric's type.
    #[serde(rename = "type")]
    #[cfg_attr(feature = "openapi", param(value_type = MetricType))]
    #[schemars(description = "The metric's type: counter, gauge or distribution")]
    pub metric_type: String,
    /// The metric's unit, `none` for samples sent without one; any unit if
    /// absent.
    pub unit: Option<String>,
    /// How the samples are folded, one or more, comma separated: each its
    /// own series on a timeseries, its own value in an aggregates row. `sum`, `per_second` or
    /// `per_minute` for a counter; `min`, `max`, `avg`, `sum`, `count` or the
    /// rates for a gauge; any of those or `p50`...`p99` for a distribution.
    pub aggregate: String,
    /// An attribute to split the series by, keeping the values with most
    /// samples: five series in all, one value at least per aggregate, on a
    /// timeseries; fifty rows in the aggregates.
    pub group_by: Option<String>,
    /// `key:value` attribute filters, space separated, all of which must hold.
    pub query: Option<String>,
    /// Only this window (`24h`, `7d`...); the last 90 days if absent.
    pub period: Option<String>,
    /// Only the samples sent from this environment.
    pub environment: Option<String>,
}

/// One metric's attribute keys.
#[derive(Debug, serde::Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::IntoParams))]
pub struct MetricAttributesQuery {
    /// The metric's name.
    pub name: String,
    /// The metric's type.
    #[serde(rename = "type")]
    #[cfg_attr(feature = "openapi", param(value_type = MetricType))]
    pub metric_type: String,
    /// The metric's unit, `none` for samples sent without one; any unit if
    /// absent.
    pub unit: Option<String>,
    /// `key:value` attribute filters, space separated, all of which must hold.
    pub query: Option<String>,
    /// Only this window (`24h`, `7d`...); the last 90 days if absent.
    pub period: Option<String>,
    /// Only the samples sent from this environment.
    pub environment: Option<String>,
}

/// One metric's samples.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::IntoParams))]
pub struct MetricSamplesQuery {
    /// The metric's name.
    pub name: String,
    /// The metric's type.
    #[serde(rename = "type")]
    #[cfg_attr(feature = "openapi", param(value_type = MetricType))]
    #[schemars(description = "The metric's type: counter, gauge or distribution")]
    pub metric_type: String,
    /// The metric's unit, `none` for samples sent without one; any unit if
    /// absent.
    pub unit: Option<String>,
    /// `key:value` attribute filters, space separated, all of which must hold.
    pub query: Option<String>,
    /// Only this window (`24h`, `7d`...); the last 90 days if absent.
    pub period: Option<String>,
    /// Only the samples sent from this environment.
    pub environment: Option<String>,
    /// Page number (1-indexed, default: 1)
    #[serde(default = "crate::pagination::default_page")]
    #[cfg_attr(feature = "openapi", param(minimum = 1))]
    pub page: i64,
    /// Items per page (default: 20, max: 100)
    #[serde(default = "crate::pagination::default_per_page")]
    #[cfg_attr(feature = "openapi", param(minimum = 1, maximum = 100))]
    pub per_page: i64,
    /// The samples' order: `-timestamp` (newest first, the default),
    /// `timestamp`, `-value` or `value`.
    #[serde(default)]
    pub sort: MetricSampleSort,
}

fn filters(
    period: Option<&str>,
    environment: Option<&str>,
    query: Option<&str>,
) -> AppResult<MetricFilters> {
    Ok(MetricFilters {
        period_hours: crate::routes::period::window_hours(period),
        environment: environment.filter(|e| !e.is_empty()).map(str::to_owned),
        attributes: parse_query(query)?,
        between: None,
    })
}

fn metric(name: &str, metric_type: &str, unit: Option<&str>) -> AppResult<MetricKey> {
    Ok(MetricKey {
        name: name.to_owned(),
        metric_type: Type::parse(metric_type)?,
        unit: unit.filter(|u| !u.is_empty()).map(str::to_owned),
    })
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/metrics",
    operation_id = "metrics.list",
    tag = "Metrics",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ListMetricsQuery,
    ),
    responses(
        (status = 200, description = "The metrics, by name then type", body = Vec<MetricSummary>),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Lists the application metrics a project sent in the window, each with
/// its type, unit, sample count and latest sample.
pub async fn list_metrics(
    pool: web::Data<DbPool>,
    path: web::Path<i32>,
    query: web::Query<ListMetricsQuery>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();
    actor.require(Resource::Metrics, Action::Read, Some(project_id))?;
    let filters = filters(query.period.as_deref(), query.environment.as_deref(), None)?;
    let metrics = TraceMetricService::list(pool.get_ref(), project_id, &filters).await?;
    Ok(HttpResponse::Ok().json(metrics))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/metrics/timeseries",
    operation_id = "metrics.timeseries",
    tag = "Metrics",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        MetricTimeseriesQuery,
    ),
    responses(
        (status = 200, description = "The aggregate bucket by bucket", body = MetricTimeseries),
        (status = 400, description = "Unknown type, an aggregate the type has not, or a malformed query", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Aggregates one metric over time, optionally split by an attribute.
pub async fn get_metric_timeseries(
    pool: web::Data<DbPool>,
    path: web::Path<i32>,
    query: web::Query<MetricTimeseriesQuery>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();
    actor.require(Resource::Metrics, Action::Read, Some(project_id))?;
    let metric = metric(&query.name, &query.metric_type, query.unit.as_deref())?;
    let aggregates = Aggregate::parse_list(&query.aggregate, metric.metric_type)?;
    let filters = filters(
        query.period.as_deref(),
        query.environment.as_deref(),
        query.query.as_deref(),
    )?;
    let group_by = query.group_by.as_deref().filter(|g| !g.is_empty());
    let series = TraceMetricService::timeseries(
        pool.get_ref(),
        project_id,
        &metric,
        &aggregates,
        group_by,
        &filters,
    )
    .await?;
    Ok(HttpResponse::Ok().json(series))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/metrics/aggregates",
    operation_id = "metrics.aggregates",
    tag = "Metrics",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        MetricTimeseriesQuery,
    ),
    responses(
        (status = 200, description = "The aggregates over the window, per group", body = MetricAggregates),
        (status = 400, description = "Unknown type, an aggregate the type has not, or a malformed query", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Aggregates one metric over the whole window, optionally one row per value
/// of an attribute.
pub async fn get_metric_aggregates(
    pool: web::Data<DbPool>,
    path: web::Path<i32>,
    query: web::Query<MetricTimeseriesQuery>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();
    actor.require(Resource::Metrics, Action::Read, Some(project_id))?;
    let metric = metric(&query.name, &query.metric_type, query.unit.as_deref())?;
    let aggregates = Aggregate::parse_list(&query.aggregate, metric.metric_type)?;
    let filters = filters(
        query.period.as_deref(),
        query.environment.as_deref(),
        query.query.as_deref(),
    )?;
    let group_by = query.group_by.as_deref().filter(|g| !g.is_empty());
    let rows = TraceMetricService::aggregates(
        pool.get_ref(),
        project_id,
        &metric,
        &aggregates,
        group_by,
        &filters,
    )
    .await?;
    Ok(HttpResponse::Ok().json(rows))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/metrics/samples",
    operation_id = "metrics.samples",
    tag = "Metrics",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        MetricSamplesQuery,
    ),
    responses(
        (status = 200, description = "Paginated samples, newest first unless sorted otherwise", body = inline(crate::pagination::OffsetPaginatedResponse<MetricSample>)),
        (status = 400, description = "Unknown type or sort, or a malformed query", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Lists one metric's samples, newest first unless sorted otherwise, each with the trace it was
/// recorded in.
pub async fn list_metric_samples(
    pool: web::Data<DbPool>,
    path: web::Path<i32>,
    query: web::Query<MetricSamplesQuery>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();
    actor.require(Resource::Metrics, Action::Read, Some(project_id))?;
    let metric = metric(&query.name, &query.metric_type, query.unit.as_deref())?;
    let filters = filters(
        query.period.as_deref(),
        query.environment.as_deref(),
        query.query.as_deref(),
    )?;
    let page = query.page.max(1);
    let per_page = crate::pagination::per_page(query.per_page)?;
    let (samples, total) = TraceMetricService::samples(
        pool.get_ref(),
        project_id,
        &metric,
        &filters,
        query.sort,
        page,
        per_page,
    )
    .await?;
    Ok(HttpResponse::Ok().json(OffsetPaginatedResponse::new(samples, total, page, per_page)))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/metrics/attributes",
    operation_id = "metrics.attributes",
    tag = "Metrics",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        MetricAttributesQuery,
    ),
    responses(
        (status = 200, description = "Attribute keys, sorted", body = Vec<String>),
        (status = 400, description = "Unknown type or a malformed query", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Lists the attribute keys one metric's latest samples carry, the ones it
/// can be grouped or filtered by.
pub async fn list_metric_attributes(
    pool: web::Data<DbPool>,
    path: web::Path<i32>,
    query: web::Query<MetricAttributesQuery>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();
    actor.require(Resource::Metrics, Action::Read, Some(project_id))?;
    let metric = metric(&query.name, &query.metric_type, query.unit.as_deref())?;
    let filters = filters(
        query.period.as_deref(),
        query.environment.as_deref(),
        query.query.as_deref(),
    )?;
    let keys =
        TraceMetricService::attributes(pool.get_ref(), project_id, &metric, &filters).await?;
    Ok(HttpResponse::Ok().json(keys))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/metrics/overview",
    operation_id = "metrics.overview",
    tag = "Metrics",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ListMetricsQuery,
    ),
    responses(
        (status = 200, description = "The window against the one before, samples per bucket by type and per metric", body = MetricsOverview),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Summarizes a project's metrics over the window: how many metrics and
/// samples against the window before, samples per bucket by type, and each
/// metric's samples per bucket.
pub async fn get_metrics_overview(
    pool: web::Data<DbPool>,
    path: web::Path<i32>,
    query: web::Query<ListMetricsQuery>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();
    actor.require(Resource::Metrics, Action::Read, Some(project_id))?;
    let filters = filters(query.period.as_deref(), query.environment.as_deref(), None)?;
    let overview = TraceMetricService::overview(pool.get_ref(), project_id, &filters).await?;
    Ok(HttpResponse::Ok().json(overview))
}

#[cfg(feature = "openapi")]
#[derive(OpenApi)]
#[openapi(paths(
    get_metrics_overview,
    list_metrics,
    get_metric_timeseries,
    get_metric_aggregates,
    list_metric_samples,
    list_metric_attributes
))]
pub struct MetricsApi;

pub fn configure_project(cfg: &mut web::ServiceConfig) {
    cfg.route("/metrics", web::get().to(list_metrics))
        .route("/metrics/overview", web::get().to(get_metrics_overview))
        .route("/metrics/timeseries", web::get().to(get_metric_timeseries))
        .route("/metrics/aggregates", web::get().to(get_metric_aggregates))
        .route("/metrics/samples", web::get().to(list_metric_samples))
        .route("/metrics/attributes", web::get().to(list_metric_attributes));
}
