//! Session replays: `/api/projects/{project_id}/replays`.

use actix_web::http::header;
use actix_web::{HttpRequest, HttpResponse, web};

use crate::auth::ApiActor;
use crate::db::DbPool;
use crate::digest::processors::Processors;
use crate::error::{AppError, AppResult};
use crate::models::rbac::{Action, Resource};
use crate::pagination::{OffsetPaginatedResponse, ReplaySort, SortOrder};
use crate::services::replay::{ReplayFilter, ReplayService};

/// Query parameters for ranking a project's dead-click elements.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::IntoParams))]
pub struct SelectorsQuery {
    /// Page number (1-indexed, default: 1)
    #[serde(default = "crate::pagination::default_page")]
    #[cfg_attr(feature = "openapi", param(minimum = 1))]
    pub page: i64,

    /// Items per page (default: 20, max: 100)
    #[serde(default = "crate::pagination::default_per_page")]
    #[cfg_attr(feature = "openapi", param(minimum = 1, maximum = 100))]
    pub per_page: i64,
}

/// Query parameters for listing replays.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::IntoParams))]
pub struct ListReplaysQuery {
    /// Page number (1-indexed, default: 1)
    #[serde(default = "crate::pagination::default_page")]
    #[cfg_attr(feature = "openapi", param(minimum = 1))]
    pub page: i64,

    /// Items per page (default: 20, max: 100)
    #[serde(default = "crate::pagination::default_per_page")]
    #[cfg_attr(feature = "openapi", param(minimum = 1, maximum = 100))]
    pub per_page: i64,

    /// Only the replays that recorded an error of this issue.
    pub issue_id: Option<uuid::Uuid>,

    /// What to sort by (default: started_at)
    #[serde(default)]
    pub sort: ReplaySort,

    /// Sort order: asc or desc (default: desc)
    #[serde(default)]
    pub order: SortOrder,

    /// Text in any URL the replay went through, its user or its tags; or its
    /// id.
    pub query: Option<String>,

    /// Only the replays with a dead click on this element.
    pub selector: Option<String>,

    /// Only the replays that had any of these, comma-separated: `errors`,
    /// `dead_clicks`, `rage_clicks`.
    pub has: Option<String>,

    /// Browsers to keep, comma-separated (`Chrome,Firefox`).
    pub browser: Option<String>,

    /// Operating systems to keep, comma-separated.
    pub os: Option<String>,

    /// Environments to keep, comma-separated.
    pub environment: Option<String>,

    /// Releases to keep, comma-separated.
    pub release: Option<String>,

    /// Only the replays with at least this many seconds.
    pub duration_min: Option<i64>,

    /// Only the replays with at most this many seconds.
    pub duration_max: Option<i64>,

    /// Only the replays with at least this many errors.
    pub errors_min: Option<i64>,

    /// Only the replays with at most this many errors.
    pub errors_max: Option<i64>,

    /// Only the replays with at least this many dead clicks.
    pub dead_clicks_min: Option<i64>,

    /// Only the replays with at most this many dead clicks.
    pub dead_clicks_max: Option<i64>,

    /// Only the replays with at least this many rage clicks.
    pub rage_clicks_min: Option<i64>,

    /// Only the replays with at most this many rage clicks.
    pub rage_clicks_max: Option<i64>,
}

/// A comma-separated list's values, blank ones dropped.
fn list(values: &Option<String>) -> Vec<String> {
    values
        .iter()
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/replays",
    operation_id = "replays.list",
    tag = "Replays",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ListReplaysQuery,
    ),
    responses(
        (status = 200, description = "Paginated replay list", body = inline(OffsetPaginatedResponse<crate::models::Replay>)),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Lists a project's session replays, the latest started first unless sorted.
pub async fn list_replays(
    pool: web::Data<DbPool>,
    path: web::Path<i32>,
    query: web::Query<ListReplaysQuery>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();
    actor.require(Resource::Replays, Action::Read, Some(project_id))?;
    let page = query.page.max(1);
    let per_page = crate::pagination::per_page(query.per_page)?;
    let filter = ReplayFilter {
        issue_id: query.issue_id,
        query: query.query.clone(),
        selector: query.selector.clone().filter(|s| !s.is_empty()),
        has: list(&query.has),
        browser: list(&query.browser),
        os: list(&query.os),
        environment: list(&query.environment),
        release: list(&query.release),
        duration: (query.duration_min, query.duration_max),
        errors: (query.errors_min, query.errors_max),
        dead_clicks: (query.dead_clicks_min, query.dead_clicks_max),
        rage_clicks: (query.rage_clicks_min, query.rage_clicks_max),
    };
    let sort = (query.sort, query.order);
    let (replays, total) =
        ReplayService::list(pool.get_ref(), project_id, &filter, sort, page, per_page).await?;
    Ok(HttpResponse::Ok().json(OffsetPaginatedResponse::new(replays, total, page, per_page)))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/replays/selectors",
    operation_id = "replays.selectors",
    tag = "Replays",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        SelectorsQuery,
    ),
    responses(
        (status = 200, description = "The elements clicks went unanswered on", body = inline(OffsetPaginatedResponse<crate::models::ReplaySelector>)),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Ranks the elements of a project's pages that clicks went unanswered on:
/// its dead and rage clicks, by element, the most dead first.
pub async fn replay_selectors(
    pool: web::Data<DbPool>,
    path: web::Path<i32>,
    query: web::Query<SelectorsQuery>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();
    actor.require(Resource::Replays, Action::Read, Some(project_id))?;
    let page = query.page.max(1);
    let per_page = crate::pagination::per_page(query.per_page)?;
    let (selectors, total) =
        ReplayService::selectors(pool.get_ref(), project_id, page, per_page).await?;
    Ok(HttpResponse::Ok().json(OffsetPaginatedResponse::new(
        selectors, total, page, per_page,
    )))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/replays/facets",
    operation_id = "replays.facets",
    tag = "Replays",
    params(("project_id" = i32, Path, description = "Project ID")),
    responses(
        (status = 200, description = "Every value the replays hold, per filter", body = crate::models::ReplayFacets),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Returns the browsers, systems, environments and releases a project's replays were
/// recorded on, for the list's filters.
pub async fn replay_facets(
    pool: web::Data<DbPool>,
    path: web::Path<i32>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();
    actor.require(Resource::Replays, Action::Read, Some(project_id))?;
    let facets = ReplayService::facets(pool.get_ref(), project_id).await?;
    Ok(HttpResponse::Ok().json(facets))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/replays/{replay_id}",
    operation_id = "replays.get",
    tag = "Replays",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("replay_id" = String, Path, description = "Replay ID"),
    ),
    responses(
        (status = 200, description = "The replay", body = crate::models::Replay),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Returns one session replay.
pub async fn get_replay(
    pool: web::Data<DbPool>,
    path: web::Path<(i32, String)>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let (project_id, replay_id) = path.into_inner();
    actor.require(Resource::Replays, Action::Read, Some(project_id))?;
    let replay_id = parse_id(&replay_id)?;
    let replay = ReplayService::get(pool.get_ref(), project_id, replay_id).await?;
    Ok(HttpResponse::Ok().json(replay))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/replays/{replay_id}/recording",
    operation_id = "replays.recording",
    tag = "Replays",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("replay_id" = String, Path, description = "Replay ID"),
    ),
    responses(
        (status = 200, description = "The rrweb events of each segment, in segment order", body = Vec<Vec<serde_json::Value>>),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Returns a replay's recording: one array of rrweb events per segment, as
/// Sentry's `recording-segments` does.
pub async fn get_replay_recording(
    pool: web::Data<DbPool>,
    processors: web::Data<Processors>,
    path: web::Path<(i32, String)>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let (project_id, replay_id) = path.into_inner();
    actor.require(Resource::Replays, Action::Read, Some(project_id))?;
    let replay_id = parse_id(&replay_id)?;
    ReplayService::get(pool.get_ref(), project_id, replay_id).await?;
    let chunks = processors
        .replays
        .recording(project_id, replay_id)
        .await
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => AppError::NotFound(format!("replay {replay_id}")),
            _ => AppError::Internal(format!("reading replay {replay_id}: {e}")),
        })?;
    // The segments are stored as the SDK's JSON: joined, never parsed, and
    // sent as they are decompressed.
    let body = futures_util::stream::unfold(chunks, move |mut chunks| async move {
        let chunk = chunks.recv().await?;
        if let Err(e) = &chunk {
            log::error!("reading replay {replay_id}: {e}");
        }
        Some((chunk, chunks))
    });
    Ok(HttpResponse::Ok()
        .content_type("application/json")
        .streaming(body))
}

/// An MP4's bytes. Untyped in the spec: the generated client validates
/// bodies with zod, which has no type for a binary one.
#[cfg(feature = "openapi")]
#[derive(utoipa::ToSchema)]
#[schema(value_type = Value)]
pub struct VideoBytes(#[allow(dead_code)] Vec<u8>);

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/replays/{replay_id}/videos/{segment_id}",
    operation_id = "replays.video",
    tag = "Replays",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("replay_id" = String, Path, description = "Replay ID"),
        ("segment_id" = u16, Path, description = "Segment ID, from 0"),
    ),
    responses(
        (status = 200, description = "The MP4 of the screen during the segment", body = VideoBytes, content_type = "video/mp4"),
        (status = 206, description = "The range of it asked for", body = VideoBytes, content_type = "video/mp4"),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Returns the video of a mobile replay's segment.
pub async fn get_replay_video(
    request: HttpRequest,
    pool: web::Data<DbPool>,
    processors: web::Data<Processors>,
    path: web::Path<(i32, String, u16)>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let (project_id, replay_id, segment_id) = path.into_inner();
    actor.require(Resource::Replays, Action::Read, Some(project_id))?;
    let replay_id = parse_id(&replay_id)?;
    ReplayService::get(pool.get_ref(), project_id, replay_id).await?;
    let video = processors.replays.video(project_id, replay_id, segment_id);
    let file = actix_files::NamedFile::open(video).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => {
            AppError::NotFound(format!("video {segment_id} of replay {replay_id}"))
        }
        _ => AppError::Internal(format!("reading a video of replay {replay_id}: {e}")),
    })?;
    let mut response = file
        .set_content_type("video/mp4".parse().expect("a valid type"))
        .into_response(&request);
    let headers = response.headers_mut();
    for (name, value) in [
        // Whatever the sender called a video: never read as a page.
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::CACHE_CONTROL, "private, max-age=3600"),
    ] {
        headers.insert(name, header::HeaderValue::from_static(value));
    }
    Ok(response)
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/replays/{replay_id}/errors",
    operation_id = "replays.errors",
    tag = "Replays",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("replay_id" = String, Path, description = "Replay ID"),
    ),
    responses(
        (status = 200, description = "The replay's errors, oldest first", body = Vec<crate::models::ReplayError>),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Lists the errors sent while a replay was recording, each with its issue.
/// Needs `issues:read` too.
pub async fn list_replay_errors(
    pool: web::Data<DbPool>,
    path: web::Path<(i32, String)>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let (project_id, replay_id) = path.into_inner();
    actor.require(Resource::Replays, Action::Read, Some(project_id))?;
    // They are issues' events: whoever sees the replay may not see those.
    actor.require(Resource::Issues, Action::Read, Some(project_id))?;
    let replay_id = parse_id(&replay_id)?;
    ReplayService::get(pool.get_ref(), project_id, replay_id).await?;
    let errors = ReplayService::errors(pool.get_ref(), project_id, replay_id).await?;
    Ok(HttpResponse::Ok().json(errors))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/replays/{replay_id}/traces",
    operation_id = "replays.traces",
    tag = "Replays",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("replay_id" = String, Path, description = "Replay ID"),
    ),
    responses(
        (status = 200, description = "The transactions of the replay's traces, oldest first", body = Vec<crate::models::ReplayTransaction>),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Lists the transactions of the traces a replay recorded, oldest first.
/// Needs `performance:read` too.
pub async fn list_replay_traces(
    pool: web::Data<DbPool>,
    path: web::Path<(i32, String)>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let (project_id, replay_id) = path.into_inner();
    actor.require(Resource::Replays, Action::Read, Some(project_id))?;
    actor.require(Resource::Performance, Action::Read, Some(project_id))?;
    let replay_id = parse_id(&replay_id)?;
    let transactions = ReplayService::transactions(pool.get_ref(), project_id, replay_id).await?;
    Ok(HttpResponse::Ok().json(transactions))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/replays/{replay_id}/tags",
    operation_id = "replays.tags",
    tag = "Replays",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("replay_id" = String, Path, description = "Replay ID"),
    ),
    responses(
        (status = 200, description = "The replay's tags, by key", body = Vec<crate::models::ReplayTag>),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Lists a replay's tags, each key with every value it took across the
/// replay's segments, sorted by key.
pub async fn list_replay_tags(
    pool: web::Data<DbPool>,
    path: web::Path<(i32, String)>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let (project_id, replay_id) = path.into_inner();
    actor.require(Resource::Replays, Action::Read, Some(project_id))?;
    let replay_id = parse_id(&replay_id)?;
    ReplayService::get(pool.get_ref(), project_id, replay_id).await?;
    let tags = ReplayService::tags(pool.get_ref(), project_id, replay_id).await?;
    Ok(HttpResponse::Ok().json(tags))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    delete,
    path = "/api/projects/{project_id}/replays/{replay_id}",
    operation_id = "replays.delete",
    tag = "Replays",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("replay_id" = String, Path, description = "Replay ID"),
    ),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Deletes a session replay and its recording.
pub async fn delete_replay(
    pool: web::Data<DbPool>,
    processors: web::Data<Processors>,
    path: web::Path<(i32, String)>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    let (project_id, replay_id) = path.into_inner();
    actor.require(Resource::Replays, Action::Delete, Some(project_id))?;
    let replay_id = parse_id(&replay_id)?;
    ReplayService::delete(pool.get_ref(), &processors.replays, project_id, replay_id).await?;
    Ok(HttpResponse::NoContent().finish())
}

/// A replay id from the path: one that is not a UUID names no replay.
fn parse_id(id: &str) -> AppResult<uuid::Uuid> {
    uuid::Uuid::parse_str(id).map_err(|_| AppError::NotFound(format!("replay {id}")))
}

pub fn configure_project(cfg: &mut web::ServiceConfig) {
    cfg.route("/replays", web::get().to(list_replays))
        // Before `{replay_id}`, which would take `facets` for an id.
        .route("/replays/facets", web::get().to(replay_facets))
        .route("/replays/selectors", web::get().to(replay_selectors))
        .route("/replays/{replay_id}", web::get().to(get_replay))
        .route("/replays/{replay_id}", web::delete().to(delete_replay))
        .route(
            "/replays/{replay_id}/errors",
            web::get().to(list_replay_errors),
        )
        .route("/replays/{replay_id}/tags", web::get().to(list_replay_tags))
        .route(
            "/replays/{replay_id}/traces",
            web::get().to(list_replay_traces),
        )
        .route(
            "/replays/{replay_id}/recording",
            web::get().to(get_replay_recording),
        )
        .route(
            "/replays/{replay_id}/videos/{segment_id}",
            web::get().to(get_replay_video),
        );
}
