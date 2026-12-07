use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};

/// One Argon2 run at a time. Each takes its 19 MiB block (the default
/// `m_cost`) for the whole hash, so simultaneous logins added up to a peak of
/// 19 MiB each; serialized, a login waits for the one before it instead.
fn argon2<T>(run: impl FnOnce(&Argon2) -> T) -> T {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(|p| p.into_inner());
    run(&Argon2::default())
}
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

use crate::error::AppError;

/// Instance-wide role for a user.
///
/// `Admin` has full access to every project and to team management.
/// `Member` only sees projects they are a member of (see `ProjectRole`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum UserRole {
    Admin,
    Member,
}

impl UserRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            UserRole::Admin => "admin",
            UserRole::Member => "member",
        }
    }

    /// Lenient parse from the DB string. Unknown values fall back to the
    /// least-privileged role (`Member`) so a bad value never grants admin.
    pub fn from_db(s: &str) -> Self {
        match s {
            "admin" => UserRole::Admin,
            _ => UserRole::Member,
        }
    }

    /// Strict parse for untrusted input (request bodies). Unknown → `None`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "admin" => Some(UserRole::Admin),
            "member" => Some(UserRole::Member),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct User {
    pub id: i32,
    pub email: String,
    #[serde(skip_serializing)]
    pub password_hash: String,
    pub is_active: bool,
    pub role: String,
    pub created_at: DateTime<Utc>,
    pub last_login: Option<DateTime<Utc>>,
    /// The dashboard language this user chose, or `None` if they never have.
    ///
    /// `None` is not "English": it is what lets a consumer fall back to the
    /// reader's `Accept-Language` instead of forcing a default on someone who
    /// never opened the setting.
    pub language: Option<String>,
    /// The IANA timezone this user chose, or `None` if they never have.
    pub timezone: Option<String>,
    /// Whether this user wants a 24-hour clock, or `None` if they never chose.
    ///
    /// `None` is not "12-hour": it leaves the clock to the reader's language.
    pub clock_24h: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct CreateUserRequest {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

impl User {
    /// Fails for a disabled account, which must not authenticate by any means.
    pub fn ensure_active(&self) -> Result<(), AppError> {
        if self.is_active {
            Ok(())
        } else {
            Err(AppError::Unauthorized("Account is disabled".to_string()))
        }
    }

    /// Canonical form for storage: trimmed, ASCII letters lowercased.
    ///
    /// ASCII-only so it agrees with SQLite's `LOWER()`, which the lookup in
    /// `UsersService::get_by_email` relies on.
    pub fn normalize_email(email: &str) -> String {
        email.trim().to_ascii_lowercase()
    }

    /// Hash a password using Argon2id
    pub fn hash_password(password: &str) -> Result<String, AppError> {
        let hash = argon2(|a| a.hash_password(password.as_bytes()))
            .map_err(|e| AppError::Internal(format!("Password hashing failed: {}", e)))?;
        Ok(hash.to_string())
    }

    /// Verify a password against the stored hash. An account created ahead
    /// of its first SSO sign-in stores an empty hash and matches nothing.
    pub fn verify_password(&self, password: &str) -> Result<bool, AppError> {
        if !self.has_password() {
            Self::verify_dummy_password(password);
            return Ok(false);
        }
        let parsed_hash = PasswordHash::new(&self.password_hash)
            .map_err(|e| AppError::Internal(format!("Invalid password hash: {}", e)))?;
        Ok(argon2(|a| a.verify_password(password.as_bytes(), &parsed_hash)).is_ok())
    }

    /// False for an account created ahead for SSO (`POST /api/team`), which
    /// stores an empty hash: nobody can ever set its password.
    pub fn has_password(&self) -> bool {
        !self.password_hash.is_empty()
    }

    /// Spends the same Argon2 verification as [`User::verify_password`] on a
    /// throwaway hash, so a login for an unknown email takes as long as a
    /// wrong password and response time does not reveal which accounts exist.
    pub fn verify_dummy_password(password: &str) {
        // A random value nobody knows, hashed once per process. Hashing with
        // the default parameters cannot fail; if it ever did, a silent skip
        // would reopen the timing gap, so it panics.
        static DUMMY_HASH: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
            User::hash_password(&uuid::Uuid::new_v4().to_string()).expect("hash a random value")
        });
        let hash = PasswordHash::new(&DUMMY_HASH).expect("parse our own Argon2 hash");
        let _ = argon2(|a| a.verify_password(password.as_bytes(), &hash));
    }

    /// Typed global role.
    pub fn role(&self) -> UserRole {
        UserRole::from_db(&self.role)
    }

    /// Convenience: is this user an instance admin?
    pub fn is_admin(&self) -> bool {
        matches!(self.role(), UserRole::Admin)
    }
}

/// Validated identity claims used to resolve a local account.
pub struct OidcIdentity {
    pub issuer: String,
    pub subject: String,
    pub email: String,
    pub email_verified: bool,
    /// Groups the provider asserted for this login, from `OIDC_GROUPS_CLAIM`.
    pub groups: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_role_roundtrips_through_db_string() {
        assert_eq!(UserRole::from_db(UserRole::Admin.as_str()), UserRole::Admin);
        assert_eq!(
            UserRole::from_db(UserRole::Member.as_str()),
            UserRole::Member
        );
    }

    #[test]
    fn unknown_role_falls_back_to_member() {
        assert_eq!(UserRole::from_db("superuser"), UserRole::Member);
        assert_eq!(UserRole::from_db(""), UserRole::Member);
    }

    #[test]
    fn email_normalizes_to_trimmed_lowercase() {
        assert_eq!(
            User::normalize_email("User@Example.com"),
            "user@example.com"
        );
        assert_eq!(
            User::normalize_email("  USER@EXAMPLE.COM  "),
            "user@example.com"
        );
    }

    #[test]
    fn email_normalization_folds_ascii_only() {
        // Matches SQLite's LOWER(), which leaves non-ASCII letters untouched.
        assert_eq!(
            User::normalize_email("Üser@Example.com"),
            "Üser@example.com"
        );
    }

    fn user_with_hash(password_hash: &str) -> User {
        User {
            id: 1,
            email: "a@example.com".into(),
            password_hash: password_hash.into(),
            is_active: true,
            role: "member".into(),
            created_at: Utc::now(),
            last_login: None,
            language: None,
            timezone: None,
            clock_24h: None,
        }
    }

    #[test]
    fn password_roundtrips_through_hash_and_verify() {
        let hash = User::hash_password("hunter42").unwrap();
        assert!(hash.starts_with("$argon2id$v=19$"));
        let user = user_with_hash(&hash);
        assert!(user.verify_password("hunter42").unwrap());
        assert!(!user.verify_password("hunter43").unwrap());
    }

    #[test]
    fn hashes_written_by_argon2_0_5_still_verify() {
        // Produced with argon2 0.5.3 for "correct horse battery staple".
        let legacy = "$argon2id$v=19$m=19456,t=2,p=1$a3PYmB2M+IrrehO7MdwvLA$ctbNYOFfMLfV8AS53fAY+IiSE6FSVQ8f6f20o5C5pH4";
        let user = user_with_hash(legacy);
        assert!(
            user.verify_password("correct horse battery staple")
                .unwrap()
        );
        assert!(!user.verify_password("wrong").unwrap());
    }

    #[test]
    fn malformed_stored_hash_is_an_internal_error() {
        let user = user_with_hash("not-a-phc-string");
        assert!(matches!(
            user.verify_password("anything"),
            Err(AppError::Internal(_))
        ));
    }

    #[test]
    fn an_account_without_a_password_matches_none() {
        let user = user_with_hash("");
        assert!(!user.verify_password("").unwrap());
        assert!(!user.verify_password("anything").unwrap());
    }
}
