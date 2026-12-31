//! Accounts and sessions (ADR-0021).
//!
//! * Passwords: Argon2id (library defaults), PHC strings, 12-char minimum.
//! * Sessions: 256-bit random token in an `HttpOnly; SameSite=Lax` cookie (ADR-0029);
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
use caravel_core::mail::Mailbox;
use sea_orm::entity::prelude::*;
use sea_orm::{ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MIN_PASSWORD_LEN: usize = 12;
pub const MAX_PASSWORD_BYTES: usize = 1024;
pub const MAX_USERNAME_LEN: usize = 150;
/// The longest address a mail server has to accept (RFC 5321).
pub const MAX_EMAIL_LEN: usize = 254;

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
        /// Where password reset links go, in the form of [`normalize_email`]. Optional, unique, and not verified:
        /// whoever reads this mailbox can take over the account (ADR-0029).
        #[sea_orm(unique)]
        pub email: Option<String>,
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
    #[error("another account has that email address")]
    DuplicateEmail,
    #[error("no such user")]
    NoSuchUser,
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

/// The form an address is stored and looked up in: without surrounding space and in lower case, so that `Ann@Example.com`
/// finds `ann@example.com`. ASCII addresses only, as in `caravel_core::mail`.
pub fn normalize_email(email: &str) -> Result<String, AuthError> {
    let email = email.trim();
    if email.len() > MAX_EMAIL_LEN || Mailbox::new(email).is_err() {
        return Err(AuthError::Invalid("enter a valid email address".into()));
    }
    Ok(email.to_ascii_lowercase())
}

/// Set or remove an account's address. Reset links that were already sent stop working, because they went to the old
/// one. Run it in a transaction. Returns the stored form.
pub async fn set_email(
    db: &impl ConnectionTrait,
    user_id: i32,
    email: Option<&str>,
) -> Result<Option<String>, AuthError> {
    let email = email.map(normalize_email).transpose()?;
    if let Some(email) = &email {
        // For the common case; the unique index decides (and on PostgreSQL its error ends the transaction).
        let taken = user::Entity::find()
            .filter(user::Column::Email.eq(email.as_str()))
            .filter(user::Column::Id.ne(user_id))
            .one(db)
            .await?;
        if taken.is_some() {
            return Err(AuthError::DuplicateEmail);
        }
    }
    let updated = user::Entity::update_many()
        .filter(user::Column::Id.eq(user_id))
        .col_expr(user::Column::Email, Expr::value(email.clone()))
        .exec(db)
        .await
        .map_err(|e| match e.sql_err() {
            Some(sea_orm::SqlErr::UniqueConstraintViolation(_)) => AuthError::DuplicateEmail,
            _ => AuthError::Db(e),
        })?;
    if updated.rows_affected == 0 {
        return Err(AuthError::NoSuchUser);
    }
    crate::resets::revoke_outstanding(db, user_id).await?;
    Ok(email)
}

/// Create a fully privileged administrator. There are deliberately no default credentials.
pub async fn create_admin_user(
    db: &impl ConnectionTrait,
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
    db: &impl ConnectionTrait,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_have_one_stored_form() {
        assert_eq!(normalize_email(" Ann.B+x@Example.COM ").unwrap(), "ann.b+x@example.com");
        let long = format!("{}@example.com", "a".repeat(MAX_EMAIL_LEN));
        for bad in [
            "",
            " ",
            "ann",
            "ann@",
            "@example.com",
            "a b@example.com",
            "ann@example.com\r\nBcc: x@y.test",
            "Ann <ann@example.com>",
            "a@example.com,b@example.com",
            "\u{e9}@example.com",
            "a\0@example.com",
            &long,
        ] {
            assert!(matches!(normalize_email(bad), Err(AuthError::Invalid(_))), "{bad:?}");
        }
    }
}
