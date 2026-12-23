//! Single-use password reset tokens (M4-07): short-lived credentials an
//! administrator issues for an account ([ADR-0021](https://github.com/aliysefian/caravel/blob/main/docs/adr/0021-auth-crate.md)).
//!
//! A secret is 256 bits from the OS CSPRNG, base64url-encoded and presented as
//! `cr_<secret>`; the database stores only the SHA-256 of the presented form —
//! never the secret itself, which exists exactly once, in the response that
//! created it. Tokens are short-lived ([`RESET_TTL_SECS`]), **single use**
//! (claiming one is an atomic conditional update, so concurrent exchanges of
//! the same token leave exactly one winner) and superseded by the next
//! issuance for the same account: only the newest outstanding token is
//! redeemable.
//!
//! The exchange endpoint (public, rate-limited, CSRF-free because it carries
//! no ambient credential) lives in `caravel-admin`, which owns the `/admin/`
//! surface; this crate owns the table and the storage primitives. Email
//! delivery of the token arrives with M5-03.

use sea_orm::entity::prelude::*;
use sea_orm::{ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter};

/// How long an issued reset token stays valid: 1 hour. Server-set, not
/// client-controllable: a short window is the safe default for a credential
/// handed out of band (the administrator tells the owner directly until the
/// M5-03 email backend delivers it).
pub const RESET_TTL_SECS: i64 = 3_600;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ResetError {
    #[error("database error: {0}")]
    Db(#[from] DbErr),
}

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "auth_password_resets")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    pub user_id: i32,
    /// SHA-256 hex of the presented `cr_…` form. The secret itself is never stored.
    pub token_hash: String,
    pub created_at: i64,
    pub expires_at: i64,
    /// Set when the token was consumed; from then on every exchange of it is refused.
    pub used_at: Option<i64>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}
impl ActiveModelBehavior for ActiveModel {}

/// Issue a reset token for a user. Returns the row and the presented token
/// (`cr_<secret>`); the clear text exists only here, exactly once. Issuing
/// supersedes the account's outstanding tokens (unused and unexpired): only
/// the newest is redeemable, the way Django invalidates older reset tokens.
pub async fn create_reset(db: &impl ConnectionTrait, user_id: i32) -> Result<(Model, String), ResetError> {
    let secret = crate::tokens::generate_secret();
    let presented = format!("cr_{secret}");
    let t = crate::auth::now();
    Entity::delete_many()
        .filter(Column::UserId.eq(user_id))
        .filter(Column::UsedAt.is_null())
        .filter(Column::ExpiresAt.gt(t))
        .exec(db)
        .await
        .map_err(ResetError::Db)?;
    let row = ActiveModel {
        user_id: Set(user_id),
        token_hash: Set(crate::auth::hash_token(&presented)),
        created_at: Set(t),
        expires_at: Set(t + RESET_TTL_SECS),
        ..Default::default()
    }
    .insert(db)
    .await
    .map_err(ResetError::Db)?;
    Ok((row, presented))
}

/// The row a presented token hashes to, or `None`. The hash comparison is the
/// authority: any malformed or forged token simply finds nothing.
pub async fn find_by_presented(
    db: &impl ConnectionTrait,
    presented: &str,
) -> Result<Option<Model>, ResetError> {
    let hash = crate::auth::hash_token(presented);
    Entity::find().filter(Column::TokenHash.eq(&hash)).one(db).await.map_err(ResetError::Db)
}

/// Atomically claim a token for use: sets `used_at` only if it is still unused
/// and unexpired. The conditional update is the single-use guarantee — on
/// PostgreSQL two concurrent transactions leave exactly one winner, on SQLite
/// the write lock serialises them. Returns whether this call claimed it.
pub async fn claim_reset(db: &impl ConnectionTrait, id: i32) -> Result<bool, ResetError> {
    let res = Entity::update_many()
        .filter(Column::Id.eq(id))
        .filter(Column::UsedAt.is_null())
        .filter(Column::ExpiresAt.gt(crate::auth::now()))
        .col_expr(Column::UsedAt, sea_orm::sea_query::Expr::value(crate::auth::now()))
        .exec(db)
        .await
        .map_err(ResetError::Db)?;
    Ok(res.rows_affected == 1)
}
