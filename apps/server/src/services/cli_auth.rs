//! Browser sign-in for the CLI: a consent page hands a loopback listener a
//! one-time code, which is redeemed for an ordinary API token (see
//! `routes::cli_auth`).
//!
//! This is deliberately not the `/mcp` OAuth server in [`crate::services::oauth`].
//! That one binds every token to `<PUBLIC_URL>/mcp` and issues `rto_` tokens
//! that `/api` refuses by design. Reusing it would mean a second audience, a
//! second token type and a second set of rules in `ApiActor`. Minting a real
//! API token at the end of the handoff keeps one credential type, and inherits
//! permission narrowing, project scoping, expiry and dashboard revocation.
//!
//! What is reused rather than reimplemented: the PKCE check, the redirect
//! policy and the loopback variable-port rule, all from the OAuth service. A
//! loopback port is never a secret, so PKCE is still required.

use chrono::{DateTime, Utc};
use sha2::Digest;
use sqlx::FromRow;

use crate::db::DbPool;
use crate::error::{AppError, AppResult};

/// How long a code may sit between the redirect and the redeem. Short: the
/// CLI redeems immediately, and a code in a shell history or a log is a
/// credential until it is spent.
const CODE_TTL_SECS: i64 = 60;

/// What the consent page was told the CLI may have. Every field is a ceiling:
/// the token is narrowed further by whatever its owner can already do.
#[derive(Debug, Clone)]
pub struct RequestedScope {
    /// `None`: every project its owner can reach.
    pub project_ids: Option<Vec<i32>>,
    /// Drops every write permission from the token.
    pub read_only: bool,
    /// Days until the minted token expires; `None` for never.
    pub expires_days: Option<i64>,
}

#[derive(Debug, FromRow)]
struct CodeRow {
    user_id: i32,
    code_challenge: String,
    redirect_uri: String,
    project_ids: Option<String>,
    read_only: bool,
    expires_days: Option<i64>,
    expires_at: DateTime<Utc>,
}

/// A code that was just minted: the plaintext (shown once, in the redirect)
/// and what it will issue.
pub struct IssuedCode {
    pub code: String,
}

pub struct CliAuthService;

impl CliAuthService {
    /// Records a pending authorization and returns the code to put in the
    /// redirect. Called only after the user approved on the consent page.
    pub async fn create_code(
        pool: &DbPool,
        user_id: i32,
        code_challenge: &str,
        redirect_uri: &str,
        scope: &RequestedScope,
    ) -> AppResult<IssuedCode> {
        // Checked before insert rather than after: a redirect that cannot be
        // verified must never be redirected to at all.
        if !crate::services::oauth::redirect_allowed(redirect_uri) {
            return Err(AppError::Validation(
                "redirect_uri must be https, a loopback address, or an app scheme".to_string(),
            ));
        }
        if code_challenge.len() != 43 {
            return Err(AppError::Validation(
                "A PKCE code_challenge with method S256 is required".to_string(),
            ));
        }
        let projects =
            match &scope.project_ids {
                Some(ids) => Some(serde_json::to_string(ids).map_err(|e| {
                    AppError::Internal(format!("could not encode project ids: {e}"))
                })?),
                None => None,
            };

        let code = random_code();
        let expires_at = Utc::now() + chrono::Duration::seconds(CODE_TTL_SECS);
        sqlx::query(
            "INSERT INTO cli_authorization_codes \
             (code_hash, user_id, code_challenge, redirect_uri, project_ids, read_only, expires_days, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(hash(&code))
        .bind(user_id)
        .bind(code_challenge)
        .bind(redirect_uri)
        .bind(projects)
        .bind(scope.read_only)
        .bind(scope.expires_days)
        .bind(expires_at)
        .execute(pool)
        .await?;

        Ok(IssuedCode { code })
    }

    /// Spends a code, returning its owner and what to issue, or `None` when
    /// the code is unknown, expired or already spent. A code is deleted as it
    /// is read, so two redeems of one code cannot both succeed.
    pub async fn redeem_code(
        pool: &DbPool,
        code: &str,
        code_verifier: &str,
        redirect_uri: &str,
    ) -> AppResult<Option<(i32, RequestedScope)>> {
        let mut tx = pool.begin().await?;
        let Some(row) = sqlx::query_as::<_, CodeRow>(
            "DELETE FROM cli_authorization_codes WHERE code_hash = $1 \
             RETURNING user_id, code_challenge, redirect_uri, project_ids, read_only, \
             expires_days, expires_at",
        )
        .bind(hash(code))
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(None);
        };

        if row.expires_at <= Utc::now()
            || row.redirect_uri != redirect_uri
            || !crate::services::oauth::pkce_matches(code_verifier, &row.code_challenge)
        {
            // A wrong verifier burns the code, which is what PKCE is for: a
            // stolen code must not be retryable. The row was deleted above but
            // this transaction has not committed, so returning here would roll
            // that delete back and leave the code live. Commit first.
            tx.commit().await?;
            return Ok(None);
        }

        let project_ids: Option<Vec<i32>> = match row.project_ids {
            Some(raw) => Some(serde_json::from_str(&raw).map_err(|e| {
                AppError::Internal(format!("stored project ids are not JSON: {e}"))
            })?),
            None => None,
        };

        tx.commit().await?;
        Ok(Some((
            row.user_id,
            RequestedScope {
                project_ids,
                read_only: row.read_only,
                expires_days: row.expires_days,
            },
        )))
    }

    /// Removes codes that can no longer be redeemed. Called by the scheduler
    /// with the other purges, so a consent page left open does not accumulate
    /// rows forever.
    pub async fn purge_expired(pool: &DbPool) -> AppResult<u64> {
        let result = sqlx::query("DELETE FROM cli_authorization_codes WHERE expires_at <= $1")
            .bind(Utc::now())
            .execute(pool)
            .await?;
        Ok(result.rows_affected())
    }
}

/// The token a scope asks for, as the token service takes it.
///
/// `read_only` becomes an explicit permission list holding only reads, because
/// the absent list means "everything the owner can do" — the opposite of what
/// the consent page offered.
pub fn token_request(
    scope: &RequestedScope,
    description: Option<String>,
) -> crate::models::CreateAuthToken {
    use crate::models::rbac::{Action, Resource};

    let permissions = scope.read_only.then(|| {
        Resource::ALL
            .iter()
            .map(|resource| crate::models::Permission {
                resource: *resource,
                action: Action::Read,
            })
            .collect()
    });

    crate::models::CreateAuthToken {
        description,
        permissions,
        plugin_permissions: Vec::new(),
        project_ids: scope.project_ids.clone(),
        expires_at: scope
            .expires_days
            .map(|days| Utc::now() + chrono::Duration::days(days)),
    }
}

fn hash(secret: &str) -> String {
    hex::encode(sha2::Sha256::digest(secret.as_bytes()))
}

/// 32 random bytes, hex. Long enough that guessing is not a concern, and the
/// same shape the rest of the crate's secrets use.
fn random_code() -> String {
    use rand::RngExt;
    let bytes: [u8; 32] = rand::rng().random();
    hex::encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::rbac::Action;

    #[test]
    fn a_read_only_scope_is_only_reads() {
        let request = token_request(
            &RequestedScope {
                project_ids: Some(vec![7]),
                read_only: true,
                expires_days: Some(30),
            },
            Some("rustrak CLI".into()),
        );
        let permissions = request
            .permissions
            .expect("read-only names its permissions");
        assert!(!permissions.is_empty());
        assert!(
            permissions.iter().all(|p| p.action == Action::Read),
            "a read-only token must not carry a write"
        );
        assert_eq!(request.project_ids, Some(vec![7]));
        assert!(request.expires_at.is_some());
    }

    /// The absent permission list means "everything the owner can do", so a
    /// full-access scope must leave it absent rather than send a list.
    #[test]
    fn a_full_access_scope_leaves_permissions_absent() {
        let request = token_request(
            &RequestedScope {
                project_ids: None,
                read_only: false,
                expires_days: None,
            },
            None,
        );
        assert!(request.permissions.is_none());
        assert!(request.project_ids.is_none());
        assert!(request.expires_at.is_none());
    }

    #[test]
    fn a_code_is_32_hex_bytes_and_unique() {
        let a = random_code();
        let b = random_code();
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn a_code_is_stored_only_as_its_hash() {
        let code = random_code();
        assert_eq!(hash(&code).len(), 64);
        assert_ne!(hash(&code), code);
        assert_eq!(hash(&code), hash(&code));
    }
}
