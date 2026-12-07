//! Two-factor sign-in (TOTP): the second step of a password login, the
//! signed-in user's own setup under `/auth/me/two-factor`, and an admin's
//! reset of someone who lost their authenticator.
//!
//! Every way in asks for the code once it is on: a password login, an SSO
//! login and the confirmation of an SSO link. `OIDC_TRUST_PROVIDER_MFA` lets
//! an SSO login whose ID token says the provider asked for several factors
//! skip it.

use actix_session::Session;
use actix_web::{HttpResponse, web};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::auth::{self, ApiActor, AuthenticatedUser};
use crate::config::Config;
use crate::db::DbPool;
use crate::error::{AppError, AppResult, FieldErrorCode};
use crate::models::User;
use crate::models::rbac::{Action, Resource};
use crate::services::security_email::{self, SecurityNotice};
use crate::services::two_factor::{self, TwoFactorService};
use crate::services::{LoginLimiter, TwoFactorLimiter, UsersService};

use super::auth::AuthResponse;

/// A password sign-in waiting for its code. In the server-side session, so
/// the browser can neither read nor forge it.
const PENDING_KEY: &str = "two_factor_pending";
/// The secret of a setup waiting for its first code, with whose it is.
const SETUP_KEY: &str = "two_factor_setup";
/// How long the code step stays open after the password.
const PENDING_TTL_SECONDS: i64 = 5 * 60;
/// The name an authenticator app lists the account under.
const ISSUER: &str = "Rustrak";

/// Signing in keeps the session's state under its new id, so a setup
/// names its user: another account signed in in the same browser must not
/// turn its own on with a secret the first one saw.
#[derive(Serialize, Deserialize)]
struct PendingSetup {
    user_id: i32,
    secret: String,
}

#[derive(Serialize, Deserialize)]
struct PendingSignIn {
    user_id: i32,
    expires_at: i64,
    /// SHA-256 of the password hash the password was checked against. The
    /// session holds no `user_id` yet, so revoking the user's sessions on a
    /// new password cannot reach it; a changed hash ends it instead.
    password: String,
}

fn password_fingerprint(user: &User) -> String {
    hex::encode(Sha256::digest(user.password_hash.as_bytes()))
}

/// The answer to a correct password for an account with two-factor sign-in.
#[derive(Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TwoFactorChallengeResponse {
    /// Always true. After a password or SSO login, the code from the
    /// authenticator app, or a recovery code, goes to
    /// `POST /auth/login/two-factor`; after `POST /auth/sso/link`, send the
    /// password again with the code to that same endpoint.
    pub two_factor_required: bool,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TwoFactorCodeRequest {
    /// Six digits from the authenticator app, or a recovery code.
    pub code: String,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TwoFactorEnableRequest {
    /// Six digits from the authenticator app, from the secret of the setup.
    pub code: String,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ConfirmPasswordRequest {
    /// The signed-in user's current password.
    pub password: String,
}

#[derive(Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TwoFactorStatusResponse {
    pub enabled: bool,
    /// When it was turned on, or `null` while it is off.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub enabled_at: Option<DateTime<Utc>>,
    /// Recovery codes not used yet; 0 while it is off.
    pub recovery_codes_remaining: i64,
}

#[derive(Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TwoFactorSetupResponse {
    /// The base32 secret, for typing into an app that cannot scan.
    pub secret: String,
    /// The `otpauth://` URI to show as a QR code.
    pub otpauth_uri: String,
}

#[derive(Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RecoveryCodesResponse {
    /// Shown this once: only their hashes are kept.
    pub recovery_codes: Vec<String>,
}

/// Opens the code step for `user_id`, under a fresh session id. Whoever was
/// signed in in this browser before is signed out.
pub(crate) fn start_pending_sign_in(session: &Session, user: &User) -> AppResult<()> {
    session.remove(auth::session::SESSION_USER_ID_KEY);
    session.renew();
    session
        .insert(
            PENDING_KEY,
            PendingSignIn {
                user_id: user.id,
                expires_at: Utc::now().timestamp() + PENDING_TTL_SECONDS,
                password: password_fingerprint(user),
            },
        )
        .map_err(|e| AppError::Internal(format!("Failed to store pending sign-in: {e}")))
}

fn incorrect_code() -> AppError {
    AppError::Unauthorized("Invalid two-factor code".to_string())
        .with_field("code", FieldErrorCode::Incorrect)
}

/// Argon2 off the Actix worker.
async fn password_matches(user: User, password: &str) -> AppResult<bool> {
    let password = password.to_string();
    tokio::task::spawn_blocking(move || user.verify_password(&password))
        .await
        .map_err(|e| AppError::Internal(format!("Password check task failed: {e}")))?
}

/// A wrong password blames the `password` field. Each try spends the
/// account's password login budget, so a stolen session cannot guess its way
/// past the password to turn the second factor off.
async fn confirm_password(limiter: &LoginLimiter, user: User, password: &str) -> AppResult<()> {
    limiter
        .attempt(&user.email)
        .map_err(AppError::TooManyRequests)?;
    if password_matches(user, password).await? {
        Ok(())
    } else {
        Err(AppError::Validation("Password is incorrect".to_string())
            .with_field("password", FieldErrorCode::Incorrect))
    }
}

/// Takes one code attempt for `user_id`. The attempt that locks the account
/// tells its owner: whoever made it got past the first factor.
async fn take_code_attempt(
    pool: &DbPool,
    limiter: &TwoFactorLimiter,
    config: &Config,
    user_id: i32,
) -> AppResult<()> {
    let Err(lockout) = limiter.attempt(user_id) else {
        return Ok(());
    };
    // The email is a courtesy: a failed lookup still answers with the lockout.
    if lockout.first {
        match UsersService::get_by_id(pool, user_id).await {
            Ok(Some(user)) => security_email::notify(
                pool,
                &config.smtp,
                &user.email,
                SecurityNotice::TooManyCodes,
            ),
            Ok(None) => {}
            Err(e) => log::warn!("No lockout email for user {user_id}: {e}"),
        }
    }
    Err(AppError::TooManyRequests(lockout.retry_after))
}

/// Confirming an SSO link signs in, and from then on the provider alone
/// does, so an account with two-factor sign-in needs its code there too, not
/// only its password. `Some` is the answer to send instead of linking: 202
/// when no code came with the password, as `POST /auth/login` answers.
pub(crate) async fn second_factor_for_link(
    pool: &DbPool,
    limiter: &TwoFactorLimiter,
    config: &Config,
    user_id: i32,
    password: &str,
    code: Option<&str>,
) -> AppResult<Option<HttpResponse>> {
    if !TwoFactorService::is_enabled(pool, user_id).await? {
        return Ok(None);
    }
    // The password first: whether the account has a second factor is not
    // for someone who does not know it.
    let invalid = || AppError::Unauthorized("Invalid credentials".to_string());
    let user = UsersService::get_by_id(pool, user_id)
        .await?
        .ok_or_else(invalid)?;
    if !password_matches(user, password).await? {
        return Err(invalid());
    }
    let Some(code) = code else {
        return Ok(Some(HttpResponse::Accepted().json(
            TwoFactorChallengeResponse {
                two_factor_required: true,
            },
        )));
    };
    take_code_attempt(pool, limiter, config, user_id).await?;
    if !TwoFactorService::verify(pool, user_id, code).await? {
        return Err(incorrect_code());
    }
    limiter.refund(user_id);
    Ok(None)
}

#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/auth/login/two-factor",
    operation_id = "auth.completeTwoFactorLogin",
    tag = "Auth",
    request_body = TwoFactorCodeRequest,
    responses(
        (status = 200, description = "Logged in", body = AuthResponse),
        (status = 401, description = "Wrong, reused or expired code, or no sign-in is waiting for one", body = crate::error::ErrorResponse),
        (status = 429, description = "Five wrong codes for this account in the last fifteen minutes; `Retry-After` says when to try again", body = crate::error::ErrorResponse),
    ),
    security(()),
))]
/// Complete a password or SSO login with a code from the authenticator app
/// or a recovery code. A recovery code works once.
pub async fn complete_sign_in(
    pool: web::Data<DbPool>,
    limiter: web::Data<TwoFactorLimiter>,
    config: web::Data<Config>,
    session: Session,
    body: web::Json<TwoFactorCodeRequest>,
) -> AppResult<HttpResponse> {
    // A value that no longer deserializes was stored by another version:
    // the same answer as nothing pending.
    let pending = session
        .get::<PendingSignIn>(PENDING_KEY)
        .ok()
        .flatten()
        .ok_or_else(|| {
            AppError::Unauthorized("No sign-in is waiting for a two-factor code".to_string())
        })?;
    if pending.expires_at <= Utc::now().timestamp() {
        session.remove(PENDING_KEY);
        return Err(AppError::Unauthorized(
            "The sign-in expired; enter your password again".to_string(),
        ));
    }

    // Before the code, so a code is not spent on a sign-in that cannot end,
    // and before the attempt, so a stale sign-in spends none.
    let user = UsersService::get_by_id(pool.get_ref(), pending.user_id)
        .await?
        .ok_or_else(|| AppError::Unauthorized("User not found".to_string()))?;
    user.ensure_active()?;
    if password_fingerprint(&user) != pending.password {
        session.remove(PENDING_KEY);
        return Err(AppError::Unauthorized(
            "The password changed; enter the new one".to_string(),
        ));
    }

    // Per account, not per session: a new password login must not reset the
    // count of guesses at six digits. Taken before the check, so guesses sent
    // at once each spend one, and handed back when the code was right.
    take_code_attempt(pool.get_ref(), &limiter, &config, pending.user_id).await?;

    if !TwoFactorService::verify(pool.get_ref(), pending.user_id, &body.code).await? {
        return Err(incorrect_code());
    }

    limiter.refund(user.id);
    session.remove(PENDING_KEY);
    // The code is spent: a failed write of this metadata must not cost the
    // sign-in it was spent on.
    if let Err(e) = UsersService::update_last_login(pool.get_ref(), user.id).await {
        log::warn!("Could not record the last login of user {}: {e}", user.id);
    }
    // As for every sign-in here, the session is stored once the handler
    // returns: a reset or a new password that commits after the checks above
    // does not reach it. Closing that needs sessions to carry a revocation
    // generation, which is the session model's to add, for every way in.
    auth::set_user_session(&session, user.id)?;
    Ok(HttpResponse::Ok().json(AuthResponse { user: user.into() }))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/auth/me/two-factor",
    operation_id = "auth.getTwoFactor",
    tag = "Auth",
    responses(
        (status = 200, description = "Two-factor state of the current user", body = TwoFactorStatusResponse),
        (status = 401, description = "Not authenticated", body = crate::error::ErrorResponse),
    ),
    security(("session_cookie" = [])),
))]
/// Whether the current user has two-factor sign-in on.
pub async fn get_status(
    user: AuthenticatedUser,
    pool: web::Data<DbPool>,
) -> AppResult<HttpResponse> {
    let status = TwoFactorService::status(pool.get_ref(), user.0.id).await?;
    let response = match status {
        Some(s) => TwoFactorStatusResponse {
            enabled: true,
            enabled_at: Some(s.enabled_at),
            recovery_codes_remaining: s.recovery_codes_remaining,
        },
        None => TwoFactorStatusResponse {
            enabled: false,
            enabled_at: None,
            recovery_codes_remaining: 0,
        },
    };
    Ok(HttpResponse::Ok().json(response))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/auth/me/two-factor/setup",
    operation_id = "auth.setupTwoFactor",
    tag = "Auth",
    request_body = ConfirmPasswordRequest,
    responses(
        (status = 200, description = "A new secret, not active until a code confirms it", body = TwoFactorSetupResponse),
        (status = 400, description = "Wrong password", body = crate::error::ErrorResponse),
        (status = 401, description = "Not authenticated", body = crate::error::ErrorResponse),
        (status = 409, description = "Two-factor sign-in is already on", body = crate::error::ErrorResponse),
        (status = 429, description = "Too many password attempts for this account; `Retry-After` says when to try again", body = crate::error::ErrorResponse),
    ),
    security(("session_cookie" = [])),
))]
/// Start turning two-factor sign-in on: a new secret for the authenticator
/// app, kept in this session until `POST /auth/me/two-factor/enable` confirms
/// a code from it.
pub async fn setup(
    user: AuthenticatedUser,
    pool: web::Data<DbPool>,
    limiter: web::Data<LoginLimiter>,
    session: Session,
    body: web::Json<ConfirmPasswordRequest>,
) -> AppResult<HttpResponse> {
    let user = user.0;
    if TwoFactorService::is_enabled(pool.get_ref(), user.id).await? {
        return Err(AppError::Conflict(
            "Two-factor sign-in is already on".to_string(),
        ));
    }
    let (user_id, email) = (user.id, user.email.clone());
    confirm_password(&limiter, user, &body.password).await?;

    let secret = two_factor::generate_secret();
    session
        .insert(
            SETUP_KEY,
            PendingSetup {
                user_id,
                secret: secret.clone(),
            },
        )
        .map_err(|e| AppError::Internal(format!("Failed to store two-factor setup: {e}")))?;
    Ok(HttpResponse::Ok().json(TwoFactorSetupResponse {
        otpauth_uri: two_factor::otpauth_uri(ISSUER, &email, &secret),
        secret,
    }))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/auth/me/two-factor/enable",
    operation_id = "auth.enableTwoFactor",
    tag = "Auth",
    request_body = TwoFactorEnableRequest,
    responses(
        (status = 200, description = "Two-factor sign-in is on and every other session ended; the recovery codes are shown this once", body = RecoveryCodesResponse),
        (status = 400, description = "Wrong code", body = crate::error::ErrorResponse),
        (status = 401, description = "Not authenticated", body = crate::error::ErrorResponse),
        (status = 404, description = "No setup is in progress in this session", body = crate::error::ErrorResponse),
        (status = 409, description = "Two-factor sign-in is already on", body = crate::error::ErrorResponse),
    ),
    security(("session_cookie" = [])),
))]
/// Turn two-factor sign-in on with a code from the secret of the setup.
/// Every other session of the user ends.
pub async fn enable(
    user: AuthenticatedUser,
    pool: web::Data<DbPool>,
    config: web::Data<Config>,
    session: Session,
    body: web::Json<TwoFactorEnableRequest>,
) -> AppResult<HttpResponse> {
    let secret = session
        .get::<PendingSetup>(SETUP_KEY)
        .ok()
        .flatten()
        .filter(|setup| setup.user_id == user.0.id)
        .map(|setup| setup.secret)
        .ok_or_else(|| AppError::NotFound("No two-factor setup is in progress".to_string()))?;
    let key = two_factor::base32_decode(&secret)
        .ok_or_else(|| AppError::Internal("Two-factor setup secret is not base32".to_string()))?;
    let step = two_factor::matching_step(
        &key,
        &two_factor::compact_code(&body.code),
        two_factor::step_at(Utc::now().timestamp()),
        None,
    )
    .ok_or_else(|| {
        AppError::Validation("Invalid two-factor code".to_string())
            .with_field("code", FieldErrorCode::Incorrect)
    })?;

    let codes = TwoFactorService::enable(pool.get_ref(), user.0.id, &secret, step).await?;
    session.remove(SETUP_KEY);
    // A session opened with the password alone may be someone else's; this
    // one goes on under a new id.
    auth::set_user_session(&session, user.0.id)?;
    security_email::notify(
        pool.get_ref(),
        &config.smtp,
        &user.0.email,
        SecurityNotice::TwoFactorOn,
    );
    Ok(HttpResponse::Ok().json(RecoveryCodesResponse {
        recovery_codes: codes,
    }))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/auth/me/two-factor/recovery-codes",
    operation_id = "auth.regenerateRecoveryCodes",
    tag = "Auth",
    request_body = ConfirmPasswordRequest,
    responses(
        (status = 200, description = "New recovery codes; the old ones stop working", body = RecoveryCodesResponse),
        (status = 400, description = "Wrong password", body = crate::error::ErrorResponse),
        (status = 401, description = "Not authenticated", body = crate::error::ErrorResponse),
        (status = 404, description = "Two-factor sign-in is off", body = crate::error::ErrorResponse),
        (status = 429, description = "Too many password attempts for this account; `Retry-After` says when to try again", body = crate::error::ErrorResponse),
    ),
    security(("session_cookie" = [])),
))]
/// Replace the current user's recovery codes.
pub async fn regenerate_recovery_codes(
    user: AuthenticatedUser,
    pool: web::Data<DbPool>,
    limiter: web::Data<LoginLimiter>,
    config: web::Data<Config>,
    body: web::Json<ConfirmPasswordRequest>,
) -> AppResult<HttpResponse> {
    let (user_id, email) = (user.0.id, user.0.email.clone());
    if !TwoFactorService::is_enabled(pool.get_ref(), user_id).await? {
        return Err(AppError::NotFound("Two-factor sign-in is off".to_string()));
    }
    confirm_password(&limiter, user.0, &body.password).await?;
    // Checked again with the write: it may have been turned off meanwhile.
    let codes = TwoFactorService::regenerate_recovery_codes(pool.get_ref(), user_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Two-factor sign-in is off".to_string()))?;
    security_email::notify(
        pool.get_ref(),
        &config.smtp,
        &email,
        SecurityNotice::RecoveryCodesRegenerated,
    );
    Ok(HttpResponse::Ok().json(RecoveryCodesResponse {
        recovery_codes: codes,
    }))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/auth/me/two-factor/disable",
    operation_id = "auth.disableTwoFactor",
    tag = "Auth",
    request_body = ConfirmPasswordRequest,
    responses(
        (status = 204, description = "Two-factor sign-in is off"),
        (status = 400, description = "Wrong password", body = crate::error::ErrorResponse),
        (status = 401, description = "Not authenticated", body = crate::error::ErrorResponse),
        (status = 404, description = "Two-factor sign-in was already off", body = crate::error::ErrorResponse),
        (status = 429, description = "Too many password attempts for this account; `Retry-After` says when to try again", body = crate::error::ErrorResponse),
    ),
    security(("session_cookie" = [])),
))]
/// Turn the current user's two-factor sign-in off.
pub async fn disable(
    user: AuthenticatedUser,
    pool: web::Data<DbPool>,
    limiter: web::Data<LoginLimiter>,
    config: web::Data<Config>,
    body: web::Json<ConfirmPasswordRequest>,
) -> AppResult<HttpResponse> {
    let (user_id, email) = (user.0.id, user.0.email.clone());
    if !TwoFactorService::is_enabled(pool.get_ref(), user_id).await? {
        return Err(AppError::NotFound("Two-factor sign-in is off".to_string()));
    }
    confirm_password(&limiter, user.0, &body.password).await?;
    if !TwoFactorService::disable(pool.get_ref(), user_id).await? {
        return Err(AppError::NotFound("Two-factor sign-in is off".to_string()));
    }
    security_email::notify(
        pool.get_ref(),
        &config.smtp,
        &email,
        SecurityNotice::TwoFactorOff,
    );
    Ok(HttpResponse::NoContent().finish())
}

#[cfg_attr(feature = "openapi", utoipa::path(
    delete,
    path = "/api/team/{user_id}/two-factor",
    operation_id = "team.resetTwoFactor",
    tag = "Team",
    params(("user_id" = i32, Path, description = "User ID")),
    responses(
        (status = 204, description = "Two-factor sign-in is off for the user"),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Forbidden, or the caller's own account", body = crate::error::ErrorResponse),
        (status = 404, description = "User not found, or two-factor sign-in was off", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Turn off a user's two-factor sign-in, for someone who lost their
/// authenticator and recovery codes (needs `users:update`). Their sessions
/// end.
pub async fn reset_for_user(
    pool: web::Data<DbPool>,
    config: web::Data<Config>,
    actor: ApiActor,
    path: web::Path<i32>,
) -> AppResult<HttpResponse> {
    actor.require(Resource::Users, Action::Update, None)?;
    let user_id = path.into_inner();

    // Their own goes through the password, not around it.
    if actor.user_id() == Some(user_id) {
        return Err(AppError::Forbidden(
            "Turn off your own two-factor sign-in from your account settings".to_string(),
        ));
    }
    let target = UsersService::get_by_id(pool.get_ref(), user_id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("User {user_id} not found")))?;
    // As with changing or deleting one: only an owner weakens an owner.
    if target.is_admin() && !actor.is_owner() {
        return Err(AppError::Forbidden(
            "Only an owner can reset an owner's two-factor sign-in".to_string(),
        ));
    }
    if !TwoFactorService::reset(pool.get_ref(), user_id).await? {
        return Err(AppError::NotFound(
            "Two-factor sign-in is off for this user".to_string(),
        ));
    }
    security_email::notify(
        pool.get_ref(),
        &config.smtp,
        &target.email,
        SecurityNotice::TwoFactorReset,
    );
    Ok(HttpResponse::NoContent().finish())
}

/// The `/auth/me/two-factor` routes, inside the `/auth` scope.
pub fn configure_me(cfg: &mut web::ServiceConfig) {
    cfg.route("/me/two-factor", web::get().to(get_status))
        .route("/me/two-factor/setup", web::post().to(setup))
        .route("/me/two-factor/enable", web::post().to(enable))
        .route(
            "/me/two-factor/recovery-codes",
            web::post().to(regenerate_recovery_codes),
        )
        .route("/me/two-factor/disable", web::post().to(disable));
}
