use actix_web::{HttpResponse, web};
use serde::Serialize;

use crate::auth::ApiActor;
use crate::db::DbPool;
use crate::error::AppResult;
use crate::models::rbac::{Action, Resource};

/// What a project stored for one trace, each count `null` when the caller
/// cannot read that data.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TraceSummary {
    /// Error events sent in the trace, of those stored since trace ids were
    /// indexed: older ones are not counted.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub errors: Option<i64>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub logs: Option<i64>,
    /// Stored spans. A transaction's own root span is one only when it is
    /// an AI agent's root, which is stored as a span too.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub spans: Option<i64>,
    /// Metric samples.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub metrics: Option<i64>,
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/traces/{trace_id}/summary",
    operation_id = "traces.summary",
    tag = "Traces",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("trace_id" = String, Path, description = "Trace ID"),
    ),
    responses(
        (status = 200, description = "The trace's counts", body = TraceSummary),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Counts the errors, logs, spans and metrics a project stored for one trace.
pub async fn get_trace_summary(
    pool: web::Data<DbPool>,
    path: web::Path<(i32, String)>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let (project_id, trace_id) = path.into_inner();
    // Seeing the project is the only permission it needs; each count needs its own.
    actor.require(Resource::Project, Action::Read, Some(project_id))?;
    let count = |resource: Resource, from: &'static str| {
        let (pool, trace_id) = (pool.clone(), trace_id.clone());
        let allowed = actor.access.can(resource, Action::Read, Some(project_id));
        async move {
            if !allowed {
                return Ok::<_, crate::error::AppError>(None);
            }
            let mut qb = sqlx::QueryBuilder::<crate::db::Db>::new(format!(
                "SELECT COUNT(*) FROM {from} WHERE project_id = "
            ));
            qb.push_bind(project_id);
            qb.push(" AND trace_id = ");
            qb.push_bind(trace_id);
            let n: i64 = qb.build_query_scalar().fetch_one(pool.get_ref()).await?;
            Ok(Some(n))
        }
    };
    let summary = TraceSummary {
        errors: count(
            Resource::Issues,
            "(SELECT project_id, trace_id FROM events WHERE event_type = 'error') AS e",
        )
        .await?,
        logs: count(Resource::Logs, "logs").await?,
        spans: count(Resource::Performance, "spans").await?,
        metrics: count(Resource::Metrics, "trace_metrics").await?,
    };
    Ok(HttpResponse::Ok().json(summary))
}

pub fn configure_project(cfg: &mut web::ServiceConfig) {
    cfg.route(
        "/traces/{trace_id}/summary",
        web::get().to(get_trace_summary),
    );
}
