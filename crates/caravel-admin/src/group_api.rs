//! Group administration over HTTP (ADR-0020 follow-up): superusers list, create,
//! edit and delete groups from the admin UI. The CLI commands in `caravel-cli`
//! remain; both go through the same `groups` module, and every write here shares
//! its transaction with its audit row (ADR-0018).
use std::collections::BTreeSet;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use caravel_http::{ApiError, ApiJson};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, TransactionTrait};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::if_match;
use crate::audit::{self, Actor};
use crate::auth::user;
use crate::groups::{self, GroupError};
use crate::permissions::Action;
use crate::session::Authed;
use crate::site::AdminState;

pub(crate) fn router() -> Router<AdminState> {
    Router::new()
        .route("/groups", get(list).post(create))
        .route("/groups/{id}", get(get_group).put(update).delete(delete))
}

fn internal(error: impl std::fmt::Display) -> ApiError {
    tracing::error!(%error, "group operation failed");
    ApiError::Internal
}

fn superuser(auth: &Authed) -> Result<(), ApiError> {
    if auth.perms.is_superuser() {
        Ok(())
    } else {
        Err(ApiError::Forbidden("Only superusers can manage groups."))
    }
}

fn actor(auth: &Authed) -> Actor<'_> {
    Actor { user_id: Some(auth.user.id), username: &auth.user.username }
}

fn group_error(e: GroupError) -> ApiError {
    match e {
        GroupError::BadName => {
            ApiError::BadRequest("Group name must be 1-100 characters of [a-z0-9_-].".into())
        }
        GroupError::Duplicate(_) => ApiError::BadRequest("Group already exists.".into()),
        GroupError::NoSuchGroup(_) => ApiError::NotFound,
        GroupError::NoSuchUser(_) => ApiError::BadRequest("Unknown user.".into()),
        GroupError::Db(e) => internal(e),
        // `GroupError` is `#[non_exhaustive]`: a variant added in a future framework release must
        // fail closed (logged, generic 500), never leak detail.
        _ => internal(e),
    }
}

fn version(details: &Value) -> String {
    caravel_core::etag(details.as_object().expect("group details are an object"))
}

fn response(details: Value) -> Response {
    let tag = format!("\"{}\"", version(&details));
    let mut res = Json(details).into_response();
    res.headers_mut().insert(header::ETAG, tag.parse().expect("hex etag"));
    res
}

async fn list(State(state): State<AdminState>, auth: Authed) -> Result<Json<Value>, ApiError> {
    superuser(&auth)?;
    let rows = groups::list_groups(&state.db).await.map_err(internal)?;
    let mut results = Vec::with_capacity(rows.len());
    for g in &rows {
        results.push(groups::group_details(&state.db, g).await.map_err(internal)?);
    }
    Ok(Json(json!({"results": results})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewGroup {
    name: String,
}

async fn create(
    State(state): State<AdminState>,
    auth: Authed,
    ApiJson(body): ApiJson<NewGroup>,
) -> Result<Response, ApiError> {
    superuser(&auth)?;
    let txn = state.db.begin().await.map_err(internal)?;
    let g = groups::create_group_in(&txn, &body.name).await.map_err(group_error)?;
    audit::try_record(&txn, actor(&auth), "group_created", None, None, Some(json!({"group": g.name})))
        .await
        .map_err(internal)?;
    txn.commit().await.map_err(internal)?;
    let details = groups::group_details(&state.db, &g).await.map_err(internal)?;
    let mut res = response(details);
    *res.status_mut() = StatusCode::CREATED;
    Ok(res)
}

async fn get_group(
    State(state): State<AdminState>,
    auth: Authed,
    Path(id): Path<i32>,
) -> Result<Response, ApiError> {
    superuser(&auth)?;
    let g = groups::group_by_id(&state.db, id).await.map_err(internal)?.ok_or(ApiError::NotFound)?;
    let details = groups::group_details(&state.db, &g).await.map_err(internal)?;
    Ok(response(details))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    model: String,
    action: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GroupEdit {
    grants: Vec<Grant>,
    members: Vec<i32>,
}

/// Replace a group's grants and members. Grants must name a registered model and a
/// known action; members must be existing accounts (superusers may be members, the
/// grants simply add nothing for them). Like account edits, the whole set is
/// replaced atomically under `If-Match`.
async fn update(
    State(state): State<AdminState>,
    auth: Authed,
    Path(id): Path<i32>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<GroupEdit>,
) -> Result<Response, ApiError> {
    superuser(&auth)?;
    let expected = if_match(&headers)?;
    let mut grants = BTreeSet::new();
    for g in body.grants {
        let action = Action::parse(&g.action);
        if !state.models.iter().any(|m| m.meta().slug == g.model) || action.is_none() {
            return Err(ApiError::BadRequest("Unknown model or action.".into()));
        }
        grants.insert((g.model, action.expect("checked")));
    }
    if body.members.len() > 1000 {
        return Err(ApiError::BadRequest("Too many members in one request.".into()));
    }
    let members: BTreeSet<i32> = body.members.into_iter().collect();
    let txn = state.db.begin().await.map_err(internal)?;
    let g = groups::group_by_id(&txn, id).await.map_err(internal)?.ok_or(ApiError::NotFound)?;
    let before = groups::group_details(&txn, &g).await.map_err(internal)?;
    if version(&before) != expected {
        return Err(ApiError::PreconditionFailed);
    }
    if !members.is_empty() {
        let known = user::Entity::find()
            .filter(user::Column::Id.is_in(members.iter().copied().collect::<Vec<_>>()))
            .all(&txn)
            .await
            .map_err(internal)?;
        if known.len() != members.len() {
            return Err(ApiError::BadRequest("Unknown user.".into()));
        }
    }
    groups::replace_grants_and_members(&txn, id, &grants, &members).await.map_err(internal)?;
    let after = groups::group_details(&txn, &g).await.map_err(internal)?;
    audit::try_record(
        &txn,
        actor(&auth),
        "group_updated",
        None,
        None,
        Some(json!({"group": g.name, "before": before, "after": after})),
    )
    .await
    .map_err(internal)?;
    txn.commit().await.map_err(internal)?;
    Ok(response(after))
}

async fn delete(
    State(state): State<AdminState>,
    auth: Authed,
    Path(id): Path<i32>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    superuser(&auth)?;
    let expected = if_match(&headers)?;
    let txn = state.db.begin().await.map_err(internal)?;
    let g = groups::group_by_id(&txn, id).await.map_err(internal)?.ok_or(ApiError::NotFound)?;
    let before = groups::group_details(&txn, &g).await.map_err(internal)?;
    if version(&before) != expected {
        return Err(ApiError::PreconditionFailed);
    }
    groups::delete_group_in(&txn, id).await.map_err(internal)?;
    audit::try_record(
        &txn,
        actor(&auth),
        "group_deleted",
        None,
        None,
        Some(json!({"group": g.name, "before": before})),
    )
    .await
    .map_err(internal)?;
    txn.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
