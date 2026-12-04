use actix_web::{web, HttpResponse};

use crate::auth::ApiActor;
use crate::db::DbPool;
use crate::error::{AppError, AppResult};
use crate::models::rbac::{Action, Resource};
use crate::models::CreateAuthToken;
#[cfg(feature = "openapi")]
use crate::models::{AuthTokenCreatedResponse, AuthTokenResponse};
use crate::services::AuthTokenService;

#[cfg(feature = "openapi")]
use utoipa::OpenApi;

/// What one's own tokens allow goes through this: a token acts as its owner
/// narrowed by its scope, so a limited one cannot manage the owner's others.
fn require_scope(actor: &ApiActor, action: Action) -> AppResult<()> {
    if actor.access.scope_allows(Resource::ApiTokens, action) {
        return Ok(());
    }
    Err(AppError::Forbidden(format!(
        "Missing permission api-tokens:{}",
        action.key()
    )))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/tokens",
    operation_id = "tokens.list",
    tag = "Tokens",
    responses(
        (status = 200, description = "List of tokens (masked)", body = Vec<AuthTokenResponse>),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "A token limited to other permissions", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// List tokens (masked)
///
/// Everyone sees their own tokens; `api-tokens:read` sees every token. A token
/// limited to other permissions sees none: it must not reach its owner's others.
pub async fn list_tokens(pool: web::Data<DbPool>, actor: ApiActor) -> AppResult<HttpResponse> {
    let tokens = if actor.access.can(Resource::ApiTokens, Action::Read, None) {
        AuthTokenService::list(pool.get_ref()).await?
    } else {
        require_scope(&actor, Action::Read)?;
        let uid = actor
            .user_id()
            .ok_or_else(|| AppError::Unauthorized("Not authenticated".to_string()))?;
        AuthTokenService::list_for_user(pool.get_ref(), uid).await?
    };
    let responses: Vec<_> = tokens.iter().map(|t| t.to_response()).collect();

    Ok(HttpResponse::Ok().json(responses))
}

/// How long a chain of tokens creating tokens may grow, so revoking its
/// first one always cascades to the last.
const MAX_TOKEN_DEPTH: i32 = 16;

#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/api/tokens",
    operation_id = "tokens.create",
    tag = "Tokens",
    request_body = CreateAuthToken,
    responses(
        (status = 201, description = "Token created (full token shown once)", body = AuthTokenCreatedResponse),
        (status = 400, description = "An expiry that is not in the future or later than the creating token's, a permission its resource does not support, or a token too far down a chain to create more", body = crate::error::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Missing api-tokens:create, or a permission or project the caller lacks", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Create a new token
///
/// From a session, or from another token: then the new one never holds more
/// permissions or projects, nor lives longer, than the token creating it, and
/// inherits what it leaves out. Revoking the creating token revokes it too.
pub async fn create_token(
    pool: web::Data<DbPool>,
    actor: ApiActor,
    body: web::Json<CreateAuthToken>,
) -> AppResult<HttpResponse> {
    actor.require(Resource::ApiTokens, Action::Create, None)?;
    if let Some(permissions) = &body.permissions {
        crate::services::role::check_supported(permissions)?;
    }
    let mut body = body.into_inner();
    if let Some(parent) = &actor.token {
        if parent.depth >= MAX_TOKEN_DEPTH {
            return Err(AppError::Validation(format!(
                "A token {MAX_TOKEN_DEPTH} tokens down a chain cannot create more"
            )));
        }
        body.parent_token_id = Some(parent.id);
        if body.permissions.is_none() && !parent.all_permissions {
            body.permissions = Some(parent.permissions.clone());
            body.plugin_permissions = parent.plugin_permissions.clone();
        }
        if !parent.all_projects {
            let ids = body
                .project_ids
                .get_or_insert_with(|| parent.project_ids.clone());
            if ids.iter().any(|id| !parent.project_ids.contains(id)) {
                return Err(crate::services::role::beyond_your_own());
            }
        }
        if let Some(limit) = parent.expires_at {
            if *body.expires_at.get_or_insert(limit) > limit {
                return Err(AppError::Validation(
                    "expires_at cannot be later than the creating token's".to_string(),
                )
                .with_field("expires_at", crate::error::FieldErrorCode::Invalid));
            }
        }
    }
    let lacking = body
        .permissions
        .iter()
        .flatten()
        .any(|p| !actor.access.holds_somewhere(p.resource, p.action))
        || body
            .plugin_permissions
            .iter()
            .any(|p| !actor.access.holds_plugin_somewhere(&p.resource, p.action));
    if lacking {
        return Err(crate::services::role::beyond_your_own());
    }
    if body.expires_at.is_some_and(|at| at <= chrono::Utc::now()) {
        return Err(
            AppError::Validation("expires_at must be in the future".to_string())
                .with_field("expires_at", crate::error::FieldErrorCode::Invalid),
        );
    }
    let token = AuthTokenService::create_for_user(pool.get_ref(), body, actor.user_id()).await?;

    // Return full token (only time it's visible!)
    Ok(HttpResponse::Created().json(token.to_created_response()))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    delete,
    path = "/api/tokens/{id}",
    operation_id = "tokens.delete",
    tag = "Tokens",
    params(("id" = i32, Path, description = "Token ID")),
    responses(
        (status = 204, description = "Token revoked"),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Revoke a token
///
/// Everyone may revoke their own; `api-tokens:delete` revokes any.
pub async fn delete_token(
    pool: web::Data<DbPool>,
    actor: ApiActor,
    path: web::Path<i32>,
) -> AppResult<HttpResponse> {
    let id = path.into_inner();

    if !actor.access.can(Resource::ApiTokens, Action::Delete, None) {
        require_scope(&actor, Action::Delete)?;
        let token = AuthTokenService::get_by_id(pool.get_ref(), id).await?;
        if token.user_id != actor.user_id() {
            return Err(AppError::Forbidden(
                "You can only revoke your own tokens".to_string(),
            ));
        }
    }

    AuthTokenService::delete(pool.get_ref(), id).await?;

    Ok(HttpResponse::NoContent().finish())
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/tokens/{id}",
    operation_id = "tokens.get",
    tag = "Tokens",
    params(("id" = i32, Path, description = "Token ID")),
    responses(
        (status = 200, description = "Token details (masked)", body = AuthTokenResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Token details, masked
///
/// Tokens are stored hashed, so the full value is only ever shown on
/// creation. Everyone may view their own; `api-tokens:read` views any.
pub async fn get_token(
    pool: web::Data<DbPool>,
    actor: ApiActor,
    path: web::Path<i32>,
) -> AppResult<HttpResponse> {
    let id = path.into_inner();
    if !actor.access.can(Resource::ApiTokens, Action::Read, None) {
        require_scope(&actor, Action::Read)?;
    }
    let token = AuthTokenService::get_by_id(pool.get_ref(), id).await?;

    if !actor.access.can(Resource::ApiTokens, Action::Read, None)
        && token.user_id != actor.user_id()
    {
        return Err(AppError::Forbidden(
            "You can only view your own tokens".to_string(),
        ));
    }

    Ok(HttpResponse::Ok().json(token.to_response()))
}

#[cfg(feature = "openapi")]
#[derive(OpenApi)]
#[openapi(
    paths(list_tokens, create_token, get_token, delete_token),
    components(schemas(
        crate::models::AuthTokenResponse,
        crate::models::AuthTokenCreatedResponse,
        crate::models::CreateAuthToken,
    ))
)]
pub struct TokensApi;

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(
        web::scope("/api/tokens")
            .route("", web::get().to(list_tokens))
            .route("", web::post().to(create_token))
            .route("/{id}", web::get().to(get_token))
            .route("/{id}", web::delete().to(delete_token)),
    );
}
