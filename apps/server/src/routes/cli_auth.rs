//! Browser sign-in for the CLI.
//!
//! The flow, and why each step is where it is:
//!
//! 1. The CLI binds a loopback listener and opens
//!    `/cli/authorize?redirect_uri=http://127.0.0.1:<port>/callback&state=…&code_challenge=…`.
//! 2. `/cli/authorize` is a dashboard page. It reads the request through
//!    `GET /api/cli/authorize` (behind the dashboard session, so SSO users are
//!    already signed in) and posts the answer to `POST /api/cli/authorize`.
//! 3. On approval the server stores a short-lived code and answers with the
//!    redirect to send the browser to, carrying `code` and `state`.
//! 4. The CLI redeems the code at `GET /api/cli/token` with its PKCE verifier
//!    and receives an ordinary API token.
//!
//! Two things are checked before anything is redirected, as in `routes::oauth`:
//! the redirect must be https or loopback (an app scheme may also be an
//! installed client), and the code's verifier must match. A request that
//! cannot be verified is answered with an error and never redirected — sending
//! a browser to an unverified URL is how codes get stolen.
//!
//! There is no `PUBLIC_URL` requirement here, unlike the MCP server: the
//! consent page lives on the dashboard, which the user reached somehow, and a
//! code is bound to a loopback listener rather than to a public resource name.

use actix_web::{web, HttpResponse};
use serde::{Deserialize, Serialize};

use crate::auth::AuthenticatedUser;
use crate::db::DbPool;
use crate::error::{AppError, AppResult};
use crate::services::auth_token::AuthTokenService;
use crate::services::cli_auth::{CliAuthService, RequestedScope};
use crate::services::oauth::redirect_allowed;

/// The most a consent page may offer, so a caller cannot ask for a token that
/// outlives what the page is designed to grant.
const MAX_EXPIRY_DAYS: i64 = 365;

#[derive(Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema, utoipa::IntoParams))]
pub struct CliAuthorizationRequest {
    /// Where the code is delivered: `http://127.0.0.1:<port>/…` or an app
    /// scheme. Never a public https host, because the listener is local.
    pub redirect_uri: String,
    /// Echoed back unchanged, so the CLI can match the answer to its request.
    #[serde(default)]
    pub state: Option<String>,
    /// PKCE S256 challenge: 43 base64url characters.
    pub code_challenge: String,
    /// Shown on the consent page: what the user is approving.
    #[serde(default)]
    pub client_name: Option<String>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CliAuthorizationInfo {
    /// The name to show in the consent page's heading.
    pub client_name: String,
    pub redirect_host: String,
    pub max_expiry_days: i64,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CliAuthorizationDecision {
    pub request: CliAuthorizationRequest,
    pub approve: bool,
    /// `null`: every project the user can reach.
    #[serde(default)]
    pub project_ids: Option<Vec<i32>>,
    /// Drops every write permission from the token.
    #[serde(default)]
    pub read_only: bool,
    /// Days until the token expires; `null` for never.
    #[serde(default)]
    pub expires_days: Option<i64>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CliAuthorizationRedirect {
    pub redirect_to: String,
}

/// Validates a request, returning the parts the redirect needs.
///
/// Rejects before any redirect is built, so an unverified `redirect_uri` can
/// never receive a code.
fn verify(request: &CliAuthorizationRequest) -> AppResult<()> {
    if !redirect_allowed(&request.redirect_uri) {
        return Err(AppError::Validation(
            "redirect_uri must be a loopback address or an app scheme".to_string(),
        ));
    }
    // The listener is local by construction; a public host would be a
    // redirect the CLI is not listening on, which is exactly the
    // open-redirect this flow must not have.
    let is_loopback = url::Url::parse(&request.redirect_uri)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .is_some_and(|host| matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]"));
    if !is_loopback {
        let scheme = url::Url::parse(&request.redirect_uri)
            .ok()
            .map(|u| u.scheme().to_string())
            .unwrap_or_default();
        // A custom scheme (rustrak://callback) is an installed app's own
        // handler, which is as local as a loopback port.
        if matches!(scheme.as_str(), "http" | "https") {
            return Err(AppError::Validation(
                "redirect_uri must be a loopback address (http://127.0.0.1:…) or an app scheme"
                    .to_string(),
            ));
        }
    }
    if request.code_challenge.len() != 43 {
        return Err(AppError::Validation(
            "A PKCE code_challenge with method S256 is required".to_string(),
        ));
    }
    Ok(())
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/cli/authorize",
    operation_id = "cliAuth.getAuthorization",
    tag = "CLI",
    params(CliAuthorizationRequest),
    responses(
        (status = 200, description = "The request, ready to show for consent", body = CliAuthorizationInfo),
        (status = 400, description = "The request cannot be trusted", body = crate::error::ErrorResponse),
        (status = 401, description = "Not signed in", body = crate::error::ErrorResponse),
    ),
))]
/// Verifies a CLI authorization request, for the consent page to render.
///
/// Behind the dashboard session, and checked before the query, so a signed-out
/// caller learns nothing.
pub async fn get_authorization(
    // Before the query: a signed-out caller learns nothing about the request.
    _user: AuthenticatedUser,
    query: web::Query<CliAuthorizationRequest>,
) -> AppResult<HttpResponse> {
    verify(&query)?;
    let redirect_host = url::Url::parse(&query.redirect_uri)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| "this machine".to_string());
    Ok(HttpResponse::Ok().json(CliAuthorizationInfo {
        client_name: query
            .client_name
            .clone()
            .unwrap_or_else(|| "rustrak CLI".to_string()),
        redirect_host,
        max_expiry_days: MAX_EXPIRY_DAYS,
    }))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/api/cli/authorize",
    operation_id = "cliAuth.decideAuthorization",
    tag = "CLI",
    request_body = CliAuthorizationDecision,
    responses(
        (status = 200, description = "Where to send the browser", body = CliAuthorizationRedirect),
        (status = 400, description = "The request cannot be trusted", body = crate::error::ErrorResponse),
        (status = 401, description = "Not signed in", body = crate::error::ErrorResponse),
        (status = 403, description = "A project the user cannot reach", body = crate::error::ErrorResponse),
    ),
))]
/// Approves or denies a CLI authorization request as the signed-in user.
///
/// Approval mints a code, never a token: the token is created only when the
/// CLI redeems the code, so a code intercepted in a redirect is useless
/// without the PKCE verifier.
pub async fn decide_authorization(
    pool: web::Data<DbPool>,
    user: AuthenticatedUser,
    body: web::Json<CliAuthorizationDecision>,
) -> AppResult<HttpResponse> {
    let request = &body.request;
    verify(request)?;

    if let Some(days) = body.expires_days {
        if days <= 0 || days > MAX_EXPIRY_DAYS {
            return Err(AppError::Validation(format!(
                "expires_days must be between 1 and {MAX_EXPIRY_DAYS}"
            )));
        }
    }

    // Naming projects the user cannot reach would mint a token that silently
    // does nothing there; refuse instead, as creating a token by hand does.
    if let Some(ids) = &body.project_ids {
        let access = crate::services::RoleService::access_for(pool.get_ref(), &user.0).await?;
        for id in ids {
            if !access.can(
                crate::models::rbac::Resource::Project,
                crate::models::rbac::Action::Read,
                Some(*id),
            ) {
                return Err(AppError::Forbidden(format!("No access to project {id}")));
            }
        }
    }

    let mut redirect = url::Url::parse(&request.redirect_uri)
        .map_err(|_| AppError::Validation("redirect_uri is not a URL".into()))?;
    {
        let mut query = redirect.query_pairs_mut();
        if body.approve {
            let scope = RequestedScope {
                project_ids: body.project_ids.clone(),
                read_only: body.read_only,
                expires_days: body.expires_days,
            };
            let issued = CliAuthService::create_code(
                pool.get_ref(),
                user.0.id,
                &request.code_challenge,
                &request.redirect_uri,
                &scope,
            )
            .await?;
            query.append_pair("code", &issued.code);
        } else {
            query.append_pair("error", "access_denied");
        }
        if let Some(state) = &request.state {
            query.append_pair("state", state);
        }
    }

    Ok(HttpResponse::Ok().json(CliAuthorizationRedirect {
        redirect_to: redirect.into(),
    }))
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::IntoParams))]
pub struct RedeemQuery {
    pub code: String,
    /// The PKCE verifier the code_challenge was made from.
    pub code_verifier: String,
    pub redirect_uri: String,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CliTokenResponse {
    /// The API token, shown once. The same credential `auth login` mints by
    /// hand, so every later command is unchanged.
    pub token: String,
    pub description: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
    pub read_only: bool,
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/cli/token",
    operation_id = "cliAuth.redeem",
    tag = "CLI",
    params(RedeemQuery),
    responses(
        (status = 200, description = "The minted API token", body = CliTokenResponse),
        (status = 400, description = "Unknown, spent or mismatched code", body = crate::error::ErrorResponse),
    ),
))]
/// Redeems a code for the API token it was approved for.
///
/// Unauthenticated on purpose: the code is the credential, and the CLI has no
/// session. A wrong verifier burns the code rather than answering 401, so a
/// stolen code cannot be retried against.
pub async fn redeem(
    pool: web::Data<DbPool>,
    query: web::Query<RedeemQuery>,
) -> AppResult<HttpResponse> {
    let Some((user_id, scope)) = CliAuthService::redeem_code(
        pool.get_ref(),
        &query.code,
        &query.code_verifier,
        &query.redirect_uri,
    )
    .await?
    else {
        return Err(AppError::Validation(
            "That code is unknown, already used, or was issued for a different request".to_string(),
        ));
    };

    let description = Some("rustrak CLI (browser sign-in)".to_string());
    let request = crate::services::cli_auth::token_request(&scope, description);
    let read_only = request.permissions.is_some();
    let token = AuthTokenService::create_for_user(pool.get_ref(), request, Some(user_id)).await?;
    let created = token.to_created_response();

    Ok(HttpResponse::Ok().json(CliTokenResponse {
        token: created.token,
        description: created.description,
        created_at: created.created_at,
        expires_at: created.expires_at,
        read_only,
    }))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(
        web::resource("/api/cli/authorize")
            .route(web::get().to(get_authorization))
            .route(web::post().to(decide_authorization)),
    )
    .service(web::resource("/api/cli/token").route(web::get().to(redeem)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(redirect: &str) -> CliAuthorizationRequest {
        CliAuthorizationRequest {
            redirect_uri: redirect.to_string(),
            state: Some("abc".to_string()),
            code_challenge: "a".repeat(43),
            client_name: None,
        }
    }

    #[test]
    fn a_loopback_redirect_is_accepted() {
        assert!(verify(&request("http://127.0.0.1:49581/callback")).is_ok());
        assert!(verify(&request("http://localhost:1234/callback")).is_ok());
    }

    #[test]
    fn a_public_https_redirect_is_refused() {
        assert!(verify(&request("https://evil.example/callback")).is_err());
    }

    #[test]
    fn an_app_scheme_redirect_is_accepted() {
        assert!(verify(&request("rustrak://callback")).is_ok());
    }

    #[test]
    fn a_short_challenge_is_refused() {
        let mut r = request("http://127.0.0.1:49581/callback");
        r.code_challenge = "short".to_string();
        assert!(verify(&r).is_err());
    }

    #[test]
    fn javascript_and_file_redirects_are_refused() {
        for bad in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,x",
        ] {
            assert!(verify(&request(bad)).is_err(), "{bad} must be refused");
        }
    }
}
