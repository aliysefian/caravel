//! Bearer / API tokens: opaque credentials for REST clients and scripts
//! ([ADR-0021](https://github.com/aliysefian/caravel/blob/main/docs/adr/0021-auth-crate.md)).
//!
//! A secret is 256 bits from the OS CSPRNG, base64url-encoded and presented as
//! `cv_<prefix>_<secret>`; the prefix is the first 8 characters of the secret.
//! The database stores only the lookup prefix and the SHA-256 of the secret —
//! never the secret itself, which is shown exactly once, at creation.
//!
//! A token acts **as its owner**: the owner's grants, groups, `is_staff` and
//! `is_active` are re-read on every request (permissions are loaded per
//! request, the same seam [`permissions::load`] serves), so deactivating a user or
//! revoking a grant also stops every token immediately. Tokens never widen
//! authority.
//!
//! The cookie/CSRF glue and the session-or-bearer composite stay in
//! `caravel-admin`, which owns the `/admin/` surface and the session cookie;
//! this crate owns the table, the storage and [`BearerAuthenticator`].

use std::sync::Arc;

use axum::extract::ConnectInfo;
use axum::http::header;
use axum::http::request::Parts;
use base64::Engine as _;
use caravel_http::{ApiError, AuditEvent, AuditSink, Authenticator, Principal, RateLimit, ct_eq};
use sea_orm::entity::prelude::*;
use sea_orm::{ActiveValue::Set, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder};
use serde_json::{Value, json};

use crate::auth::{hash_token, now, user};
use crate::permissions;

/// Longest token name, in characters (checked server-side at issuance).
pub const MAX_NAME_LEN: usize = 100;
/// Longest expiry gap, in seconds: 10 years.
pub const MAX_TTL_SECS: i64 = 315_360_000;
/// The CLI's `createtoken` default and the admin UI's create form: 90 days.
pub const DEFAULT_TTL_SECS: i64 = 7_776_000;
/// Don't rewrite `last_used_at` on every request (the session glue uses the same throttle).
const LAST_USED_INTERVAL_SECS: i64 = 60;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TokenError {
    #[error("no such token {0}")]
    NoSuchToken(i32),
    #[error("token name must be 1-{MAX_NAME_LEN} characters")]
    BadName,
    #[error("ttl_seconds must be between 1 and {MAX_TTL_SECS}")]
    BadTtl,
    #[error("database error: {0}")]
    Db(#[from] DbErr),
}

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "auth_tokens")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    pub user_id: i32,
    pub name: String,
    /// First 8 characters of the base64url secret: an indexed lookup hint, not
    /// a credential (the hash comparison is the authority).
    pub prefix: String,
    /// SHA-256 hex of the presented secret. The secret itself is never stored.
    pub token_hash: String,
    pub created_at: i64,
    pub expires_at: i64,
    pub last_used_at: Option<i64>,
    pub revoked_at: Option<i64>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}
impl ActiveModelBehavior for ActiveModel {}

/// A fresh secret: 32 bytes from the OS CSPRNG, base64url without padding
/// (43 characters). The presented form is `cv_<first 8 chars>_<secret>`.
///
/// # Panics
/// If the OS CSPRNG is unavailable; continuing without entropy would be unsafe.
pub fn generate_secret() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("OS CSPRNG unavailable; refusing to issue a predictable token");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Split a presented token positionally into its lookup prefix and secret.
///
/// The secret is base64url and may itself contain `_`, so the parts cannot be
/// split on `_`: the prefix is exactly the 8 characters after `cv_`. A truncated
/// secret parses fine — the hash comparison is what rejects it.
fn split(presented: &str) -> Option<(&str, &str)> {
    let rest = presented.strip_prefix("cv_")?;
    if rest.len() < 9 {
        return None;
    }
    let (prefix, tail) = rest.split_at(8);
    let secret = tail.strip_prefix('_')?;
    if secret.is_empty() {
        return None;
    }
    Some((prefix, secret))
}

/// Issue a token for a user. Returns the row and the presented token
/// (`cv_<prefix>_<secret>`); the clear text exists only here, exactly once.
/// The name must be 1-`MAX_NAME_LEN` characters; the TTL 1-`MAX_TTL_SECS`
/// seconds (server-side validation is the authority).
pub async fn create_token(
    db: &DatabaseConnection,
    user_id: i32,
    name: &str,
    ttl_seconds: i64,
) -> Result<(Model, String), TokenError> {
    create_token_in(db, user_id, name, ttl_seconds).await
}

/// [`create_token`] on any connection or transaction (the admin API shares its
/// audit row with the insert, ADR-0018).
pub async fn create_token_in(
    db: &impl ConnectionTrait,
    user_id: i32,
    name: &str,
    ttl_seconds: i64,
) -> Result<(Model, String), TokenError> {
    if name.is_empty() || name.chars().count() > MAX_NAME_LEN {
        return Err(TokenError::BadName);
    }
    if !(1..=MAX_TTL_SECS).contains(&ttl_seconds) {
        return Err(TokenError::BadTtl);
    }
    let secret = generate_secret();
    let prefix: String = secret.chars().take(8).collect();
    let t = now();
    let row = ActiveModel {
        user_id: Set(user_id),
        name: Set(name.to_owned()),
        prefix: Set(prefix.clone()),
        token_hash: Set(hash_token(&secret)),
        created_at: Set(t),
        expires_at: Set(t + ttl_seconds),
        ..Default::default()
    }
    .insert(db)
    .await
    .map_err(TokenError::Db)?;
    Ok((row, format!("cv_{prefix}_{secret}")))
}

/// Rows whose lookup prefix matches. The prefix is an indexed, non-secret hint;
/// the constant-time hash comparison in [`BearerAuthenticator`] is the authority.
pub async fn find_by_prefix(db: &impl ConnectionTrait, prefix: &str) -> Result<Vec<Model>, DbErr> {
    Entity::find().filter(Column::Prefix.eq(prefix)).all(db).await
}

/// A single token by id (the admin API's ETag checks).
pub async fn token_by_id(db: &impl ConnectionTrait, id: i32) -> Result<Option<Model>, DbErr> {
    Entity::find_by_id(id).one(db).await
}

/// All tokens, oldest first.
pub async fn list_tokens(db: &impl ConnectionTrait) -> Result<Vec<Model>, DbErr> {
    Entity::find().order_by_asc(Column::Id).all(db).await
}

/// Revoke a token by id. Idempotent: revoking an already-revoked token keeps the
/// original `revoked_at`. Returns whether this call changed the row;
/// [`TokenError::NoSuchToken`] when the id is unknown.
pub async fn revoke_token(db: &impl ConnectionTrait, id: i32) -> Result<bool, TokenError> {
    let Some(row) = token_by_id(db, id).await.map_err(TokenError::Db)? else {
        return Err(TokenError::NoSuchToken(id));
    };
    if row.revoked_at.is_some() {
        return Ok(false);
    }
    let mut active: ActiveModel = row.into();
    active.revoked_at = Set(Some(now()));
    active.update(db).await.map_err(TokenError::Db)?;
    Ok(true)
}

/// The JSON view of a token used by the admin API: identity and lifecycle, never
/// the secret or its hash. The ETag is computed over it, so a revocation
/// invalidates a previously fetched version.
pub fn token_details(t: &Model) -> Value {
    json!({
        "id": t.id,
        "user_id": t.user_id,
        "name": t.name,
        "prefix": t.prefix,
        "created_at": t.created_at,
        "expires_at": t.expires_at,
        "last_used_at": t.last_used_at,
        "revoked_at": t.revoked_at,
    })
}

fn internal(error: impl std::fmt::Display) -> ApiError {
    tracing::error!(%error, "token lookup failed");
    ApiError::Internal
}

/// Bearer authentication: `Authorization: Bearer cv_<prefix>_<secret>`.
///
/// A token acts **as its owner** — the owner's grants, groups, `is_staff` and
/// `is_active` are re-read on every request — and never widens authority. CSRF
/// does not apply (a bearer request carries no ambient credential); the
/// session-or-bearer composite that rejects a request carrying *both* lives in
/// `caravel-admin`, which owns the cookie.
///
/// Failed lookups are rate-limited per client address; a successful presentation
/// resets the budget (the login handler's precedent). Use after expiry is
/// audited; use after revocation is not (ADR-0021).
#[derive(Clone)]
pub struct BearerAuthenticator {
    db: DatabaseConnection,
    limiter: Arc<dyn RateLimit>,
    audit: Arc<dyn AuditSink>,
}

impl BearerAuthenticator {
    pub fn new(db: DatabaseConnection, limiter: Arc<dyn RateLimit>, audit: Arc<dyn AuditSink>) -> Self {
        Self { db, limiter, audit }
    }
}

#[async_trait::async_trait]
impl Authenticator for BearerAuthenticator {
    fn accepts_bearer(&self) -> bool {
        true
    }

    async fn authenticate(&self, parts: &Parts) -> Result<Option<Principal>, ApiError> {
        let Some(value) = parts.headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) else {
            return Ok(None);
        };
        // Rate-limit every presentation of a bearer credential, malformed
        // included: the budget is spent only by failures (a success resets it).
        let ip = parts
            .extensions
            .get::<ConnectInfo<std::net::SocketAddr>>()
            .map(|c| c.0.ip().to_string())
            .unwrap_or_else(|| "unknown".to_owned());
        self.limiter
            .check(&ip)
            .await
            .map_err(|retry| ApiError::TooManyRequests { retry_after_secs: retry.as_secs().max(1) })?;

        let (scheme, credential) = value.split_once(' ').ok_or(ApiError::Unauthorized)?;
        if !scheme.eq_ignore_ascii_case("bearer") {
            return Err(ApiError::Unauthorized);
        }
        let Some((prefix, secret)) = split(credential.trim()) else {
            return Err(ApiError::Unauthorized);
        };
        let hash = hash_token(secret);
        // The prefix narrows the lookup to (in practice) one indexed row; the
        // constant-time comparison of every candidate is the authority.
        let row = crate::tokens::find_by_prefix(&self.db, prefix)
            .await
            .map_err(internal)?
            .into_iter()
            .find(|t| ct_eq(&hash, &t.token_hash))
            .ok_or(ApiError::Unauthorized)?;

        // A revoked token is rejected without an audit row: ADR-0021 audits
        // creation, use after expiry and revocation — not use after revocation.
        if row.revoked_at.is_some() {
            return Err(ApiError::Unauthorized);
        }
        // The token acts as its owner: re-read the owner on every request, so
        // deactivating a user stops every token immediately (the same immediacy
        // ADR-0010 tests for sessions).
        let owner = user::Entity::find_by_id(row.user_id)
            .one(&self.db)
            .await
            .map_err(internal)?
            .filter(|u| u.is_active)
            .ok_or(ApiError::Unauthorized)?;

        let t = now();
        if row.expires_at <= t {
            self.audit
                .record(AuditEvent {
                    actor_id: Some(i64::from(owner.id)),
                    actor: owner.username.clone(),
                    event: "token_expired_use".to_owned(),
                    resource: None,
                    object_id: Some(i64::from(row.id)),
                    detail: Some(json!({"prefix": row.prefix, "name": row.name})),
                })
                .await;
            return Err(ApiError::Unauthorized);
        }

        if row.last_used_at.is_none_or(|last| t - last >= LAST_USED_INTERVAL_SECS) {
            let mut active: ActiveModel = row.into();
            active.last_used_at = Set(Some(t));
            if let Err(e) = active.update(&self.db).await {
                tracing::warn!(error = %e, "failed to refresh token last_used_at");
            }
        }
        self.limiter.reset(&ip).await;

        // Permissions are loaded per request: a revoked grant or group change
        // takes effect on the token's very next request.
        let perms = permissions::load(&self.db, &owner).await.map_err(internal)?;
        Ok(Some(Principal::new(
            i64::from(owner.id),
            owner.username,
            perms.is_superuser(),
            perms.grants().map(|(slug, action)| (slug.to_owned(), action.as_str().to_owned())),
        )))
    }
}
