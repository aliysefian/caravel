//! Single-use password reset tokens over HTTP (M4-07): a superuser issues a
//! short-lived credential for an account (`POST /admin/api/password-resets`),
//! and the account owner redeems it exactly once
//! (`POST /admin/api/reset-password`, or a page: [`crate::AdminAccounts`]). A
//! token issued here travels out of band: the administrator tells the owner.
//! Tokens that owners request themselves are mailed (`public_accounts`).
//!
//! The issuance route sits behind the [`Authed`](crate::Authed) extractor and
//! the superuser check, like every admin write. The exchange route is public
//! by design — it *is* the credential — so it carries its own guards: an
//! `Origin` check (the login handler's precedent) and a per-address rate
//! limit. CSRF does not apply: an exchange carries no ambient credential.
//! Every write shares its transaction with its audit row (ADR-0018).
use std::net::IpAddr;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use caravel_http::{ApiError, ApiJson, PasswordResetError};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, IntoActiveModel, QueryFilter, QuerySelect,
    TransactionTrait,
};
use serde::Deserialize;
use serde_json::json;

use crate::api::{ClientIp, check_budget, ip_key};
use crate::audit::{self, Actor};
use crate::auth::{self, session, user};
use crate::resets;
use crate::session::Authed;
use crate::site::AdminState;

pub(crate) fn router() -> Router<AdminState> {
    Router::new()
        .route("/password-resets", axum::routing::post(issue))
        .route("/reset-password", axum::routing::post(exchange))
}

fn internal(error: impl std::fmt::Display) -> ApiError {
    tracing::error!(%error, "password reset operation failed");
    ApiError::Internal
}

fn superuser(auth: &Authed) -> Result<(), ApiError> {
    if auth.perms.is_superuser() {
        Ok(())
    } else {
        Err(ApiError::Forbidden("Only superusers can manage accounts."))
    }
}

fn actor(auth: &Authed) -> Actor<'_> {
    Actor { user_id: Some(auth.user.id), username: &auth.user.username }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewReset {
    username: String,
}

/// Issue a single-use reset token for an account. The plaintext exists exactly
/// once, in this response; issuance supersedes the account's outstanding
/// tokens. Rate-limited per client address: only requests carrying a valid
/// superuser session reach here, so this bounds a compromised administrator's
/// reset spam rather than anonymous traffic.
async fn issue(
    State(state): State<AdminState>,
    auth: Authed,
    ClientIp(ip): ClientIp,
    ApiJson(body): ApiJson<NewReset>,
) -> Result<Response, ApiError> {
    superuser(&auth)?;
    check_budget(&*state.reset_limiter, &ip_key("reset:issue", ip)).await?;

    // A reset token is only meaningful for an account that can sign in, so
    // issuance requires an active account (the CLI applies the same rule).
    let owner = user::Entity::find()
        .filter(user::Column::Username.eq(body.username.as_str()))
        .one(&state.db)
        .await
        .map_err(internal)?
        .filter(|u| u.is_active)
        .ok_or_else(|| ApiError::BadRequest("Unknown user.".into()))?;

    let txn = state.db.begin().await.map_err(internal)?;
    let (row, presented) = resets::create_reset(&txn, owner.id).await.map_err(internal)?;
    audit::try_record(
        &txn,
        actor(&auth),
        "reset_token_created",
        None,
        None,
        Some(json!({"reset": {"id": row.id, "user_id": row.user_id, "username": owner.username, "expires_at": row.expires_at}})),
    )
    .await
    .map_err(internal)?;
    txn.commit().await.map_err(internal)?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": row.id,
            "token": presented,
            "user_id": row.user_id,
            "username": owner.username,
            "created_at": row.created_at,
            "expires_at": row.expires_at,
        })),
    )
        .into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResetBody {
    token: String,
    new_password: String,
}

async fn exchange(
    State(state): State<AdminState>,
    headers: HeaderMap,
    ClientIp(ip): ClientIp,
    ApiJson(body): ApiJson<ResetBody>,
) -> Result<StatusCode, ApiError> {
    if !caravel_http::origin_allowed(&headers, &state.config.trusted_origins) {
        return Err(ApiError::Forbidden("Cross-origin request rejected."));
    }
    redeem(&state, ip, &body.token, body.new_password).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Redeem a reset token, for the admin's API and for public pages: the account's
/// password is replaced, its sessions and its other reset tokens end, and the
/// token is claimed atomically — concurrent exchanges of the same token leave
/// exactly one winner. Unknown, expired and used tokens get one answer: this is
/// not an oracle for which part of a credential failed. The caller has refused
/// cross-origin requests.
pub(crate) async fn redeem(
    state: &AdminState,
    ip: Option<IpAddr>,
    token: &str,
    new_password: String,
) -> Result<(), PasswordResetError> {
    let ip_key = ip_key("reset:exchange", ip);
    check_budget(&*state.reset_limiter, &ip_key).await?;

    // The hash comparison is the authority: any malformed or forged token
    // simply finds nothing, with the same generic answer as an expired one.
    let reset = resets::find_by_presented(&state.db, token)
        .await
        .map_err(internal)?
        .ok_or(PasswordResetError::InvalidToken)?;
    let user = user::Entity::find_by_id(reset.user_id)
        .one(&state.db)
        .await
        .map_err(internal)?
        .ok_or(PasswordResetError::InvalidToken)?;
    // Server-side validation is the authority, and a rejected password does not
    // consume the token: validate before claiming.
    auth::validate_new_password(&user.username, &new_password)
        .map_err(|e| PasswordResetError::Password(e.to_string()))?;
    let hashed = tokio::task::spawn_blocking(move || auth::hash_password(&new_password))
        .await
        .map_err(internal)?
        .map_err(internal)?;

    let txn = state.db.begin().await.map_err(internal)?;
    // Two tokens of one account wait for each other here rather than on each other's rows (PostgreSQL).
    let user = user::Entity::find_by_id(user.id)
        .lock_exclusive()
        .one(&txn)
        .await
        .map_err(internal)?
        .ok_or(PasswordResetError::InvalidToken)?;
    // The conditional update is the single-use guarantee (both databases).
    if !resets::claim_reset(&txn, reset.id).await.map_err(internal)? {
        return Err(PasswordResetError::InvalidToken);
    }
    let (user_id, username) = (user.id, user.username.clone());
    let mut active = user.into_active_model();
    active.password_hash = Set(hashed);
    active.update(&txn).await.map_err(internal)?;
    resets::revoke_outstanding(&txn, user_id).await.map_err(internal)?;
    // A password change forces re-login everywhere (the `change_secret` precedent).
    session::Entity::delete_many()
        .filter(session::Column::UserId.eq(user_id))
        .exec(&txn)
        .await
        .map_err(internal)?;
    audit::try_record(
        &txn,
        Actor { user_id: Some(user_id), username: &username },
        "password_reset",
        None,
        None,
        Some(json!({"via": "reset_token"})),
    )
    .await
    .map_err(internal)?;
    txn.commit().await.map_err(internal)?;

    state.reset_limiter.reset(&ip_key).await;
    Ok(())
}
