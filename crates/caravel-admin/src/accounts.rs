//! Account administration. Only the authenticated account may change its own password;
//! listing and managing other accounts requires a superuser session.
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use caravel_http::{ApiError, ApiJson};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, IntoActiveModel, QueryFilter, QueryOrder,
    TransactionTrait,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::{check_budget, if_match};
use crate::audit::{self, Actor};
use crate::auth::{self, session, user};
use crate::permissions::{self, Action};
use crate::session::Authed;
use crate::site::AdminState;

pub(crate) fn router() -> Router<AdminState> {
    Router::new()
        .route("/account", get(self_account))
        .route("/account/password", axum::routing::put(change_password))
        .route("/account/email", axum::routing::put(change_email))
        .route("/users", get(users).post(create))
        .route("/users/{id}", get(get_user).put(update_user))
        .route("/users/{id}/password", axum::routing::put(reset_password))
}

fn internal(error: impl std::fmt::Display) -> ApiError {
    tracing::error!(%error, "account operation failed");
    ApiError::Internal
}

pub(crate) fn superuser(auth: &Authed) -> Result<(), ApiError> {
    if auth.perms.is_superuser() {
        Ok(())
    } else {
        Err(ApiError::Forbidden("Only superusers can manage accounts."))
    }
}

fn actor(auth: &Authed) -> Actor<'_> {
    Actor { user_id: Some(auth.user.id), username: &auth.user.username }
}

async fn details(db: &impl sea_orm::ConnectionTrait, u: &user::Model) -> Result<Value, ApiError> {
    let rows = permissions::entity::Entity::find()
        .filter(permissions::entity::Column::UserId.eq(u.id))
        .order_by_asc(permissions::entity::Column::ModelSlug)
        .order_by_asc(permissions::entity::Column::Action)
        .all(db)
        .await
        .map_err(internal)?;
    let grants: Vec<_> = rows.into_iter().map(|r| json!({"model":r.model_slug,"action":r.action})).collect();
    let totp = crate::totp::find_active(db, u.id).await.map_err(internal)?;
    Ok(json!({"id":u.id,"username":u.username,"email":u.email,"is_active":u.is_active,
        "is_staff":u.is_staff,"is_superuser":u.is_superuser,"totp_enabled":totp.is_some(),
        "created_at":u.created_at,"grants":grants}))
}

fn version(u: &user::Model, details: &Value) -> String {
    // Include the password hash so concurrent resets invalidate previously fetched versions,
    // without returning password material in the response.
    let mut fields = caravel_core::JsonMap::new();
    fields.insert("account".into(), details.clone());
    fields.insert("secret".into(), json!(u.password_hash));
    caravel_core::etag(&fields)
}

/// The ETag of `GET /users/{id}`, unquoted.
pub(crate) async fn current_version(
    db: &impl sea_orm::ConnectionTrait,
    u: &user::Model,
) -> Result<String, ApiError> {
    Ok(version(u, &details(db, u).await?))
}

fn response(u: &user::Model, details: Value) -> Response {
    let tag = format!("\"{}\"", version(u, &details));
    let mut res = Json(details).into_response();
    res.headers_mut().insert(header::ETAG, tag.parse().expect("hex etag"));
    res
}

async fn self_account(State(state): State<AdminState>, auth: Authed) -> Result<Response, ApiError> {
    let d = details(&state.db, &auth.user).await?;
    Ok(response(&auth.user, d))
}

async fn users(State(state): State<AdminState>, auth: Authed) -> Result<Json<Value>, ApiError> {
    superuser(&auth)?;
    let rows = user::Entity::find().order_by_asc(user::Column::Id).all(&state.db).await.map_err(internal)?;
    let mut results = Vec::with_capacity(rows.len());
    for row in &rows {
        results.push(details(&state.db, row).await?);
    }
    Ok(Json(json!({"results":results})))
}

async fn get_user(
    State(state): State<AdminState>,
    auth: Authed,
    Path(id): Path<i32>,
) -> Result<Response, ApiError> {
    superuser(&auth)?;
    let u = user::Entity::find_by_id(id).one(&state.db).await.map_err(internal)?.ok_or(ApiError::NotFound)?;
    let d = details(&state.db, &u).await?;
    Ok(response(&u, d))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewUser {
    username: String,
    password: String,
    email: Option<String>,
}

async fn create(
    State(state): State<AdminState>,
    auth: Authed,
    ApiJson(body): ApiJson<NewUser>,
) -> Result<Response, ApiError> {
    superuser(&auth)?;
    auth::validate_username(&body.username).map_err(invalid)?;
    auth::validate_new_password(&body.username, &body.password).map_err(invalid)?;
    let password_hash = hash(body.password).await?;
    let txn = state.db.begin().await.map_err(internal)?;
    let u = user::ActiveModel {
        username: Set(body.username),
        password_hash: Set(password_hash),
        is_active: Set(true),
        // Accounts created through the admin are admin accounts (ADR-0021): they may
        // sign in to `/admin/`; the grants below decide what they can do there.
        is_staff: Set(true),
        is_superuser: Set(false),
        created_at: Set(auth::now()),
        ..Default::default()
    }
    .insert(&txn)
    .await
    .map_err(|e| match e.sql_err() {
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_)) => {
            ApiError::BadRequest("Username already exists.".into())
        }
        _ => internal(e),
    })?;
    let email = auth::set_email(&txn, u.id, body.email.as_deref()).await.map_err(invalid)?;
    let u = user::Model { email, ..u };
    audit::try_record(
        &txn,
        actor(&auth),
        "user_created",
        None,
        Some(i64::from(u.id)),
        Some(json!({"username":u.username})),
    )
    .await
    .map_err(internal)?;
    txn.commit().await.map_err(internal)?;
    let d = details(&state.db, &u).await?;
    let mut res = response(&u, d);
    *res.status_mut() = StatusCode::CREATED;
    Ok(res)
}

fn invalid(e: auth::AuthError) -> ApiError {
    match e {
        auth::AuthError::Db(e) => internal(e),
        auth::AuthError::Hash => internal("hashing failed"),
        e => ApiError::BadRequest(e.to_string()),
    }
}

async fn hash(password: String) -> Result<String, ApiError> {
    tokio::task::spawn_blocking(move || auth::hash_password(&password))
        .await
        .map_err(internal)?
        .map_err(internal)
}

async fn verify(password: String, password_hash: String) -> Result<bool, ApiError> {
    tokio::task::spawn_blocking(move || auth::verify_password(&password, &password_hash))
        .await
        .map_err(internal)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    model: String,
    action: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UserEdit {
    is_active: bool,
    grants: Vec<Grant>,
    /// Left out: unchanged. `null`: removed.
    #[serde(default, deserialize_with = "present")]
    email: Option<Option<String>>,
}

/// `Some(None)` for a `null`, so that it differs from a field that is not there.
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::deserialize(d).map(Some)
}

async fn update_user(
    State(state): State<AdminState>,
    auth: Authed,
    Path(id): Path<i32>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<UserEdit>,
) -> Result<Response, ApiError> {
    superuser(&auth)?;
    let expected = if_match(&headers)?;
    if id == auth.user.id && !body.is_active {
        return Err(ApiError::BadRequest("Cannot deactivate your own account.".into()));
    }
    let mut wanted = std::collections::BTreeSet::new();
    for g in body.grants {
        if !state.models.iter().any(|m| m.meta().slug == g.model) || Action::parse(&g.action).is_none() {
            return Err(ApiError::BadRequest("Unknown model or action.".into()));
        }
        wanted.insert((g.model, g.action));
    }
    let txn = state.db.begin().await.map_err(internal)?;
    let u = user::Entity::find_by_id(id).one(&txn).await.map_err(internal)?.ok_or(ApiError::NotFound)?;
    let before = details(&txn, &u).await?;
    if version(&u, &before) != expected {
        return Err(ApiError::PreconditionFailed);
    }
    let mut active = u.clone().into_active_model();
    active.is_active = Set(body.is_active);
    let mut updated = active.update(&txn).await.map_err(internal)?;
    if let Some(email) = body.email
        && email != updated.email
    {
        updated.email = auth::set_email(&txn, id, email.as_deref()).await.map_err(invalid)?;
    }
    if !body.is_active {
        // Refused while inactive anyway; this keeps an unfinished login from working after a quick reactivation.
        crate::totp::end_challenges(&txn, id).await.map_err(internal)?;
    }
    permissions::entity::Entity::delete_many()
        .filter(permissions::entity::Column::UserId.eq(id))
        .exec(&txn)
        .await
        .map_err(internal)?;
    for (model, action) in wanted {
        permissions::entity::ActiveModel {
            user_id: Set(id),
            model_slug: Set(model),
            action: Set(action),
            ..Default::default()
        }
        .insert(&txn)
        .await
        .map_err(internal)?;
    }
    let after = details(&txn, &updated).await?;
    audit::try_record(
        &txn,
        actor(&auth),
        "user_updated",
        None,
        Some(i64::from(id)),
        Some(json!({"before": before,"after":after})),
    )
    .await
    .map_err(internal)?;
    txn.commit().await.map_err(internal)?;
    Ok(response(&updated, after))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordChange {
    current_password: String,
    new_password: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordReset {
    new_password: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmailChange {
    current_password: String,
    /// `null` removes it.
    #[serde(deserialize_with = "Option::deserialize")]
    email: Option<String>,
}

/// Check the signed-in account's password again, before a change that a session alone must not make.
///
/// Bounds the Argon2id verification cost per account (M6-02 audit): a stolen session must not
/// become an unlimited password-guessing oracle, and every guess costs a full hash. Same budget
/// and window as login, keyed per user, cleared on success.
pub(crate) async fn confirm_password(
    state: &AdminState,
    auth: &Authed,
    password: String,
) -> Result<(), ApiError> {
    let key = format!("pw:{}", auth.user.id);
    check_budget(&*state.user_limiter, &key).await?;
    if !verify(password, auth.user.password_hash.clone()).await? {
        return Err(ApiError::Forbidden("Current password is incorrect."));
    }
    state.user_limiter.reset(&key).await;
    Ok(())
}

async fn change_password(
    State(state): State<AdminState>,
    auth: Authed,
    headers: HeaderMap,
    ApiJson(body): ApiJson<PasswordChange>,
) -> Result<StatusCode, ApiError> {
    let expected = if_match(&headers)?;
    confirm_password(&state, &auth, body.current_password).await?;
    change_secret(&state, &auth, auth.user.id, expected, body.new_password, "password_changed").await
}

/// The account's own address. It needs the password: reset links go there, so with a session alone an intruder could
/// turn a stolen session into the account.
async fn change_email(
    State(state): State<AdminState>,
    auth: Authed,
    headers: HeaderMap,
    ApiJson(body): ApiJson<EmailChange>,
) -> Result<StatusCode, ApiError> {
    let expected = if_match(&headers)?;
    confirm_password(&state, &auth, body.current_password).await?;
    let id = auth.user.id;
    let txn = state.db.begin().await.map_err(internal)?;
    let u = user::Entity::find_by_id(id).one(&txn).await.map_err(internal)?.ok_or(ApiError::NotFound)?;
    if current_version(&txn, &u).await? != expected {
        return Err(ApiError::PreconditionFailed);
    }
    let email = auth::set_email(&txn, id, body.email.as_deref()).await.map_err(invalid)?;
    let detail = json!({"before": u.email, "after": email});
    audit::try_record(&txn, actor(&auth), "email_changed", None, Some(i64::from(id)), Some(detail))
        .await
        .map_err(internal)?;
    txn.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn reset_password(
    State(state): State<AdminState>,
    auth: Authed,
    Path(id): Path<i32>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<PasswordReset>,
) -> Result<StatusCode, ApiError> {
    superuser(&auth)?;
    change_secret(&state, &auth, id, if_match(&headers)?, body.new_password, "password_reset").await
}

async fn change_secret(
    state: &AdminState,
    auth: &Authed,
    id: i32,
    expected: String,
    password: String,
    event: &str,
) -> Result<StatusCode, ApiError> {
    let snapshot =
        user::Entity::find_by_id(id).one(&state.db).await.map_err(internal)?.ok_or(ApiError::NotFound)?;
    if version(&snapshot, &details(&state.db, &snapshot).await?) != expected {
        return Err(ApiError::PreconditionFailed);
    }
    auth::validate_new_password(&snapshot.username, &password).map_err(invalid)?;
    let hashed = hash(password).await?;

    let txn = state.db.begin().await.map_err(internal)?;
    let u = user::Entity::find_by_id(id).one(&txn).await.map_err(internal)?.ok_or(ApiError::NotFound)?;
    if version(&u, &details(&txn, &u).await?) != expected {
        return Err(ApiError::PreconditionFailed);
    }
    let mut update = u.into_active_model();
    update.password_hash = Set(hashed);
    update.update(&txn).await.map_err(internal)?;
    crate::resets::revoke_outstanding(&txn, id).await.map_err(internal)?;
    let mut sessions = session::Entity::delete_many().filter(session::Column::UserId.eq(id));
    if id == auth.user.id && event == "password_changed" {
        sessions = sessions.filter(session::Column::TokenHash.ne(&auth.token_hash));
    }
    sessions.exec(&txn).await.map_err(internal)?;
    audit::try_record(&txn, actor(auth), event, None, Some(i64::from(id)), None).await.map_err(internal)?;
    txn.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
