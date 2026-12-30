//! Gitea and Forgejo repository integration. Only the signed webhook accepts anonymous requests.
use super::repository::{require_issue, require_project};
#[cfg(feature = "openapi")]
use crate::models::github::IssueLink;
use crate::{
    auth::ApiActor,
    config::Config,
    db::DbPool,
    error::{AppError, AppResult},
    models::{
        gitea::*,
        github::IssueTemplate,
        rbac::{Action, Resource},
    },
    services::{
        gitea::{self, sync},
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

async fn status_response(
    pool: &DbPool,
    config: &Config,
    secret: Option<String>,
) -> AppResult<HttpResponse> {
    let url = format!("{}/api/gitea/webhook", config.base_url());
    Ok(HttpResponse::Ok().json(gitea::status(pool, url, secret).await?))
}

/// Show the Gitea connection and webhook address.
#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/gitea",
    operation_id = "gitea.status",
    tag = "Gitea",
    responses(
        (status = 200, description = "Show the Gitea connection and webhook address", body = GiteaStatus),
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
    status_response(&pool, &config, None).await
}

/// Connect a Gitea or Forgejo account, or replace its token.
#[cfg_attr(feature = "openapi", utoipa::path(
    put,
    path = "/api/gitea",
    operation_id = "gitea.connect",
    tag = "Gitea",
    request_body = ConnectGitea,
    responses(
        (status = 200, description = "Connect a Gitea or Forgejo account, or replace its token", body = GiteaStatus),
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
    body: AppResult<web::Json<ConnectGitea>>,
) -> AppResult<HttpResponse> {
    actor.require(Resource::Gitlab, Action::Update, None)?;
    let input = body?.into_inner();
    let secret = gitea::connect(&pool, input).await?;
    status_response(&pool, &config, secret).await
}

/// Make a new webhook secret, which replaces the one Gitea has.
#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/api/gitea/webhook-secret",
    operation_id = "gitea.newWebhookSecret",
    tag = "Gitea",
    responses(
        (status = 200, description = "Make a new webhook secret, which replaces the one Gitea has", body = GiteaStatus),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn new_webhook_secret(
    pool: web::Data<DbPool>,
    config: web::Data<Config>,
    actor: ApiActor,
) -> AppResult<HttpResponse> {
    actor.require(Resource::Gitea, Action::Update, None)?;
    let secret = gitea::new_webhook_secret(&pool).await?;
    status_response(&pool, &config, Some(secret)).await
}

/// Check the Gitea account can write to every connected repository.
#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/api/gitea/test",
    operation_id = "gitea.testConnection",
    tag = "Gitea",
    responses(
        (status = 204, description = "Check the Gitea account can write to every connected repository"),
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
    gitea::test_connection(&pool).await?;
    Ok(HttpResponse::NoContent().finish())
}

/// Disconnect Gitea and retain historical issue links.
#[cfg_attr(feature = "openapi", utoipa::path(
    delete,
    path = "/api/gitea",
    operation_id = "gitea.disconnect",
    tag = "Gitea",
    responses(
        (status = 204, description = "Disconnect Gitea and retain historical issue links"),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn disconnect(pool: web::Data<DbPool>, actor: ApiActor) -> AppResult<HttpResponse> {
    actor.require(Resource::Gitlab, Action::Update, None)?;
    gitea::disconnect(&pool).await?;
    Ok(HttpResponse::NoContent().finish())
}

/// Save instance defaults for Gitea issues.
#[cfg_attr(feature = "openapi", utoipa::path(
    put,
    path = "/api/gitea/issue-template",
    operation_id = "gitea.putIssueTemplate",
    tag = "Gitea",
    request_body = IssueTemplate,
    responses(
        (status = 200, description = "Save instance defaults for Gitea issues", body = IssueTemplate),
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
    if sqlx::query("UPDATE gitea_connection SET issue_template=$1")
        .bind(serde_json::json!(t).to_string())
        .execute(pool.get_ref())
        .await?
        .rows_affected()
        == 0
    {
        return Err(AppError::NotFound("Gitea not connected".into()));
    }
    Ok(HttpResponse::Ok().json(t))
}

/// Read your Gitea username.
#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/gitea/me",
    operation_id = "gitea.getMyLogin",
    tag = "Gitea",
    responses(
        (status = 200, description = "Read your Gitea username", body = GiteaLogin),
        (status = 400, description = "Invalid input", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn get_my_login(pool: web::Data<DbPool>, actor: ApiActor) -> AppResult<HttpResponse> {
    let user = actor.require_user()?.id;
    Ok(HttpResponse::Ok().json(GiteaLogin {
        login: sync::login(&pool, user).await?,
    }))
}

/// Map or clear your Gitea username.
#[cfg_attr(feature = "openapi", utoipa::path(
    put,
    path = "/api/gitea/me",
    operation_id = "gitea.putMyLogin",
    tag = "Gitea",
    request_body = GiteaLogin,
    responses(
        (status = 200, description = "Map or clear your Gitea username", body = GiteaLogin),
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
    body: AppResult<web::Json<GiteaLogin>>,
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
        return Err(AppError::Validation("Invalid Gitea username".into()));
    }
    sqlx::query("UPDATE users SET gitea_login=$1 WHERE id=$2")
        .bind(login)
        .bind(user)
        .execute(pool.get_ref())
        .await
        .map_err(|e| match e {
            sqlx::Error::Database(d) if d.is_unique_violation() => {
                AppError::Conflict("Gitea username already mapped".into())
            }
            other => other.into(),
        })?;
    Ok(HttpResponse::Ok().json(GiteaLogin {
        login: sync::login(&pool, user).await?,
    }))
}

/// List the repositories the Gitea account can write to.
#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/gitea/repositories",
    operation_id = "gitea.repositories",
    tag = "Gitea",
    params(("project_id" = i32, Query)),
    responses(
        (status = 200, description = "List the repositories the Gitea account can write to", body = Vec<GiteaRepository>),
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
    Ok(HttpResponse::Ok().json(gitea::repositories(&pool).await?))
}

/// Get the Gitea repository for this project.
#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/gitea",
    operation_id = "gitea.getProjectRepository",
    tag = "Gitea",
    params(("project_id" = i32, Path)),
    responses(
        (status = 200, description = "Get the Gitea repository for this project", body = Option<GiteaProjectRepository>),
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
    Ok(HttpResponse::Ok().json(gitea::repository(&pool, project_id).await?))
}

/// Select a Gitea repository and save its settings.
#[cfg_attr(feature = "openapi", utoipa::path(
    put,
    path = "/api/projects/{project_id}/gitea",
    operation_id = "gitea.putProjectRepository",
    tag = "Gitea",
    params(("project_id" = i32, Path)),
    request_body = UpdateGiteaRepository,
    responses(
        (status = 200, description = "Select a Gitea repository and save its settings", body = Option<GiteaProjectRepository>),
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
    body: AppResult<web::Json<UpdateGiteaRepository>>,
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
    gitea::save(&pool, project_id, input).await?;
    Ok(HttpResponse::Ok().json(gitea::repository(&pool, project_id).await?))
}

/// Stop syncing the Gitea repository.
#[cfg_attr(feature = "openapi", utoipa::path(
    delete,
    path = "/api/projects/{project_id}/gitea",
    operation_id = "gitea.deleteProjectRepository",
    tag = "Gitea",
    params(("project_id" = i32, Path)),
    responses(
        (status = 204, description = "Stop syncing the Gitea repository"),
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
    sqlx::query("DELETE FROM gitea_repositories WHERE project_id=$1")
        .bind(project_id)
        .execute(pool.get_ref())
        .await?;
    Ok(HttpResponse::NoContent().finish())
}

/// Refresh Gitea CODEOWNERS.
#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/api/projects/{project_id}/gitea/codeowners",
    operation_id = "gitea.syncCodeowners",
    tag = "Gitea",
    params(("project_id" = i32, Path)),
    responses(
        (status = 200, description = "Refresh Gitea CODEOWNERS", body = Option<GiteaProjectRepository>),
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
    gitea::sync_codeowners(&pool, project_id).await?;
    Ok(HttpResponse::Ok().json(gitea::repository(&pool, project_id).await?))
}

/// Show linked issues, suspect commits and Gitea code owners.
#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/issues/{issue_id}/gitea",
    operation_id = "gitea.issue",
    tag = "Gitea",
    params(("project_id" = i32, Path), ("issue_id" = Uuid, Path)),
    responses(
        (status = 200, description = "Show linked issues, suspect commits and Gitea code owners", body = IssueGitea),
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
    Ok(HttpResponse::Ok().json(gitea::details(&pool, &issue).await?))
}

/// Prepare a Gitea issue from the latest event.
#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/issues/{issue_id}/gitea/draft",
    operation_id = "gitea.issueDraft",
    tag = "Gitea",
    params(("project_id" = i32, Path), ("issue_id" = Uuid, Path)),
    responses(
        (status = 200, description = "Prepare a Gitea issue from the latest event", body = GiteaIssueDraft),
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

/// Open and link a new Gitea issue.
#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/api/projects/{project_id}/issues/{issue_id}/gitea/issues",
    operation_id = "gitea.createIssue",
    tag = "Gitea",
    params(("project_id" = i32, Path), ("issue_id" = Uuid, Path)),
    request_body = CreateGiteaIssue,
    responses(
        (status = 201, description = "Open and link a new Gitea issue", body = IssueLink),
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
    body: AppResult<web::Json<CreateGiteaIssue>>,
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
        actor.user_id(),
        &config.dashboard_url(),
    )
    .await?;
    Ok(HttpResponse::Created().json(link))
}

/// Link an existing Gitea issue by number or URL.
#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/api/projects/{project_id}/issues/{issue_id}/gitea/links",
    operation_id = "gitea.linkIssue",
    tag = "Gitea",
    params(("project_id" = i32, Path), ("issue_id" = Uuid, Path)),
    request_body = LinkGiteaIssue,
    responses(
        (status = 201, description = "Link an existing Gitea issue by number or URL", body = IssueLink),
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
    body: AppResult<web::Json<LinkGiteaIssue>>,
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
        actor.user_id(),
        &config.dashboard_url(),
    )
    .await?;
    Ok(HttpResponse::Created().json(link))
}

/// Remove the link without deleting the Gitea issue.
#[cfg_attr(feature = "openapi", utoipa::path(
    delete,
    path = "/api/projects/{project_id}/issues/{issue_id}/gitea/links/{link_id}",
    operation_id = "gitea.unlinkIssue",
    tag = "Gitea",
    params(("project_id" = i32, Path), ("issue_id" = Uuid, Path), ("link_id" = i32, Path)),
    responses(
        (status = 204, description = "Remove the link without deleting the Gitea issue"),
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

/// Process a signed Gitea webhook.
#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/api/gitea/webhook",
    operation_id = "gitea.webhook",
    tag = "Gitea",
    request_body(content = Object, content_type = "application/json", description = "Signed Gitea webhook"),
    responses(
        (status = 204, description = "Process a signed Gitea webhook"),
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
    let header = |name: &str| {
        let value = request.headers().get(name);
        value.and_then(|v| v.to_str().ok()).unwrap_or_default()
    };
    gitea::webhook::handle(
        &pool,
        header("X-Gitea-Event"),
        header("X-Gitea-Signature"),
        &body,
    )
    .await?;
    Ok(HttpResponse::NoContent().finish())
}

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(
        web::scope("/api/gitea")
            .route("", web::get().to(status))
            .route("", web::put().to(connect))
            .route("/webhook-secret", web::post().to(new_webhook_secret))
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
    cfg.route("/gitea", web::get().to(get_project_repository))
        .route("/gitea", web::put().to(put_project_repository))
        .route("/gitea", web::delete().to(delete_project_repository))
        .route("/gitea/codeowners", web::post().to(sync_codeowners))
        .route("/issues/{issue_id}/gitea", web::get().to(issue))
        .route("/issues/{issue_id}/gitea/draft", web::get().to(draft))
        .route(
            "/issues/{issue_id}/gitea/issues",
            web::post().to(create_issue),
        )
        .route("/issues/{issue_id}/gitea/links", web::post().to(link_issue))
        .route(
            "/issues/{issue_id}/gitea/links/{link_id}",
            web::delete().to(unlink_issue),
        );
}
