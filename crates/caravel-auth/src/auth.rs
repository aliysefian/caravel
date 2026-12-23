//! Accounts and sessions (ADR-0021).
//!
//! * Passwords: Argon2id (library defaults), PHC strings, 12-char minimum.
//! * Sessions: 256-bit random token in an `HttpOnly; SameSite=Strict` cookie;
//!   only its SHA-256 is stored, so a database leak does not yield usable
//!   sessions. Idle and absolute expiry are enforced server-side.
//! * CSRF: per-session synchronizer token, required in `X-CSRF-Token` on every
//!   state-changing request, plus an `Origin` check.
//!
//! The cookie/CSRF enforcement itself lives in `caravel-admin`'s session glue
//! (`caravel_admin::SessionAuthenticator`); this module owns the tables, the
//! password rules and account creation.

use std::sync::OnceLock;

use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};
use sea_orm::entity::prelude::*;
use sea_orm::{ActiveValue::Set, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MIN_PASSWORD_LEN: usize = 12;
pub const MAX_PASSWORD_BYTES: usize = 1024;
pub const MAX_USERNAME_LEN: usize = 150;

pub mod user {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "admin_users")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        #[sea_orm(unique)]
        pub username: String,
        pub password_hash: String,
        pub is_active: bool,
        pub created_at: i64,
        /// Gates the `/admin/` surface (ADR-0021): a valid session of a non-staff
        /// account is a 403 on every admin route. Orthogonal to [`Model::is_superuser`],
        /// which gates what a staff account may do inside it.
        pub is_staff: bool,
        pub is_superuser: bool,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

pub mod session {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "admin_sessions")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        #[sea_orm(unique)]
        pub token_hash: String,
        pub user_id: i32,
        pub csrf_token: String,
        pub created_at: i64,
        pub last_seen_at: i64,
        pub expires_at: i64,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AuthError {
    #[error("{0}")]
    Invalid(String),
    #[error("a user with that username already exists")]
    Duplicate,
    #[error("database error: {0}")]
    Db(#[from] DbErr),
    #[error("password hashing failed")]
    Hash,
}

/// Current time as Unix seconds (UTC): the unit of every timestamp the admin stores.
pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

pub fn hash_password(password: &str) -> Result<String, AuthError> {
    Argon2::default().hash_password(password.as_bytes()).map(|h| h.to_string()).map_err(|_| AuthError::Hash)
}

/// `false` for a wrong password *and* for an unparsable stored hash.
pub fn verify_password(password: &str, stored: &str) -> bool {
    if password.len() > MAX_PASSWORD_BYTES {
        return false;
    }
    match PasswordHash::new(stored) {
        Ok(parsed) => Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok(),
        Err(_) => false,
    }
}

/// Verify against a throwaway hash so unknown usernames cost the same as
/// wrong passwords.
pub fn burn_verify(password: &str) {
    static DUMMY: OnceLock<String> = OnceLock::new();
    let dummy = DUMMY.get_or_init(|| hash_password("dummy-password-for-timing").unwrap_or_default());
    let _ = verify_password(password, dummy);
}

pub fn validate_username(username: &str) -> Result<(), AuthError> {
    let ok = !username.is_empty()
        && username.len() <= MAX_USERNAME_LEN
        && username.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '@' | '-' | '+'));
    if ok {
        Ok(())
    } else {
        Err(AuthError::Invalid(format!(
            "username must be 1-{MAX_USERNAME_LEN} characters of letters, digits and _ . @ - +"
        )))
    }
}

pub fn validate_new_password(username: &str, password: &str) -> Result<(), AuthError> {
    if password.chars().count() < MIN_PASSWORD_LEN {
        return Err(AuthError::Invalid(format!("password must be at least {MIN_PASSWORD_LEN} characters")));
    }
    if password.len() > MAX_PASSWORD_BYTES {
        return Err(AuthError::Invalid(format!("password must be at most {MAX_PASSWORD_BYTES} bytes")));
    }
    if password.eq_ignore_ascii_case(username) {
        return Err(AuthError::Invalid("password must differ from the username".into()));
    }
    Ok(())
}

/// Create a fully privileged administrator. There are deliberately no default credentials.
pub async fn create_admin_user(
    db: &DatabaseConnection,
    username: &str,
    password: &str,
) -> Result<(), AuthError> {
    create_user(db, username, password, true, true).await
}

/// Create an account. `is_staff` gates the `/admin/` surface (a non-staff account
/// gets 403 on every admin route, even with a valid session); `is_superuser`
/// bypasses the per-model grants inside it. Non-superusers can do nothing until
/// granted permissions (see [`crate::permissions::grant`]).
pub async fn create_user(
    db: &DatabaseConnection,
    username: &str,
    password: &str,
    is_superuser: bool,
    is_staff: bool,
) -> Result<(), AuthError> {
    validate_username(username)?;
    validate_new_password(username, password)?;
    let existing = user::Entity::find().filter(user::Column::Username.eq(username)).one(db).await?;
    if existing.is_some() {
        return Err(AuthError::Duplicate);
    }
    let owned = password.to_owned();
    let hash =
        tokio::task::spawn_blocking(move || hash_password(&owned)).await.map_err(|_| AuthError::Hash)??;
    user::ActiveModel {
        username: Set(username.to_owned()),
        password_hash: Set(hash),
        is_active: Set(true),
        created_at: Set(now()),
        is_staff: Set(is_staff),
        is_superuser: Set(is_superuser),
        ..Default::default()
    }
    .insert(db)
    .await
    .map(|_| ())
    .map_err(|e| match e.sql_err() {
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_)) => AuthError::Duplicate,
        _ => AuthError::Db(e),
    })
}

pub fn hash_token(token: &str) -> String {
    use std::fmt::Write;
    Sha256::digest(token.as_bytes()).iter().fold(String::with_capacity(64), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}
