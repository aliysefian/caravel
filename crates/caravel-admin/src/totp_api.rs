//! The optional second factor over HTTP (M4-06, ADR-0021): the second step of
//! a login (`POST /login/totp`), the signed-in account's own settings
//! (`/account/totp`), and the superuser's reset (`DELETE /users/{id}/totp`).
//! Storage and the single-use rules live in [`caravel_auth::totp`].
//!
//! Three rules hold everywhere here:
//!
//! * a code is only looked at after its account's budget was charged. The
//!   budget is keyed by account and refilled only by a right code, so starting
//!   the login again does not help a guesser;
//! * using a code, using up the login challenge and what they allow are one
//!   transaction: a refused request leaves nothing behind but its audit entry;
//! * secrets, codes and challenges appear in response bodies only, never in
//!   logs, errors, audit entries or URLs. The request types have no `Debug`.
use std::net::IpAddr;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use caravel_http::{ApiError, ApiJson};
use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QuerySelect, TransactionTrait};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::accounts;
use crate::api::{ClientIp, check_budget, if_match, ip_key, login_key, signed_in};
use crate::audit::{self, Actor};
use crate::auth::{hash_token, now, session, user};
use crate::session::{self as sessions, Authed};
use crate::site::AdminState;
use crate::totp::{self, enrolment};

pub(crate) fn router() -> Router<AdminState> {
    Router::new()
        .route("/login/totp", post(login))
        .route("/account/totp", get(status).post(enrol).put(confirm).delete(disable))
        .route("/users/{id}/totp", delete(reset))
}

const INVALID_CODE: ApiError = ApiError::Forbidden("Invalid code.");

fn internal(error: impl std::fmt::Display) -> ApiError {
    tracing::error!(%error, "second-factor operation failed");
    ApiError::Internal
}

fn actor(u: &user::Model) -> Actor<'_> {
    Actor { user_id: Some(u.id), username: &u.username }
}

/// The per-account budget for codes, shared by login, enabling and disabling.
fn code_key(user_id: i32) -> String {
    format!("totp:{user_id}")
}

/// What the client offers as the second factor.
pub(crate) enum Factor {
    Code(String),
    Recovery(String),
}

impl Factor {
    fn from_body(code: Option<String>, recovery_code: Option<String>) -> Result<Self, ApiError> {
        match (code, recovery_code) {
            (Some(code), None) => Ok(Self::Code(code)),
            (None, Some(code)) => Ok(Self::Recovery(code)),
            _ => Err(ApiError::BadRequest("Send either code or recovery_code.".into())),
        }
    }

    /// For a form with one field for both: six digits are a code of the app, anything else a recovery code.
    pub(crate) fn from_input(input: &str) -> Self {
        let mut digits = input.chars().filter(|c| !c.is_whitespace());
        let is_code =
            digits.by_ref().take(6).filter(char::is_ascii_digit).count() == 6 && digits.next().is_none();
        if is_code { Self::Code(input.to_owned()) } else { Self::Recovery(input.to_owned()) }
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Code(_) => "totp",
            Self::Recovery(_) => "recovery_code",
        }
    }

    /// Use the code up. `false` if it is wrong or was used before. The use of a
    /// recovery code is audited with the number that is left.
    async fn consume(
        &self,
        db: &impl ConnectionTrait,
        user: &user::Model,
        enrolled: &enrolment::Model,
    ) -> Result<bool, ApiError> {
        match self {
            Self::Code(code) => match enrolled.secret.matching_step(code, now()) {
                Some(step) => totp::claim_step(db, enrolled, step).await.map_err(internal),
                None => Ok(false),
            },
            Self::Recovery(code) => {
                if !totp::claim_recovery_code(db, user.id, code).await.map_err(internal)? {
                    return Ok(false);
                }
                let left = totp::unused_recovery_codes(db, user.id).await.map_err(internal)?;
                let detail = json!({ "remaining": left });
                audit::try_record(db, actor(user), "recovery_code_used", None, None, Some(detail))
                    .await
                    .map_err(internal)?;
                Ok(true)
            }
        }
    }
}

/// Outside any transaction: the entry must survive the rollback of the refused request.
async fn record_failure(state: &AdminState, user: &user::Model, during: &str, factor: &str) {
    let detail = json!({ "during": during, "factor": factor });
    audit::record(&state.db, actor(user), "totp_failed", None, None, Some(detail)).await;
}

// ----- login ----------------------------------------------------------------

/// The state between the two steps, for an account whose password was right.
pub(crate) async fn challenge(state: &AdminState, user: &user::Model) -> Result<String, ApiError> {
    let challenge = totp::create_challenge(&state.db, user).await.map_err(internal)?;
    audit::record(&state.db, actor(user), "login_code_required", None, None, None).await;
    Ok(challenge)
}

/// The JSON answer to a right password when a code is still needed: 202, no
/// cookie, no CSRF token.
pub(crate) fn code_required(challenge: &str) -> Response {
    let body = json!({
        "totp_required": true,
        "challenge": challenge,
        "expires_in": totp::CHALLENGE_TTL_SECS,
    });
    (StatusCode::ACCEPTED, Json(body)).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SecondStep {
    challenge: String,
    code: Option<String>,
    recovery_code: Option<String>,
}

/// 401: the challenge is unknown, expired, used, or its account changed; sign in
/// again. 403: the code is wrong; the challenge stays usable.
async fn login(
    State(state): State<AdminState>,
    headers: HeaderMap,
    ClientIp(ip): ClientIp,
    ApiJson(body): ApiJson<SecondStep>,
) -> Result<Response, ApiError> {
    if !caravel_http::origin_allowed(&headers, &state.config.trusted_origins) {
        return Err(ApiError::Forbidden("Cross-origin request rejected."));
    }
    let factor = Factor::from_body(body.code, body.recovery_code)?;
    let (user, token, csrf) = second_step(&state, ip, &body.challenge, factor).await?;
    Ok(signed_in(&state, &user, &token, &csrf))
}

/// The second step, for the admin and for public pages. Returns the account, the session token and its CSRF token.
/// The caller has refused cross-origin requests.
pub(crate) async fn second_step(
    state: &AdminState,
    ip: Option<IpAddr>,
    challenge: &str,
    factor: Factor,
) -> Result<(user::Model, String, String), ApiError> {
    check_budget(&*state.ip_limiter, &ip_key("totp", ip)).await?;

    let challenge =
        totp::find_challenge(&state.db, challenge).await.map_err(internal)?.ok_or(ApiError::Unauthorized)?;
    // Only a holder of a challenge gets here, so strangers cannot use up an account's budget.
    let key = code_key(challenge.user_id);
    check_budget(&*state.user_limiter, &key).await?;

    let txn = state.db.begin().await.map_err(internal)?;
    if !totp::claim_challenge(&txn, challenge.id).await.map_err(internal)? {
        return Err(ApiError::Unauthorized);
    }
    // Locked (PostgreSQL; SQLite has one writer): a password change that runs at the same time either is seen here,
    // or finds and deletes the session created below.
    let user = user::Entity::find_by_id(challenge.user_id)
        .lock_shared()
        .one(&txn)
        .await
        .map_err(internal)?
        .filter(|u| challenge.is_for(u))
        .ok_or(ApiError::Unauthorized)?;
    let enrolled = totp::find_active(&txn, user.id).await.map_err(internal)?.ok_or(ApiError::Unauthorized)?;
    if !factor.consume(&txn, &user, &enrolled).await? {
        txn.rollback().await.map_err(internal)?;
        record_failure(state, &user, "login", factor.name()).await;
        return Err(INVALID_CODE);
    }
    let (token, csrf) = sessions::create(&txn, user.id, &state.config).await.map_err(internal)?;
    let detail = json!({ "second_factor": factor.name() });
    audit::try_record(&txn, actor(&user), "login", None, None, Some(detail)).await.map_err(internal)?;
    txn.commit().await.map_err(internal)?;

    state.user_limiter.reset(&key).await;
    state.user_limiter.reset(&login_key(&user.username)).await;
    Ok((user, token, csrf))
}

// ----- the account's own settings ---------------------------------------------

async fn view(db: &impl ConnectionTrait, user_id: i32) -> Result<(Value, String), ApiError> {
    let row = totp::find(db, user_id).await.map_err(internal)?;
    let left = totp::unused_recovery_codes(db, user_id).await.map_err(internal)?;
    let enabled_at = row.as_ref().and_then(|r| r.confirmed_at);
    let view = json!({
        "enabled": enabled_at.is_some(),
        "enabled_at": enabled_at,
        "recovery_codes_remaining": left,
    });
    // The ETag also covers which secret it is, so a replaced enrolment is a new version.
    let mut fields = caravel_core::JsonMap::new();
    fields.insert("totp".into(), view.clone());
    fields.insert("secret".into(), json!(row.map(|r| hash_token(r.secret.as_base32()))));
    Ok((view, caravel_core::etag(&fields)))
}

fn respond(status: StatusCode, body: Value, tag: &str) -> Response {
    let mut res = (status, Json(body)).into_response();
    crate::api::set_header(&mut res, header::ETAG, &format!("\"{tag}\""));
    res
}

async fn status(State(state): State<AdminState>, auth: Authed) -> Result<Response, ApiError> {
    let (view, tag) = view(&state.db, auth.user.id).await?;
    Ok(respond(StatusCode::OK, view, &tag))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Enrol {
    current_password: String,
}

/// Start an enrolment. The secret is in this response only.
async fn enrol(
    State(state): State<AdminState>,
    auth: Authed,
    ApiJson(body): ApiJson<Enrol>,
) -> Result<Response, ApiError> {
    accounts::confirm_password(&state, &auth, body.current_password).await?;
    let txn = state.db.begin().await.map_err(internal)?;
    let pending = totp::begin_enrolment(&txn, auth.user.id)
        .await
        .map_err(internal)?
        .ok_or_else(|| ApiError::BadRequest("Two-factor login is already enabled.".into()))?;
    audit::try_record(&txn, actor(&auth.user), "totp_enrolment_started", None, None, None)
        .await
        .map_err(internal)?;
    let (_, tag) = view(&txn, auth.user.id).await?;
    txn.commit().await.map_err(internal)?;

    let uri = pending.secret.otpauth_uri(&state.config.totp_issuer, &auth.user.username);
    let body = json!({
        "secret": pending.secret.as_base32(),
        "otpauth_uri": uri,
        "qr": qr(&uri),
        "expires_at": pending.created_at + totp::ENROLMENT_TTL_SECS,
    });
    Ok(respond(StatusCode::CREATED, body, &tag))
}

/// The QR code as an SVG path in a `size` × `size` square, so that a page can draw it without an image or inline
/// styles. `null` if the text is too long for a QR code.
fn qr(text: &str) -> Value {
    use std::fmt::Write;
    let Ok(code) = qrcode::QrCode::new(text) else {
        return Value::Null;
    };
    let size = code.width();
    let mut path = String::new();
    for (i, color) in code.to_colors().into_iter().enumerate() {
        if color == qrcode::Color::Dark {
            let _ = write!(path, "M{} {}h1v1h-1z", i % size, i / size);
        }
    }
    json!({ "size": size, "path": path })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirm {
    code: String,
}

/// Enable the second factor with a first valid code. The recovery codes are in
/// this response only. The account's other sessions, which were opened without
/// a code, end.
async fn confirm(
    State(state): State<AdminState>,
    auth: Authed,
    headers: HeaderMap,
    ApiJson(body): ApiJson<Confirm>,
) -> Result<Response, ApiError> {
    let expected = if_match(&headers)?;
    let pending = totp::find(&state.db, auth.user.id).await.map_err(internal)?.ok_or(ApiError::NotFound)?;
    if view(&state.db, auth.user.id).await?.1 != expected {
        return Err(ApiError::PreconditionFailed);
    }
    if pending.confirmed_at.is_some() {
        return Err(ApiError::BadRequest("Two-factor login is already enabled.".into()));
    }
    if pending.created_at + totp::ENROLMENT_TTL_SECS <= now() {
        return Err(ApiError::BadRequest("This setup has expired. Start again.".into()));
    }
    let key = code_key(auth.user.id);
    check_budget(&*state.user_limiter, &key).await?;
    let Some(step) = pending.secret.matching_step(&body.code, now()) else {
        record_failure(&state, &auth.user, "enable", "totp").await;
        return Err(INVALID_CODE);
    };

    let txn = state.db.begin().await.map_err(internal)?;
    // Conditional on the same secret still being pending: that is the version check for concurrent requests.
    let codes =
        totp::activate(&txn, &pending, step).await.map_err(internal)?.ok_or(ApiError::PreconditionFailed)?;
    // Waits for logins with the password alone that are being written, so that the next statement sees their
    // sessions; later ones see the second factor (`api::password_session`).
    user::Entity::find_by_id(auth.user.id).lock_exclusive().one(&txn).await.map_err(internal)?;
    session::Entity::delete_many()
        .filter(session::Column::UserId.eq(auth.user.id))
        .filter(session::Column::TokenHash.ne(&auth.token_hash))
        .exec(&txn)
        .await
        .map_err(internal)?;
    audit::try_record(&txn, actor(&auth.user), "totp_enabled", None, None, None).await.map_err(internal)?;
    let (mut body, tag) = view(&txn, auth.user.id).await?;
    txn.commit().await.map_err(internal)?;
    state.user_limiter.reset(&key).await;

    body["recovery_codes"] = json!(codes);
    Ok(respond(StatusCode::OK, body, &tag))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Disable {
    current_password: String,
    code: Option<String>,
    recovery_code: Option<String>,
}

/// Needs the password **and** a code. The password alone would let someone at an
/// unlocked browser, or with a superuser's stolen session (which can set that
/// account's password without knowing it), remove the protection for good. An
/// owner without device and recovery codes asks a superuser, or uses the CLI.
async fn disable(
    State(state): State<AdminState>,
    auth: Authed,
    headers: HeaderMap,
    ApiJson(body): ApiJson<Disable>,
) -> Result<StatusCode, ApiError> {
    let expected = if_match(&headers)?;
    let factor = Factor::from_body(body.code, body.recovery_code)?;
    accounts::confirm_password(&state, &auth, body.current_password).await?;
    let enrolled =
        totp::find_active(&state.db, auth.user.id).await.map_err(internal)?.ok_or(ApiError::NotFound)?;
    if view(&state.db, auth.user.id).await?.1 != expected {
        return Err(ApiError::PreconditionFailed);
    }
    let key = code_key(auth.user.id);
    check_budget(&*state.user_limiter, &key).await?;

    let txn = state.db.begin().await.map_err(internal)?;
    if !factor.consume(&txn, &auth.user, &enrolled).await? {
        txn.rollback().await.map_err(internal)?;
        record_failure(&state, &auth.user, "disable", factor.name()).await;
        return Err(INVALID_CODE);
    }
    totp::remove(&txn, auth.user.id).await.map_err(internal)?;
    let detail = json!({ "second_factor": factor.name() });
    audit::try_record(&txn, actor(&auth.user), "totp_disabled", None, None, Some(detail))
        .await
        .map_err(internal)?;
    txn.commit().await.map_err(internal)?;
    state.user_limiter.reset(&key).await;
    Ok(StatusCode::NO_CONTENT)
}

// ----- superuser reset ----------------------------------------------------------

/// Remove another account's second factor and end its sessions, like a password
/// reset. `If-Match` is the account's ETag (`GET /users/{id}`).
async fn reset(
    State(state): State<AdminState>,
    auth: Authed,
    Path(id): Path<i32>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    accounts::superuser(&auth)?;
    let expected = if_match(&headers)?;
    // Otherwise a stolen superuser session could skip the password and the code that `disable` asks for.
    if id == auth.user.id {
        return Err(ApiError::BadRequest(
            "Disable your own two-factor login in your account settings.".into(),
        ));
    }
    let txn = state.db.begin().await.map_err(internal)?;
    let target = user::Entity::find_by_id(id).one(&txn).await.map_err(internal)?.ok_or(ApiError::NotFound)?;
    if accounts::current_version(&txn, &target).await? != expected {
        return Err(ApiError::PreconditionFailed);
    }
    if !totp::remove(&txn, id).await.map_err(internal)? {
        return Err(ApiError::NotFound);
    }
    session::Entity::delete_many()
        .filter(session::Column::UserId.eq(id))
        .exec(&txn)
        .await
        .map_err(internal)?;
    let detail = json!({ "username": target.username });
    audit::try_record(&txn, actor(&auth.user), "totp_reset", None, Some(i64::from(id)), Some(detail))
        .await
        .map_err(internal)?;
    txn.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_field_takes_both_kinds_of_code() {
        for (input, name) in [
            ("123456", "totp"),
            (" 123 456 ", "totp"),
            ("12345", "recovery_code"),
            ("1234567", "recovery_code"),
            ("12345a", "recovery_code"),
            ("ABCD-EFGH-IJKL-MNOP", "recovery_code"),
            ("2345-6723-4567-2345", "recovery_code"),
            ("", "recovery_code"),
        ] {
            assert_eq!(Factor::from_input(input).name(), name, "{input:?}");
        }
    }

    #[test]
    fn a_qr_code_is_a_path_over_its_dark_modules() {
        let code = qr("otpauth://totp/Caravel:admin?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Caravel");
        let size = code["size"].as_u64().unwrap();
        assert!((21..=177).contains(&size), "{size}");
        // The first module of the top-left finder pattern is always dark.
        assert!(code["path"].as_str().unwrap().starts_with("M0 0h1v1h-1z"));
        assert_eq!(qr(&"x".repeat(10_000)), Value::Null);
    }
}
