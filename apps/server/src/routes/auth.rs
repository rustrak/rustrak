use actix_session::Session;
use actix_web::{HttpRequest, HttpResponse, Responder, web};
use serde::{Deserialize, Serialize};

use chrono::{DateTime, Utc};

use crate::auth::{self, AuthenticatedUser, OidcService, OidcState};
use crate::db::DbPool;
use crate::error::{AppError, AppResult, FieldErrorCode};
use crate::models::{AcceptInvitation, ChangePasswordRequest, LoginRequest, User};
use crate::services::OidcOutcome;
use crate::services::{InvitationService, UsersService};

#[cfg(feature = "openapi")]
use utoipa::OpenApi;

#[derive(Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub(crate) struct AuthResponse {
    pub(crate) user: UserResponse,
}

#[derive(Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
struct AcceptInvitationResponse {
    user: UserResponse,
    /// Whether the response opened a session. False when password login is
    /// disabled: the account exists, and its owner signs in through SSO.
    signed_in: bool,
}

#[derive(Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub(crate) struct UserResponse {
    id: i32,
    email: String,
    #[cfg_attr(feature = "openapi", schema(value_type = crate::models::UserRole))]
    role: String,
    /// Convenience flag derived from `role` (kept for backward compatibility).
    is_admin: bool,
    /// Chosen dashboard language, or `null` when the user never chose one.
    #[cfg_attr(feature = "openapi", schema(required))]
    language: Option<String>,
    /// Chosen IANA timezone, or `null` when the user never chose one.
    #[cfg_attr(feature = "openapi", schema(required))]
    timezone: Option<String>,
    /// Whether the user wants a 24-hour clock, or `null` when they never
    /// chose, which leaves the clock to their language.
    #[cfg_attr(feature = "openapi", schema(required))]
    clock_24h: Option<bool>,
    /// False for an account that signs in through SSO only: it has no
    /// password to change or to confirm a change with.
    has_password: bool,
}

const OIDC_STATE_KEY: &str = "oidc_state";
const OIDC_NONCE_KEY: &str = "oidc_nonce";
const OIDC_PKCE_KEY: &str = "oidc_pkce_verifier";
const OIDC_PENDING_LINK_KEY: &str = "oidc_pending_link";

/// An SSO identity waiting for the password of the account it matched. Kept
/// in the server-side session, so the browser can neither read nor forge it.
#[derive(Serialize, Deserialize)]
struct PendingLink {
    issuer: String,
    subject: String,
    email: String,
    email_verified: bool,
    user_id: i32,
    /// The identity's groups that were admin groups when the token was read.
    /// Only the intersection is kept, which the operator's own list bounds,
    /// and it is re-checked against the current mapping before it is used.
    matched_admin_groups: Vec<String>,
    /// The `OIDC_GROUP_ROLES` entries the identity's groups matched, bounded
    /// and re-checked the same way. `None` for a link that was pending across
    /// the upgrade: its groups were never read, so confirming it leaves
    /// assignments alone until the next SSO login, rather than taking them
    /// all away as an empty match would.
    #[serde(default)]
    matched_group_roles: Option<Vec<crate::config::GroupRole>>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
struct SsoLinkResponse {
    email: String,
    provider_name: String,
}

#[derive(Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ConfirmSsoLinkRequest {
    password: String,
    /// The code from the authenticator app, or a recovery code, for an
    /// account with two-factor sign-in on. Without it such an account gets
    /// 202 and nothing is linked.
    #[serde(default)]
    code: Option<String>,
}

enum CallbackResult {
    SignedIn(User),
    NeedsPassword(PendingLink),
    /// The account has two-factor sign-in, and the provider's own second
    /// factor does not stand in for it.
    NeedsCode(User),
}

#[derive(Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
struct SsoConfigResponse {
    /// Whether discovery has succeeded, so a login can complete. False while
    /// the provider is unreachable, even with SSO configured.
    enabled: bool,
    #[cfg_attr(feature = "openapi", schema(required))]
    /// The label from the settings, also present while discovery fails.
    provider_name: Option<String>,
    /// Whether the login page should show the password form. False only when
    /// the operator turned password sign-in off.
    password_login_enabled: bool,
}

#[derive(Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
struct SsoStartResponse {
    authorization_url: String,
}

#[derive(Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::IntoParams))]
pub struct SsoCallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

impl From<User> for UserResponse {
    fn from(user: User) -> Self {
        let is_admin = user.is_admin();
        let has_password = user.has_password();
        Self {
            id: user.id,
            email: user.email,
            role: user.role,
            is_admin,
            language: user.language,
            timezone: user.timezone,
            clock_24h: user.clock_24h,
            has_password,
        }
    }
}

/// Public-facing invitation info for the accept page.
#[derive(serde::Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
struct InvitationInfoResponse {
    email: String,
    #[cfg_attr(feature = "openapi", schema(value_type = crate::models::UserRole))]
    role: String,
    status: String,
    expires_at: DateTime<Utc>,
}

#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/auth/accept-invitation",
    operation_id = "auth.acceptInvitation",
    tag = "Auth",
    request_body = AcceptInvitation,
    responses(
        (status = 201, description = "Invitation accepted and user created; signed in unless password login is disabled", body = AcceptInvitationResponse),
        (status = 400, description = "Invalid or expired invitation", body = crate::error::ErrorResponse),
    ),
    security(()),
))]
/// Accept a pending invitation: creates the user (with the invite's email + role) and logs in.
pub async fn accept_invitation(
    pool: web::Data<crate::db::DbPool>,
    oidc: web::Data<OidcState>,
    session: Session,
    req: web::Json<AcceptInvitation>,
) -> AppResult<impl Responder> {
    let user = InvitationService::accept(pool.get_ref(), &req.token, &req.password).await?;

    // Under OIDC_DISABLE_PASSWORD_LOGIN the account is still created, since
    // without auto-provisioning an invitation is the only way to make one, but
    // the password does not open a session: the person signs in through the
    // provider, and the password only confirms the SSO link to this account.
    // A session the browser already had belongs to someone else; keeping it
    // would leave them signed in as that account while the page tells them
    // to sign in as this one.
    let signed_in = !password_login_disabled(&oidc);
    if signed_in {
        auth::set_user_session(&session, user.id)?;
    } else {
        auth::clear_session(&session);
    }

    Ok(HttpResponse::Created().json(AcceptInvitationResponse {
        user: user.into(),
        signed_in,
    }))
}

/// Whether the operator turned password sign-in off.
fn password_login_disabled(oidc: &web::Data<OidcState>) -> bool {
    oidc.password_login_disabled()
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/auth/invitation/{token}",
    operation_id = "auth.getInvitation",
    tag = "Auth",
    params(("token" = String, Path, description = "Invitation token")),
    responses(
        (status = 200, description = "Invitation info", body = InvitationInfoResponse),
        (status = 400, description = "Invitation expired or used", body = crate::error::ErrorResponse),
        (status = 404, description = "Invitation not found", body = crate::error::ErrorResponse),
    ),
    security(()),
))]
/// Returns the invitation's details if it is still acceptable (for the accept page).
pub async fn get_invitation(
    pool: web::Data<crate::db::DbPool>,
    path: web::Path<String>,
) -> AppResult<impl Responder> {
    let invitation = InvitationService::get(pool.get_ref(), &path.into_inner())
        .await?
        .ok_or_else(|| AppError::NotFound("Invitation not found".to_string()))?;

    if !invitation.is_acceptable(Utc::now()) {
        return Err(AppError::Validation(
            "Invitation is expired or already used".to_string(),
        ));
    }

    Ok(HttpResponse::Ok().json(InvitationInfoResponse {
        email: invitation.email,
        role: invitation.role,
        status: invitation.status,
        expires_at: invitation.expires_at,
    }))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/auth/login",
    operation_id = "auth.login",
    tag = "Auth",
    request_body = LoginRequest,
    responses(
        (status = 200, description = "Logged in", body = AuthResponse),
        (status = 202, description = "Password accepted; the account has two-factor sign-in on, so `POST /auth/login/two-factor` completes it", body = super::two_factor::TwoFactorChallengeResponse),
        (status = 401, description = "Invalid credentials", body = crate::error::ErrorResponse),
        (status = 403, description = "Password login is disabled; use SSO", body = crate::error::ErrorResponse),
        (status = 429, description = "Ten attempts for this email in the last minute; `Retry-After` says when to try again", body = crate::error::ErrorResponse),
    ),
    security(()),
))]
/// Authenticate user and create session. For an account with two-factor
/// sign-in on, answers 202 and the session waits for the code.
pub async fn login(
    pool: web::Data<crate::db::DbPool>,
    oidc: web::Data<OidcState>,
    limiter: web::Data<crate::services::LoginLimiter>,
    session: Session,
    req: web::Json<LoginRequest>,
) -> AppResult<impl Responder> {
    limiter
        .attempt(&req.email)
        .map_err(AppError::TooManyRequests)?;

    // Not normalized: the exact casing picks between legacy case-variant accounts
    let found = UsersService::get_by_email(pool.get_ref(), req.email.trim()).await?;

    // Argon2 off the Actix worker, as linking an SSO identity does. An unknown
    // email spends the same work on a dummy hash, so it answers as slowly.
    let password = req.password.clone();
    let (found, matches) = tokio::task::spawn_blocking(move || match found {
        Some(user) => {
            let matches = user.verify_password(&password);
            (Some(user), matches)
        }
        None => {
            User::verify_dummy_password(&password);
            (None, Ok(false))
        }
    })
    .await
    .map_err(|e| AppError::Internal(format!("Password check task failed: {e}")))?;
    // Password first: only someone who knows it learns the account is disabled.
    let user = match (found, matches?) {
        (Some(user), true) => user,
        _ => return Err(AppError::Unauthorized("Invalid credentials".to_string())),
    };
    user.ensure_active()?;

    // With OIDC_DISABLE_PASSWORD_LOGIN the provider is the only way in. The
    // primary account stays as the documented break-glass: it is the one
    // CREATE_SUPERUSER created, and blocking it too would leave a provider
    // outage with no way back. The check comes after the password so it does
    // not tell an anonymous caller which account is primary.
    if password_login_disabled(&oidc)
        && UsersService::primary_user_id(pool.get_ref()).await? != Some(user.id)
    {
        return Err(AppError::Forbidden(
            "Password login is disabled; sign in through SSO".to_string(),
        ));
    }

    // With two-factor sign-in on, the password only opens the second step:
    // the session holds a pending sign-in, never the user id.
    if crate::services::TwoFactorService::is_enabled(pool.get_ref(), user.id).await? {
        super::two_factor::start_pending_sign_in(&session, &user)?;
        return Ok(
            HttpResponse::Accepted().json(super::two_factor::TwoFactorChallengeResponse {
                two_factor_required: true,
            }),
        );
    }

    // Update last login
    UsersService::update_last_login(pool.get_ref(), user.id).await?;

    // Set session
    auth::set_user_session(&session, user.id)?;

    Ok(HttpResponse::Ok().json(AuthResponse { user: user.into() }))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/auth/sso/config",
    operation_id = "auth.ssoConfig",
    tag = "Auth",
    responses((status = 200, description = "Public SSO configuration", body = SsoConfigResponse)),
    security(()),
))]
/// Public, non-sensitive information used to render the login page.
pub async fn sso_config(oidc: web::Data<OidcState>) -> impl Responder {
    // `enabled` follows discovery, not configuration: until the provider has
    // answered, the button would lead to a login that cannot complete. The
    // name is from the settings, so the page can say which provider it waits
    // for.
    let discovered = oidc.service().is_some();
    HttpResponse::Ok().json(SsoConfigResponse {
        enabled: discovered,
        provider_name: oidc.provider_name().map(str::to_string),
        // From the settings, so a provider outage does not turn the password
        // form back on behind the operator's back.
        password_login_enabled: !oidc.password_login_disabled(),
    })
}

#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/auth/sso/start",
    operation_id = "auth.ssoStart",
    tag = "Auth",
    responses(
        (status = 200, description = "OIDC authorization URL", body = SsoStartResponse),
        (status = 404, description = "SSO is disabled", body = crate::error::ErrorResponse),
    ),
    security(()),
))]
/// Create a one-time OIDC authorization request and retain its protections in
/// the session.
pub async fn sso_start(oidc: web::Data<OidcState>, session: Session) -> AppResult<impl Responder> {
    let service = oidc
        .service()
        .ok_or_else(|| AppError::NotFound("SSO is not configured or unreachable".to_string()))?;
    let authorization = service.authorization_url()?;

    // A login attempt starts signed out: a renewal still in flight when the
    // user's sessions are revoked must not save their identity again.
    session.remove(crate::auth::session::SESSION_USER_ID_KEY);
    session.renew();
    session
        .insert(OIDC_STATE_KEY, authorization.state)
        .map_err(|e| AppError::Internal(format!("Failed to store SSO state: {e}")))?;
    session
        .insert(OIDC_NONCE_KEY, authorization.nonce)
        .map_err(|e| AppError::Internal(format!("Failed to store SSO nonce: {e}")))?;
    session
        .insert(OIDC_PKCE_KEY, authorization.pkce_verifier)
        .map_err(|e| AppError::Internal(format!("Failed to store SSO verifier: {e}")))?;

    Ok(HttpResponse::Ok().json(SsoStartResponse {
        authorization_url: authorization.url,
    }))
}

/// Validates and exchanges the callback code, resolving or provisioning the local account.
async fn handle_sso_callback(
    pool: &DbPool,
    service: &OidcService,
    session: &Session,
    query: &SsoCallbackQuery,
) -> AppResult<CallbackResult> {
    // Remove all one-time values before validation/exchange so a callback can
    // never be replayed, including after a failed attempt.
    let expected_state = take_session_value(session, OIDC_STATE_KEY)?;
    let nonce = take_session_value(session, OIDC_NONCE_KEY)?;
    let pkce_verifier = take_session_value(session, OIDC_PKCE_KEY)?;
    let returned_state = query
        .state
        .as_deref()
        .ok_or_else(|| AppError::Unauthorized("SSO callback is missing state".to_string()))?;
    if returned_state != expected_state {
        return Err(AppError::Unauthorized(
            "SSO callback state did not match".to_string(),
        ));
    }
    if let Some(provider_error) = &query.error {
        // Debug formatting: the provider error arrives as a query parameter
        // from an unauthenticated caller, and a raw newline in it would forge
        // extra lines in the log stream. `{:?}` escapes them.
        log::warn!("OIDC provider returned an authorization error: {provider_error:?}");
        return Err(AppError::Unauthorized(
            "SSO authorization was denied".to_string(),
        ));
    }
    let code = query
        .code
        .clone()
        .ok_or_else(|| AppError::Unauthorized("SSO callback is missing a code".to_string()))?;

    let (identity, trusted_mfa) = service.exchange_code(code, pkce_verifier, nonce).await?;
    if !crate::protocol::is_valid_email(&identity.email) {
        return Err(AppError::Forbidden(
            "SSO provider returned an invalid email address".to_string(),
        ));
    }
    // Bounded by OIDC_ADMIN_GROUPS, so the cookie cannot grow with whatever
    // the provider sends. Re-decided at confirmation, in case the mapping
    // changed in between.
    let matched_admin_groups = service.link_policy().matched_admin_groups(&identity.groups);
    let matched_group_roles = service.link_policy().matched_group_roles(&identity.groups);
    let result =
        match UsersService::find_or_provision_oidc(pool, &identity, service.link_policy()).await? {
            OidcOutcome::SignedIn(user)
                if !trusted_mfa
                    && crate::services::TwoFactorService::is_enabled(pool, user.id).await? =>
            {
                CallbackResult::NeedsCode(user)
            }
            OidcOutcome::SignedIn(user) => CallbackResult::SignedIn(user),
            OidcOutcome::ConfirmWithPassword(user) => CallbackResult::NeedsPassword(PendingLink {
                issuer: identity.issuer,
                subject: identity.subject,
                email: identity.email,
                email_verified: identity.email_verified,
                user_id: user.id,
                matched_admin_groups,
                matched_group_roles: Some(matched_group_roles),
            }),
        };
    Ok(result)
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/auth/sso/callback",
    operation_id = "auth.ssoCallback",
    tag = "Auth",
    params(SsoCallbackQuery),
    responses(
        (status = 200, description = "SSO login completed", body = AuthResponse),
        (status = 202, description = "The account has two-factor sign-in on, so `POST /auth/login/two-factor` completes it", body = super::two_factor::TwoFactorChallengeResponse),
        (status = 302, description = "Browser redirect to the dashboard, the login page (its two-factor step included), or the account-link page"),
        (status = 401, description = "Invalid or expired callback", body = crate::error::ErrorResponse),
        (status = 403, description = "Identity is not permitted", body = crate::error::ErrorResponse),
        (status = 404, description = "SSO is not configured", body = crate::error::ErrorResponse),
        (status = 409, description = "An existing account must confirm the link with its password", body = crate::error::ErrorResponse),
    ),
    security(()),
))]
/// Validate the provider response, resolve or provision the local account, and
/// establish the normal Rustrak session.
pub async fn sso_callback(
    req: HttpRequest,
    pool: web::Data<DbPool>,
    oidc: web::Data<OidcState>,
    session: Session,
    query: web::Query<SsoCallbackQuery>,
) -> AppResult<HttpResponse> {
    let service = oidc
        .service()
        .ok_or_else(|| AppError::NotFound("SSO is not configured or unreachable".to_string()))?;

    let wants_html = req
        .headers()
        .get(actix_web::http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|accept| accept.contains("text/html"));

    match handle_sso_callback(pool.get_ref(), &service, &session, &query).await {
        Ok(CallbackResult::NeedsPassword(pending)) => {
            session
                .insert(OIDC_PENDING_LINK_KEY, pending)
                .map_err(|e| AppError::Internal(format!("Failed to store SSO link: {e}")))?;
            if wants_html {
                Ok(HttpResponse::Found()
                    .insert_header((actix_web::http::header::LOCATION, "/link-account"))
                    .finish())
            } else {
                Err(AppError::Conflict(
                    "An account with this email already exists; confirm its password with POST /auth/sso/link"
                        .to_string(),
                ))
            }
        }
        Ok(CallbackResult::NeedsCode(user)) => {
            super::two_factor::start_pending_sign_in(&session, &user)?;
            if wants_html {
                Ok(HttpResponse::Found()
                    .insert_header((actix_web::http::header::LOCATION, "/login?step=two-factor"))
                    .finish())
            } else {
                Ok(
                    HttpResponse::Accepted().json(super::two_factor::TwoFactorChallengeResponse {
                        two_factor_required: true,
                    }),
                )
            }
        }
        Ok(CallbackResult::SignedIn(user)) => {
            auth::set_user_session(&session, user.id)?;
            if wants_html {
                Ok(HttpResponse::Found()
                    .insert_header((actix_web::http::header::LOCATION, "/"))
                    .finish())
            } else {
                Ok(HttpResponse::Ok().json(AuthResponse { user: user.into() }))
            }
        }
        Err(err) => {
            if wants_html {
                log::warn!("SSO browser callback failed: {err}");
                Ok(HttpResponse::Found()
                    .insert_header((actix_web::http::header::LOCATION, "/login?error=sso"))
                    .finish())
            } else {
                Err(err)
            }
        }
    }
}

fn pending_link(session: &Session) -> AppResult<PendingLink> {
    // A value that no longer deserializes is a link started before an upgrade
    // changed this struct. The session is server-side, so it is ours, just
    // stale: the browser has to start the login again, which is the same
    // answer as "nothing pending" and not a server error.
    session
        .get::<PendingLink>(OIDC_PENDING_LINK_KEY)
        .ok()
        .flatten()
        .ok_or_else(|| AppError::NotFound("No SSO account link is pending".to_string()))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/auth/sso/link",
    operation_id = "auth.ssoLink",
    tag = "Auth",
    responses(
        (status = 200, description = "The account waiting for its password", body = SsoLinkResponse),
        (status = 404, description = "No link is pending", body = crate::error::ErrorResponse),
    ),
    security(()),
))]
/// The account an SSO login matched, shown while its owner confirms.
pub async fn sso_link(oidc: web::Data<OidcState>, session: Session) -> AppResult<HttpResponse> {
    let service = oidc
        .service()
        .ok_or_else(|| AppError::NotFound("SSO is not configured or unreachable".to_string()))?;
    let pending = pending_link(&session)?;
    Ok(HttpResponse::Ok().json(SsoLinkResponse {
        email: pending.email,
        provider_name: service.provider_name().to_string(),
    }))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/auth/sso/link",
    operation_id = "auth.confirmSsoLink",
    tag = "Auth",
    request_body = ConfirmSsoLinkRequest,
    responses(
        (status = 200, description = "Identity linked and signed in", body = AuthResponse),
        (status = 202, description = "Password accepted; the account has two-factor sign-in on, so send it again with `code`. Nothing is linked yet", body = super::two_factor::TwoFactorChallengeResponse),
        (status = 401, description = "Wrong password or code", body = crate::error::ErrorResponse),
        (status = 429, description = "Five wrong codes for this account in the last fifteen minutes; `Retry-After` says when to try again", body = crate::error::ErrorResponse),
        (status = 404, description = "No link is pending", body = crate::error::ErrorResponse),
        (status = 409, description = "The identity belongs to another account", body = crate::error::ErrorResponse),
    ),
    security(()),
))]
/// Link the pending SSO identity to its account once the account's password
/// is given, and sign in. A wrong password keeps the link pending for a retry.
/// An account with two-factor sign-in also needs its code.
pub async fn confirm_sso_link(
    pool: web::Data<DbPool>,
    oidc: web::Data<OidcState>,
    limiter: web::Data<crate::services::TwoFactorLimiter>,
    config: web::Data<crate::config::Config>,
    session: Session,
    req: web::Json<ConfirmSsoLinkRequest>,
) -> AppResult<HttpResponse> {
    let service = oidc
        .service()
        .ok_or_else(|| AppError::NotFound("SSO is not configured or unreachable".to_string()))?;
    let pending = pending_link(&session)?;
    if let Some(answer) = super::two_factor::second_factor_for_link(
        pool.get_ref(),
        &limiter,
        &config,
        pending.user_id,
        &req.password,
        req.code.as_deref(),
    )
    .await?
    {
        return Ok(answer);
    }
    let identity = crate::models::user::OidcIdentity {
        issuer: pending.issuer,
        subject: pending.subject,
        email: pending.email,
        email_verified: pending.email_verified,
        groups: Vec::new(),
    };
    // Decided now, not at the callback: the operator may have changed the
    // mapping, or turned SSO off, while this link waited for a password.
    let policy = service.link_policy();
    let role = policy.role_from_matched(&pending.matched_admin_groups);
    let (mapping, matched_roles) = match &pending.matched_group_roles {
        Some(matched) => (policy.group_roles.as_slice(), policy.still_mapped(matched)),
        None => (&[][..], Vec::new()),
    };
    let user = UsersService::confirm_oidc_link(
        pool.get_ref(),
        &identity,
        pending.user_id,
        &req.password,
        role,
        (mapping, &matched_roles),
    )
    .await?;

    session.remove(OIDC_PENDING_LINK_KEY);
    auth::set_user_session(&session, user.id)?;
    Ok(HttpResponse::Ok().json(AuthResponse { user: user.into() }))
}

/// Read a one-time SSO value and remove it in the same step, so a callback
/// cannot replay a state, nonce or PKCE verifier even when validation fails
/// afterwards.
fn take_session_value(session: &Session, key: &str) -> AppResult<String> {
    let value = session
        .get::<String>(key)
        .map_err(|e| AppError::Internal(format!("Failed to read SSO session: {e}")))?;
    session.remove(key);
    value.ok_or_else(|| AppError::Unauthorized("SSO session expired; please try again".to_string()))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/auth/logout",
    operation_id = "auth.logout",
    tag = "Auth",
    responses(
        (status = 204, description = "Logged out"),
    ),
    security(("session_cookie" = [])),
))]
/// Clear session
pub async fn logout(session: Session) -> impl Responder {
    auth::clear_session(&session);
    HttpResponse::NoContent().finish()
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/auth/me",
    operation_id = "auth.getCurrentUser",
    tag = "Auth",
    responses(
        (status = 200, description = "Current user", body = UserResponse),
        (status = 401, description = "Not authenticated", body = crate::error::ErrorResponse),
    ),
    security(("session_cookie" = [])),
))]
/// Get current authenticated user
pub async fn get_current_user(user: AuthenticatedUser) -> impl Responder {
    HttpResponse::Ok().json(UserResponse::from(user.0))
}

/// What a reader may change about how the dashboard is presented to them.
///
/// Every field is doubly optional, and both levels are used: absent means
/// "leave it", `null` means "clear it". `#[serde(default)]` with
/// `deserialize_with` is what keeps those distinguishable, because plain
/// `Option<Option<T>>` collapses a missing key and an explicit null.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdatePreferencesRequest {
    #[serde(default, deserialize_with = "deserialize_optional_field")]
    pub language: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_optional_field")]
    pub timezone: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_optional_field")]
    pub clock_24h: Option<Option<bool>>,
}

fn deserialize_optional_field<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    use serde::Deserialize as _;
    Ok(Some(Option::<T>::deserialize(deserializer)?))
}

/// Whether `value` is shaped like a BCP-47 language tag.
///
/// Shape, not membership: `pt-BR` passes even though this server has no idea
/// whether any dashboard renders Portuguese. Rustrak's API is usable without
/// the dashboard, so hard-coding that dashboard's locale list here would mean
/// redeploying the server to add a language to a frontend.
fn is_language_tag(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 35
        && value
            .split('-')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// Whether `value` is shaped like an IANA timezone name (`Area/Location`).
///
/// Same reasoning, plus one of its own: the tz database changes without this
/// server being rebuilt, so a fixed list would go stale on its own.
fn is_time_zone_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.split('/').all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '+')
        })
}

#[cfg_attr(feature = "openapi", utoipa::path(
    patch,
    path = "/auth/me",
    operation_id = "auth.updateCurrentUser",
    tag = "Auth",
    request_body = UpdatePreferencesRequest,
    responses(
        (status = 200, description = "Updated user", body = UserResponse),
        (status = 400, description = "Malformed language tag or timezone", body = crate::error::ErrorResponse),
        (status = 401, description = "Not authenticated", body = crate::error::ErrorResponse),
    ),
    security(("session_cookie" = [])),
))]
/// Update the current user's presentation preferences
pub async fn update_current_user(
    user: AuthenticatedUser,
    pool: web::Data<DbPool>,
    body: web::Json<UpdatePreferencesRequest>,
) -> AppResult<HttpResponse> {
    let body = body.into_inner();

    // Only a present, non-null value is checked. Absent leaves the column
    // alone and `null` clears it, and neither is a value to validate.
    if let Some(Some(language)) = body.language.as_ref()
        && !is_language_tag(language)
    {
        return Err(AppError::Validation("Invalid language tag".to_string())
            .with_field("language", FieldErrorCode::Invalid));
    }
    if let Some(Some(timezone)) = body.timezone.as_ref()
        && !is_time_zone_name(timezone)
    {
        return Err(AppError::Validation("Invalid timezone name".to_string())
            .with_field("timezone", FieldErrorCode::Invalid));
    }

    UsersService::update_preferences(
        pool.get_ref(),
        user.0.id,
        body.language,
        body.timezone,
        body.clock_24h,
    )
    .await?;

    let updated = UsersService::get_by_id(pool.get_ref(), user.0.id)
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    Ok(HttpResponse::Ok().json(UserResponse::from(updated)))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/auth/me/password",
    operation_id = "auth.changePassword",
    tag = "Auth",
    request_body = ChangePasswordRequest,
    responses(
        (status = 204, description = "Password changed"),
        (status = 400, description = "Wrong current password or empty new password", body = crate::error::ErrorResponse),
        (status = 401, description = "Not authenticated", body = crate::error::ErrorResponse),
    ),
    security(("session_cookie" = [])),
))]
/// Change the current user's password. Every other session of the user ends;
/// this one continues under a new id.
pub async fn change_password(
    user: AuthenticatedUser,
    pool: web::Data<DbPool>,
    session: Session,
    body: web::Json<ChangePasswordRequest>,
) -> AppResult<HttpResponse> {
    let user_id = user.0.id;
    UsersService::change_password(
        pool.get_ref(),
        user.0,
        &body.current_password,
        &body.new_password,
    )
    .await?;
    auth::set_user_session(&session, user_id)?;
    Ok(HttpResponse::NoContent().finish())
}

#[cfg(feature = "openapi")]
#[derive(OpenApi)]
#[openapi(
    paths(
        accept_invitation,
        get_invitation,
        login,
        sso_config,
        sso_start,
        sso_callback,
        sso_link,
        confirm_sso_link,
        logout,
        get_current_user,
        update_current_user,
        change_password
    ),
    components(schemas(
        crate::models::LoginRequest,
        crate::models::ChangePasswordRequest,
        crate::models::AcceptInvitation,
        AuthResponse,
        UserResponse,
        SsoConfigResponse,
        SsoStartResponse,
        SsoLinkResponse,
        ConfirmSsoLinkRequest,
        UpdatePreferencesRequest,
        InvitationInfoResponse,
    ))
)]
pub struct AuthApi;

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(
        web::scope("/auth")
            .route("/accept-invitation", web::post().to(accept_invitation))
            .route("/invitation/{token}", web::get().to(get_invitation))
            .route("/login", web::post().to(login))
            .route(
                "/login/two-factor",
                web::post().to(super::two_factor::complete_sign_in),
            )
            .route("/sso/config", web::get().to(sso_config))
            .route("/sso/start", web::post().to(sso_start))
            .route("/sso/callback", web::get().to(sso_callback))
            .route("/sso/link", web::get().to(sso_link))
            .route("/sso/link", web::post().to(confirm_sso_link))
            .route("/logout", web::post().to(logout))
            .route("/me", web::get().to(get_current_user))
            .route("/me", web::patch().to(update_current_user))
            .route("/me/password", web::post().to(change_password))
            .configure(super::two_factor::configure_me),
    );
}
