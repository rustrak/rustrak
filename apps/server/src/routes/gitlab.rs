//! GitLab repository integration. Only the signed webhook accepts anonymous requests.
use super::repository::{require_issue, require_project};
#[cfg(feature = "openapi")]
use crate::models::github::IssueLink;
use crate::{
    auth::ApiActor,
    config::Config,
    db::DbPool,
    error::{AppError, AppResult},
    models::{
        github::IssueTemplate,
        gitlab::*,
        rbac::{Action, Resource},
    },
    services::{
        gitlab::{self, sync},
        repository,
    },
};
use actix_web::{HttpRequest, HttpResponse, web};
use serde::Deserialize;
use uuid::Uuid;

#[derive(Deserialize)]
pub struct RepositoryQuery {
    project_id: i32,
}

async fn status_response(pool: &DbPool, config: &Config) -> AppResult<HttpResponse> {
    let status = gitlab::status(pool, format!("{}/api/gitlab/webhook", config.base_url())).await?;
    Ok(HttpResponse::Ok().json(status))
}

/// Show the GitLab connection and webhook address.
#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/gitlab",
    operation_id = "gitlab.status",
    tag = "GitLab",
    responses(
        (status = 200, description = "Show the GitLab connection and webhook address", body = GitLabStatus),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn status(
    pool: web::Data<DbPool>,
    config: web::Data<Config>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    actor.require(Resource::Gitlab, Action::Read, None)?;
    status_response(&pool, &config).await
}

/// Verify and connect a dedicated GitLab account.
#[cfg_attr(feature = "openapi", utoipa::path(
    put,
    path = "/api/gitlab",
    operation_id = "gitlab.connect",
    tag = "GitLab",
    request_body = ConnectGitLab,
    responses(
        (status = 200, description = "Verify and connect a dedicated GitLab account", body = GitLabStatus),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
        (status = 409, description = "Conflict", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn connect(
    pool: web::Data<DbPool>,
    config: web::Data<Config>,
    actor: ApiActor,
    body: AppResult<web::Json<ConnectGitLab>>,
) -> AppResult<HttpResponse> {
    actor.require(Resource::Gitlab, Action::Update, None)?;
    let input = body?.into_inner();
    gitlab::connect(&pool, input).await?;
    status_response(&pool, &config).await
}

/// Update authorized projects or rotate GitLab credentials.
#[cfg_attr(feature = "openapi", utoipa::path(
    patch,
    path = "/api/gitlab",
    operation_id = "gitlab.update",
    tag = "GitLab",
    request_body = UpdateGitLab,
    responses(
        (status = 200, description = "Update authorized projects or rotate GitLab credentials", body = GitLabStatus),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
        (status = 409, description = "Conflict", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn update(
    pool: web::Data<DbPool>,
    config: web::Data<Config>,
    actor: ApiActor,
    body: AppResult<web::Json<UpdateGitLab>>,
) -> AppResult<HttpResponse> {
    actor.require(Resource::Gitlab, Action::Update, None)?;
    let input = body?.into_inner();
    gitlab::update(&pool, input).await?;
    status_response(&pool, &config).await
}

/// Verify access to all configured GitLab projects.
#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/api/gitlab/test",
    operation_id = "gitlab.testConnection",
    tag = "GitLab",
    responses(
        (status = 204, description = "Verify access to all configured GitLab projects"),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
        (status = 409, description = "Conflict", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn test_connection(pool: web::Data<DbPool>, actor: ApiActor) -> AppResult<HttpResponse> {
    actor.require(Resource::Gitlab, Action::Update, None)?;
    gitlab::test_connection(&pool).await?;
    Ok(HttpResponse::NoContent().finish())
}

/// Disconnect GitLab and retain historical issue links.
#[cfg_attr(feature = "openapi", utoipa::path(
    delete,
    path = "/api/gitlab",
    operation_id = "gitlab.disconnect",
    tag = "GitLab",
    responses(
        (status = 204, description = "Disconnect GitLab and retain historical issue links"),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn disconnect(pool: web::Data<DbPool>, actor: ApiActor) -> AppResult<HttpResponse> {
    actor.require(Resource::Gitlab, Action::Update, None)?;
    gitlab::disconnect(&pool).await?;
    Ok(HttpResponse::NoContent().finish())
}

/// Save instance defaults for GitLab issues.
#[cfg_attr(feature = "openapi", utoipa::path(
    put,
    path = "/api/gitlab/issue-template",
    operation_id = "gitlab.putIssueTemplate",
    tag = "GitLab",
    request_body = IssueTemplate,
    responses(
        (status = 200, description = "Save instance defaults for GitLab issues", body = IssueTemplate),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn put_issue_template(
    pool: web::Data<DbPool>,
    actor: ApiActor,
    body: AppResult<web::Json<IssueTemplate>>,
) -> AppResult<HttpResponse> {
    actor.require(Resource::Gitlab, Action::Update, None)?;
    let input = body?.into_inner();
    let t = repository::savable_template(input)?;
    if sqlx::query("UPDATE gitlab_connection SET issue_template=$1")
        .bind(serde_json::json!(t).to_string())
        .execute(pool.get_ref())
        .await?
        .rows_affected()
        == 0
    {
        return Err(AppError::NotFound("GitLab not connected".into()));
    }
    Ok(HttpResponse::Ok().json(t))
}

/// Read your GitLab username.
#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/gitlab/me",
    operation_id = "gitlab.getMyLogin",
    tag = "GitLab",
    responses(
        (status = 200, description = "Read your GitLab username", body = GitLabLogin),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn get_my_login(pool: web::Data<DbPool>, actor: ApiActor) -> AppResult<HttpResponse> {
    let user = actor.require_user()?.id;
    Ok(HttpResponse::Ok().json(GitLabLogin {
        login: sync::login(&pool, user).await?,
    }))
}

/// Map or clear your GitLab username.
#[cfg_attr(feature = "openapi", utoipa::path(
    put,
    path = "/api/gitlab/me",
    operation_id = "gitlab.putMyLogin",
    tag = "GitLab",
    request_body = GitLabLogin,
    responses(
        (status = 200, description = "Map or clear your GitLab username", body = GitLabLogin),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
        (status = 409, description = "Conflict", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn put_my_login(
    pool: web::Data<DbPool>,
    actor: ApiActor,
    body: AppResult<web::Json<GitLabLogin>>,
) -> AppResult<HttpResponse> {
    let user = actor.require_user()?.id;
    let input = body?.into_inner();
    let login = input
        .login
        .as_deref()
        .map(|s| s.trim().trim_start_matches('@'))
        .filter(|s| !s.is_empty());
    if login.is_some_and(|l| {
        l.len() > 255
            || !l
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-._".contains(c))
    }) {
        return Err(AppError::Validation("Invalid GitLab username".into()));
    }
    sqlx::query("UPDATE users SET gitlab_login=$1 WHERE id=$2")
        .bind(login)
        .bind(user)
        .execute(pool.get_ref())
        .await
        .map_err(|e| match e {
            sqlx::Error::Database(d) if d.is_unique_violation() => {
                AppError::Conflict("GitLab username already mapped".into())
            }
            other => other.into(),
        })?;
    Ok(HttpResponse::Ok().json(GitLabLogin {
        login: sync::login(&pool, user).await?,
    }))
}

/// List the allowed GitLab repositories.
#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/gitlab/repositories",
    operation_id = "gitlab.repositories",
    tag = "GitLab",
    params(("project_id" = i32, Query)),
    responses(
        (status = 200, description = "List the allowed GitLab repositories", body = Vec<GitLabRepository>),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
        (status = 409, description = "Conflict", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn repositories(
    pool: web::Data<DbPool>,
    actor: ApiActor,
    query: web::Query<RepositoryQuery>,
) -> AppResult<HttpResponse> {
    let project_id = query.project_id;
    require_project(
        &pool,
        &actor,
        project_id,
        Resource::ProjectGitlab,
        Action::Update,
    )
    .await?;
    Ok(HttpResponse::Ok().json(gitlab::repositories(&pool).await?))
}

/// Get the GitLab repository for this project.
#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/gitlab",
    operation_id = "gitlab.getProjectRepository",
    tag = "GitLab",
    params(("project_id" = i32, Path)),
    responses(
        (status = 200, description = "Get the GitLab repository for this project", body = Option<GitLabProjectRepository>),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn get_project_repository(
    pool: web::Data<DbPool>,
    actor: ApiActor,
    path: web::Path<i32>,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();
    require_project(
        &pool,
        &actor,
        project_id,
        Resource::ProjectGitlab,
        Action::Read,
    )
    .await?;
    Ok(HttpResponse::Ok().json(gitlab::repository(&pool, project_id).await?))
}

/// Select a GitLab project and save its settings.
#[cfg_attr(feature = "openapi", utoipa::path(
    put,
    path = "/api/projects/{project_id}/gitlab",
    operation_id = "gitlab.putProjectRepository",
    tag = "GitLab",
    params(("project_id" = i32, Path)),
    request_body = UpdateGitLabRepository,
    responses(
        (status = 200, description = "Select a GitLab project and save its settings", body = Option<GitLabProjectRepository>),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
        (status = 409, description = "Conflict", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn put_project_repository(
    pool: web::Data<DbPool>,
    actor: ApiActor,
    path: web::Path<i32>,
    body: AppResult<web::Json<UpdateGitLabRepository>>,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();
    require_project(
        &pool,
        &actor,
        project_id,
        Resource::ProjectGitlab,
        Action::Update,
    )
    .await?;
    let input = body?.into_inner();
    gitlab::save(&pool, project_id, input).await?;
    Ok(HttpResponse::Ok().json(gitlab::repository(&pool, project_id).await?))
}

/// Stop syncing the GitLab repository.
#[cfg_attr(feature = "openapi", utoipa::path(
    delete,
    path = "/api/projects/{project_id}/gitlab",
    operation_id = "gitlab.deleteProjectRepository",
    tag = "GitLab",
    params(("project_id" = i32, Path)),
    responses(
        (status = 204, description = "Stop syncing the GitLab repository"),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn delete_project_repository(
    pool: web::Data<DbPool>,
    actor: ApiActor,
    path: web::Path<i32>,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();
    require_project(
        &pool,
        &actor,
        project_id,
        Resource::ProjectGitlab,
        Action::Update,
    )
    .await?;
    sqlx::query("DELETE FROM gitlab_repositories WHERE project_id=$1")
        .bind(project_id)
        .execute(pool.get_ref())
        .await?;
    Ok(HttpResponse::NoContent().finish())
}

/// Refresh GitLab CODEOWNERS.
#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/api/projects/{project_id}/gitlab/codeowners",
    operation_id = "gitlab.syncCodeowners",
    tag = "GitLab",
    params(("project_id" = i32, Path)),
    responses(
        (status = 200, description = "Refresh GitLab CODEOWNERS", body = Option<GitLabProjectRepository>),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn sync_codeowners(
    pool: web::Data<DbPool>,
    actor: ApiActor,
    path: web::Path<i32>,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();
    require_project(
        &pool,
        &actor,
        project_id,
        Resource::ProjectGitlab,
        Action::Update,
    )
    .await?;
    gitlab::codeowners(&pool, project_id).await?;
    Ok(HttpResponse::Ok().json(gitlab::repository(&pool, project_id).await?))
}

/// Show linked issues, suspect commits and GitLab code owners.
#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/issues/{issue_id}/gitlab",
    operation_id = "gitlab.issue",
    tag = "GitLab",
    params(("project_id" = i32, Path), ("issue_id" = Uuid, Path)),
    responses(
        (status = 200, description = "Show linked issues, suspect commits and GitLab code owners", body = IssueGitLab),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn issue(
    pool: web::Data<DbPool>,
    actor: ApiActor,
    path: web::Path<(i32, Uuid)>,
) -> AppResult<HttpResponse> {
    let (project_id, issue_id) = path.into_inner();
    let (_, issue) = require_issue(
        &pool,
        &actor,
        project_id,
        issue_id,
        Resource::Issues,
        Action::Read,
    )
    .await?;
    Ok(HttpResponse::Ok().json(gitlab::details(&pool, &issue).await?))
}

/// Prepare a GitLab issue from the latest event.
#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/issues/{issue_id}/gitlab/draft",
    operation_id = "gitlab.issueDraft",
    tag = "GitLab",
    params(("project_id" = i32, Path), ("issue_id" = Uuid, Path)),
    responses(
        (status = 200, description = "Prepare a GitLab issue from the latest event", body = GitLabIssueDraft),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn draft(
    pool: web::Data<DbPool>,
    config: web::Data<Config>,
    actor: ApiActor,
    path: web::Path<(i32, Uuid)>,
) -> AppResult<HttpResponse> {
    let (project_id, issue_id) = path.into_inner();
    let (project, issue) = require_issue(
        &pool,
        &actor,
        project_id,
        issue_id,
        Resource::Issues,
        Action::Read,
    )
    .await?;
    Ok(HttpResponse::Ok()
        .json(sync::draft(&pool, &project, &issue, &config.dashboard_url()).await?))
}

/// Open and link a new GitLab issue.
#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/api/projects/{project_id}/issues/{issue_id}/gitlab/issues",
    operation_id = "gitlab.createIssue",
    tag = "GitLab",
    params(("project_id" = i32, Path), ("issue_id" = Uuid, Path)),
    request_body = CreateGitLabIssue,
    responses(
        (status = 201, description = "Open and link a new GitLab issue", body = IssueLink),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
        (status = 409, description = "Conflict", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn create_issue(
    pool: web::Data<DbPool>,
    config: web::Data<Config>,
    actor: ApiActor,
    path: web::Path<(i32, Uuid)>,
    body: AppResult<web::Json<CreateGitLabIssue>>,
) -> AppResult<HttpResponse> {
    let (project_id, issue_id) = path.into_inner();
    let (project, issue) = require_issue(
        &pool,
        &actor,
        project_id,
        issue_id,
        Resource::Issues,
        Action::Update,
    )
    .await?;
    let input = body?.into_inner();
    let link = sync::create(
        &pool,
        &project,
        &issue,
        input,
        None,
        actor.user_id(),
        &config.dashboard_url(),
    )
    .await?;
    Ok(HttpResponse::Created().json(link))
}

/// Link an existing GitLab issue by IID or URL.
#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/api/projects/{project_id}/issues/{issue_id}/gitlab/links",
    operation_id = "gitlab.linkIssue",
    tag = "GitLab",
    params(("project_id" = i32, Path), ("issue_id" = Uuid, Path)),
    request_body = LinkGitLabIssue,
    responses(
        (status = 201, description = "Link an existing GitLab issue by IID or URL", body = IssueLink),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
        (status = 409, description = "Conflict", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn link_issue(
    pool: web::Data<DbPool>,
    config: web::Data<Config>,
    actor: ApiActor,
    path: web::Path<(i32, Uuid)>,
    body: AppResult<web::Json<LinkGitLabIssue>>,
) -> AppResult<HttpResponse> {
    let (project_id, issue_id) = path.into_inner();
    let (project, issue) = require_issue(
        &pool,
        &actor,
        project_id,
        issue_id,
        Resource::Issues,
        Action::Update,
    )
    .await?;
    let input = body?.into_inner();
    let link = sync::link(
        &pool,
        &project,
        &issue,
        &input.reference,
        &actor,
        &config.dashboard_url(),
    )
    .await?;
    Ok(HttpResponse::Created().json(link))
}

/// Remove the link without deleting the GitLab issue.
#[cfg_attr(feature = "openapi", utoipa::path(
    delete,
    path = "/api/projects/{project_id}/issues/{issue_id}/gitlab/links/{link_id}",
    operation_id = "gitlab.unlinkIssue",
    tag = "GitLab",
    params(("project_id" = i32, Path), ("issue_id" = Uuid, Path), ("link_id" = i32, Path)),
    responses(
        (status = 204, description = "Remove the link without deleting the GitLab issue"),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn unlink_issue(
    pool: web::Data<DbPool>,
    actor: ApiActor,
    path: web::Path<(i32, Uuid, i32)>,
) -> AppResult<HttpResponse> {
    let (project_id, issue_id, link_id) = path.into_inner();
    require_issue(
        &pool,
        &actor,
        project_id,
        issue_id,
        Resource::Issues,
        Action::Update,
    )
    .await?;
    sync::unlink(&pool, issue_id, link_id, actor.user_id()).await?;
    Ok(HttpResponse::NoContent().finish())
}

/// Process a signed GitLab Project Hook.
#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/api/gitlab/webhook",
    operation_id = "gitlab.webhook",
    tag = "GitLab",
    request_body(content = Object, content_type = "application/json", description = "Signed GitLab Project Hook"),
    responses(
        (status = 204, description = "Process a signed GitLab Project Hook"),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(),
))]
pub async fn webhook(
    pool: web::Data<DbPool>,
    request: HttpRequest,
    body: web::Bytes,
) -> AppResult<HttpResponse> {
    gitlab::webhook::handle(&pool, &request, &body).await?;
    Ok(HttpResponse::NoContent().finish())
}

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(
        web::scope("/api/gitlab")
            .route("", web::get().to(status))
            .route("", web::put().to(connect))
            .route("", web::patch().to(update))
            .route("/test", web::post().to(test_connection))
            .route("", web::delete().to(disconnect))
            .route("/issue-template", web::put().to(put_issue_template))
            .route("/me", web::get().to(get_my_login))
            .route("/me", web::put().to(put_my_login))
            .route("/repositories", web::get().to(repositories))
            .service(
                web::resource("/webhook")
                    .app_data(web::PayloadConfig::new(5 * 1024 * 1024))
                    .route(web::post().to(webhook)),
            ),
    );
}
pub fn configure_project(cfg: &mut web::ServiceConfig) {
    cfg.route("/gitlab", web::get().to(get_project_repository))
        .route("/gitlab", web::put().to(put_project_repository))
        .route("/gitlab", web::delete().to(delete_project_repository))
        .route("/gitlab/codeowners", web::post().to(sync_codeowners))
        .route("/issues/{issue_id}/gitlab", web::get().to(issue))
        .route("/issues/{issue_id}/gitlab/draft", web::get().to(draft))
        .route(
            "/issues/{issue_id}/gitlab/issues",
            web::post().to(create_issue),
        )
        .route(
            "/issues/{issue_id}/gitlab/links",
            web::post().to(link_issue),
        )
        .route(
            "/issues/{issue_id}/gitlab/links/{link_id}",
            web::delete().to(unlink_issue),
        );
}
