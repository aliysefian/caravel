//! Bearer / API token administration over HTTP (ADR-0021, M4-04): superusers
//! issue, list and revoke the credentials REST clients and scripts present as
//! `Authorization: Bearer cv_…`. The CLI commands and the React UI are M4-05;
//! every write here shares its transaction with its audit row (ADR-0018).
//!
//! Bearer headers on these `/admin/` routes are ignored — the admin surface
//! authenticates sessions only ([`Authed`](crate::Authed)). The composite that
//! rejects a request carrying *both* a cookie and an `Authorization` header
//! guards the REST surface (`AdminSite::authenticator`).
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use caravel_http::{ApiError, ApiJson};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, TransactionTrait};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::{ClientIp, if_match};
use crate::audit::{self, Actor};
use crate::auth::user;
use crate::session::Authed;
use crate::site::AdminState;
use crate::tokens::{self, MAX_NAME_LEN, MAX_TTL_SECS, TokenError};

pub(crate) fn router() -> Router<AdminState> {
    Router::new()
        .route("/tokens", get(list).post(create))
        .route("/tokens/{id}", get(get_token).delete(revoke))
}

fn internal(error: impl std::fmt::Display) -> ApiError {
    tracing::error!(%error, "token operation failed");
    ApiError::Internal
}

fn superuser(auth: &Authed) -> Result<(), ApiError> {
    if auth.perms.is_superuser() {
        Ok(())
    } else {
        Err(ApiError::Forbidden("Only superusers can manage tokens."))
    }
}

fn actor(auth: &Authed) -> Actor<'_> {
    Actor { user_id: Some(auth.user.id), username: &auth.user.username }
}

fn token_error(e: TokenError) -> ApiError {
    match e {
        TokenError::BadName => {
            ApiError::BadRequest(format!("Token name must be 1-{MAX_NAME_LEN} characters."))
        }
        TokenError::BadTtl => {
            ApiError::BadRequest(format!("ttl_seconds must be between 1 and {MAX_TTL_SECS}."))
        }
        TokenError::NoSuchToken(_) => ApiError::NotFound,
        TokenError::Db(e) => internal(e),
        // `TokenError` is `#[non_exhaustive]`: a variant added in a future framework release must
        // fail closed (logged, generic 500), never leak detail.
        _ => internal(e),
    }
}

/// The ETag a token's JSON view hashes to: its lifecycle, never its secret.
fn version(details: &Value) -> String {
    caravel_core::etag(details.as_object().expect("token details are an object"))
}

async fn list(State(state): State<AdminState>, auth: Authed) -> Result<Json<Value>, ApiError> {
    superuser(&auth)?;
    let rows = tokens::list_tokens(&state.db).await.map_err(internal)?;
    let results: Vec<_> = rows.iter().map(tokens::token_details).collect();
    Ok(Json(json!({"results": results})))
}

/// A single token's lifecycle view, with the `ETag` that `DELETE` must present.
async fn get_token(
    State(state): State<AdminState>,
    auth: Authed,
    Path(id): Path<i32>,
) -> Result<Response, ApiError> {
    superuser(&auth)?;
    let t = tokens::token_by_id(&state.db, id).await.map_err(internal)?.ok_or(ApiError::NotFound)?;
    let details = tokens::token_details(&t);
    let tag = format!("\"{}\"", version(&details));
    let mut res = Json(details).into_response();
    res.headers_mut().insert(header::ETAG, tag.parse().expect("hex etag"));
    Ok(res)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewToken {
    username: String,
    name: String,
    ttl_seconds: i64,
}

async fn create(
    State(state): State<AdminState>,
    auth: Authed,
    ClientIp(ip): ClientIp,
    ApiJson(body): ApiJson<NewToken>,
) -> Result<Response, ApiError> {
    superuser(&auth)?;
    // Issuance is rate-limited per client address, like logins. Only requests
    // that carry a valid session reach this point, so this bounds a compromised
    // administrator's token sprawl rather than anonymous traffic.
    let ip_key = ip.map_or_else(|| "unknown".to_owned(), |ip| ip.to_string());
    state
        .token_limiter
        .check(&ip_key)
        .await
        .map_err(|retry| ApiError::TooManyRequests { retry_after_secs: retry.as_secs().max(1) })?;

    // A token acts as its owner, and an inactive owner's tokens are rejected on
    // every request, so issuance requires an active account.
    let owner = user::Entity::find()
        .filter(user::Column::Username.eq(body.username.as_str()))
        .one(&state.db)
        .await
        .map_err(internal)?
        .filter(|u| u.is_active)
        .ok_or_else(|| ApiError::BadRequest("Unknown user.".into()))?;

    let txn = state.db.begin().await.map_err(internal)?;
    let (row, plaintext) =
        tokens::create_token_in(&txn, owner.id, &body.name, body.ttl_seconds).await.map_err(token_error)?;
    audit::try_record(
        &txn,
        actor(&auth),
        "token_created",
        None,
        None,
        Some(json!({"token": {"id": row.id, "name": row.name, "user_id": row.user_id, "expires_at": row.expires_at}})),
    )
    .await
    .map_err(internal)?;
    txn.commit().await.map_err(internal)?;

    // The ETag validates the row's lifecycle (it is what `DELETE` checks); the
    // secret itself exists exactly once, in this response.
    let mut details = tokens::token_details(&row);
    let tag = format!("\"{}\"", version(&details));
    details["token"] = json!(plaintext);
    let mut res = (StatusCode::CREATED, Json(details)).into_response();
    res.headers_mut().insert(header::ETAG, tag.parse().expect("hex etag"));
    Ok(res)
}

async fn revoke(
    State(state): State<AdminState>,
    auth: Authed,
    Path(id): Path<i32>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    superuser(&auth)?;
    let expected = if_match(&headers)?;
    let txn = state.db.begin().await.map_err(internal)?;
    let t = tokens::token_by_id(&txn, id).await.map_err(internal)?.ok_or(ApiError::NotFound)?;
    let before = tokens::token_details(&t);
    if version(&before) != expected {
        return Err(ApiError::PreconditionFailed);
    }
    // Idempotent: revoking an already-revoked token keeps its original
    // `revoked_at` and adds no second audit row.
    let changed = tokens::revoke_token(&txn, id).await.map_err(token_error)?;
    if changed {
        audit::try_record(
            &txn,
            actor(&auth),
            "token_revoked",
            None,
            None,
            Some(json!({"token": {"id": t.id, "name": t.name, "user_id": t.user_id}, "before": before})),
        )
        .await
        .map_err(internal)?;
    }
    txn.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
