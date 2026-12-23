//! Session self-service (M4-08): an administrator lists and revokes **own**
//! sessions. Every route here is personal — there is no cross-account view and
//! no superuser requirement: a session of any staff account may manage the
//! sessions of that same account, and nothing else. Another user's session id
//! is a 404, never a 403 (existence is not revealed), exactly like the model
//! surface's `model()` guard.
//!
//! Writes follow the admin's conventions: `DELETE /sessions/{id}` requires a
//! single quoted `If-Match` (428 without, 412 when stale) and shares its
//! transaction with the audit entry (ADR-0018). Revoking the *current* session
//! is allowed: the row is destroyed, so the caller's next request is a 401 —
//! which is the contract M4-08 is done when.
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use caravel_http::ApiError;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, TransactionTrait};
use serde_json::{Value, json};

use crate::api::if_match;
use crate::audit::{self, Actor};
use crate::auth::session;
use crate::session::Authed;
use crate::site::AdminState;

pub(crate) fn router() -> Router<AdminState> {
    Router::new().route("/sessions", get(list)).route("/sessions/{id}", get(get_session).delete(revoke))
}

fn internal(error: impl std::fmt::Display) -> ApiError {
    tracing::error!(%error, "session operation failed");
    ApiError::Internal
}

fn actor(auth: &Authed) -> Actor<'_> {
    Actor { user_id: Some(auth.user.id), username: &auth.user.username }
}

/// The lifecycle view a session row hashes to. Secrets (`token_hash`,
/// `csrf_token`) never appear here, so the ETag validates the row's lifecycle
/// without depending on them.
fn details(row: &session::Model) -> Value {
    json!({
        "id": row.id,
        "created_at": row.created_at,
        "last_seen_at": row.last_seen_at,
        "expires_at": row.expires_at,
    })
}

/// Own sessions only, oldest first (the tokens list orders the same way).
/// `current` marks the row the calling request authenticated with.
async fn list(State(state): State<AdminState>, auth: Authed) -> Result<Json<Value>, ApiError> {
    let rows = session::Entity::find()
        .filter(session::Column::UserId.eq(auth.user.id))
        .order_by_asc(session::Column::Id)
        .all(&state.db)
        .await
        .map_err(internal)?;
    let results: Vec<Value> = rows
        .iter()
        .map(|r| {
            let mut view = details(r);
            view["current"] = json!(r.token_hash == auth.token_hash);
            view
        })
        .collect();
    Ok(Json(json!({"results": results})))
}

/// One of the caller's sessions, with the `ETag` that `DELETE` must present.
/// Another user's id (or no id) is a 404.
async fn get_session(
    State(state): State<AdminState>,
    auth: Authed,
    Path(id): Path<i32>,
) -> Result<Response, ApiError> {
    let row = own_session(&state.db, &auth, id).await?;
    // The ETag validates the row's lifecycle only (`current` is relative to the
    // caller, so it is part of the view but never of the hash `DELETE` checks).
    let lifecycle = details(&row);
    let tag =
        format!("\"{}\"", caravel_core::etag(lifecycle.as_object().expect("session details are an object")));
    let mut view = lifecycle;
    view["current"] = json!(row.token_hash == auth.token_hash);
    let mut res = Json(view).into_response();
    res.headers_mut().insert(header::ETAG, tag.parse().expect("hex etag"));
    Ok(res)
}

/// Destroy one of the caller's sessions. Idempotent in effect (the row is gone
/// afterwards; a second `DELETE` is a 404), audited as `session_revoked` in the
/// same transaction.
async fn revoke(
    State(state): State<AdminState>,
    auth: Authed,
    Path(id): Path<i32>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let expected = if_match(&headers)?;
    let txn = state.db.begin().await.map_err(internal)?;
    let row = own_session(&txn, &auth, id).await?;
    let before = details(&row);
    if caravel_core::etag(before.as_object().expect("session details are an object")) != expected {
        return Err(ApiError::PreconditionFailed);
    }
    session::Entity::delete_by_id(row.id).exec(&txn).await.map_err(internal)?;
    audit::try_record(
        &txn,
        actor(&auth),
        "session_revoked",
        None,
        None,
        Some(json!({"session": {"id": row.id, "user_id": row.user_id}, "before": before})),
    )
    .await
    .map_err(internal)?;
    txn.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

/// A session row owned by the caller. Filtering on `user_id` makes another
/// user's id indistinguishable from a missing one.
async fn own_session(
    db: &impl sea_orm::ConnectionTrait,
    auth: &Authed,
    id: i32,
) -> Result<session::Model, ApiError> {
    session::Entity::find()
        .filter(session::Column::Id.eq(id))
        .filter(session::Column::UserId.eq(auth.user.id))
        .one(db)
        .await
        .map_err(internal)?
        .ok_or(ApiError::NotFound)
}
