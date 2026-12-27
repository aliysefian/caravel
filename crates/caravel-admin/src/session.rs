use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, header};
use caravel_http::{ApiError, AuditEvent, AuditSink, Authenticator, Principal, ct_eq, random_token};
use sea_orm::{ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, IntoActiveModel, QueryFilter};

use crate::AdminConfig;
use crate::auth::{hash_token, now, session, user};
use crate::permissions::{self, Permissions};
use crate::site::AdminState;
use crate::tokens::BearerAuthenticator;

pub const COOKIE_NAME: &str = "caravel_admin_session";
pub const CSRF_HEADER: &str = "x-csrf-token";
/// Don't write `last_seen_at` on every request.
const TOUCH_INTERVAL_SECS: i64 = 60;

/// An authenticated, active administrator. Extracting it *is* the
/// authorization check, and for state-changing methods also the CSRF check, so
/// a handler cannot forget either. On the `/admin/` surface it additionally
/// requires the account to be staff (ADR-0021): a valid session of a non-staff
/// account is a 403 on every admin route.
pub struct Authed {
    pub user: user::Model,
    pub perms: Permissions,
    pub csrf_token: String,
    pub(crate) token_hash: String,
}

impl Authed {
    /// The identity row-level policies see (ADR-0020). Superuser callers bypass
    /// every policy inside the adapter, exactly as at model level.
    pub fn row_caller(&self) -> caravel_core::RowCaller {
        caravel_core::RowCaller::new(self.user.is_superuser, self.user.id as i64, &self.user.username)
    }
}

pub(crate) fn set_cookie(token: &str, cfg: &AdminConfig) -> String {
    format!(
        "{COOKIE_NAME}={token}; Path={}; HttpOnly; SameSite=Strict; Max-Age={}{}",
        cfg.session_cookie_path,
        cfg.session_max_age.as_secs(),
        if cfg.secure_cookies { "; Secure" } else { "" }
    )
}

pub(crate) fn clear_cookie(cfg: &AdminConfig) -> String {
    format!(
        "{COOKIE_NAME}=; Path={}; HttpOnly; SameSite=Strict; Max-Age=0{}",
        cfg.session_cookie_path,
        if cfg.secure_cookies { "; Secure" } else { "" }
    )
}

fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find_map(|(k, v)| (k == name).then_some(v))
}

/// Origin must be same-host (or explicitly trusted) when present. Absent
/// `Origin` is accepted: non-browser clients still need the CSRF token.
pub(crate) fn origin_allowed(headers: &HeaderMap, cfg: &AdminConfig) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else { return true };
    let Ok(origin) = origin.to_str() else { return false };
    if cfg.trusted_origins.iter().any(|t| t == origin) {
        return true;
    }
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    match (origin.split_once("://"), host) {
        (Some((_, o_host)), Some(h)) => o_host.eq_ignore_ascii_case(h),
        _ => false,
    }
}

pub(crate) async fn create(
    db: &sea_orm::DatabaseConnection,
    user_id: i32,
    cfg: &AdminConfig,
) -> Result<(String, String), sea_orm::DbErr> {
    let token = random_token();
    let csrf = random_token();
    let t = now();
    // Opportunistic cleanup of dead sessions.
    session::Entity::delete_many().filter(session::Column::ExpiresAt.lt(t)).exec(db).await?;
    session::ActiveModel {
        token_hash: Set(hash_token(&token)),
        user_id: Set(user_id),
        csrf_token: Set(csrf.clone()),
        created_at: Set(t),
        last_seen_at: Set(t),
        expires_at: Set(t + cfg.session_max_age.as_secs() as i64),
        ..Default::default()
    }
    .insert(db)
    .await?;
    Ok((token, csrf))
}

pub(crate) async fn destroy(db: &sea_orm::DatabaseConnection, token_hash: &str) {
    if let Err(e) =
        session::Entity::delete_many().filter(session::Column::TokenHash.eq(token_hash)).exec(db).await
    {
        tracing::error!(error = %e, "failed to delete session");
    }
}

impl FromRequestParts<AdminState> for Authed {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AdminState) -> Result<Self, ApiError> {
        let authed = authenticate(&state.db, &state.config, parts).await?;
        // The staff gate lives here, not in the shared `authenticate()`: that function
        // also backs `SessionAuthenticator`, which serves REST session callers, and
        // REST policies are unaffected by `is_staff` (ADR-0021).
        if !authed.user.is_staff {
            return Err(ApiError::Forbidden("This account cannot access the admin."));
        }
        Ok(authed)
    }
}

/// Session + CSRF check shared by the admin's own extractor and [`SessionAuthenticator`].
pub(crate) async fn authenticate(
    db: &sea_orm::DatabaseConnection,
    config: &AdminConfig,
    parts: &Parts,
) -> Result<Authed, ApiError> {
    let token = cookie_value(&parts.headers, COOKIE_NAME).ok_or(ApiError::Unauthorized)?;
    let token_hash = hash_token(token);
    let internal = |e: sea_orm::DbErr| {
        tracing::error!(error = %e, "session lookup failed");
        ApiError::Internal
    };

    let row = session::Entity::find()
        .filter(session::Column::TokenHash.eq(&token_hash))
        .one(db)
        .await
        .map_err(internal)?
        .ok_or(ApiError::Unauthorized)?;

    let t = now();
    let idle = config.session_idle_timeout.as_secs() as i64;
    if row.expires_at <= t || row.last_seen_at + idle <= t {
        destroy(db, &token_hash).await;
        return Err(ApiError::Unauthorized);
    }
    let user = user::Entity::find_by_id(row.user_id)
        .one(db)
        .await
        .map_err(internal)?
        .filter(|u| u.is_active)
        .ok_or(ApiError::Unauthorized)?;

    let perms = permissions::load(db, &user).await.map_err(internal)?;

    if !matches!(parts.method, Method::GET | Method::HEAD | Method::OPTIONS) {
        if !origin_allowed(&parts.headers, config) {
            return Err(ApiError::Forbidden("Cross-origin request rejected."));
        }
        let supplied = parts.headers.get(CSRF_HEADER).and_then(|v| v.to_str().ok());
        if !supplied.is_some_and(|s| ct_eq(s, &row.csrf_token)) {
            return Err(ApiError::Forbidden("CSRF token missing or invalid."));
        }
    }

    if t - row.last_seen_at >= TOUCH_INTERVAL_SECS {
        let csrf = row.csrf_token.clone();
        let mut active = row.into_active_model();
        active.last_seen_at = Set(t);
        if let Err(e) = active.update(db).await {
            tracing::warn!(error = %e, "failed to refresh session");
        }
        return Ok(Authed { user, perms, csrf_token: csrf, token_hash });
    }
    Ok(Authed { user, perms, csrf_token: row.csrf_token, token_hash })
}

/// The admin's session authentication offered to other API crates (see `caravel_http::Authenticator`).
/// Same cookie, same CSRF and `Origin` rules, same per-request permission loading as the admin API.
#[derive(Clone)]
pub struct SessionAuthenticator {
    pub(crate) db: sea_orm::DatabaseConnection,
    pub(crate) config: AdminConfig,
}

#[async_trait::async_trait]
impl Authenticator for SessionAuthenticator {
    async fn authenticate(&self, parts: &Parts) -> Result<Option<Principal>, ApiError> {
        if cookie_value(&parts.headers, COOKIE_NAME).is_none() {
            return Ok(None);
        }
        let a = authenticate(&self.db, &self.config, parts).await?;
        Ok(Some(Principal::new(
            i64::from(a.user.id),
            a.user.username,
            a.perms.is_superuser(),
            a.perms.grants().map(|(slug, action)| (slug.to_owned(), action.as_str().to_owned())),
        )))
    }
}

/// Session **or** bearer token, never both: a request carrying an
/// `Authorization` header and a session cookie is rejected (400) rather than
/// guessed (ADR-0021). The bearer half ([`caravel_auth::tokens::BearerAuthenticator`])
/// lives in `caravel-auth`; the composite lives here because the cookie half
/// does (cookie name, CSRF and `Origin` rules are admin's).
#[derive(Clone)]
pub struct CompositeAuthenticator {
    session: SessionAuthenticator,
    bearer: BearerAuthenticator,
}

impl CompositeAuthenticator {
    pub(crate) fn new(session: SessionAuthenticator, bearer: BearerAuthenticator) -> Self {
        Self { session, bearer }
    }
}

#[async_trait::async_trait]
impl Authenticator for CompositeAuthenticator {
    fn accepts_bearer(&self) -> bool {
        self.bearer.accepts_bearer()
    }

    async fn authenticate(&self, parts: &Parts) -> Result<Option<Principal>, ApiError> {
        let has_auth = parts.headers.contains_key(header::AUTHORIZATION);
        let has_cookie = cookie_value(&parts.headers, COOKIE_NAME).is_some();
        match (has_auth, has_cookie) {
            (true, true) => Err(ApiError::BadRequest(
                "Both a session cookie and an Authorization header were sent; use one.".into(),
            )),
            (true, false) => self.bearer.authenticate(parts).await,
            (false, true) => self.session.authenticate(parts).await,
            (false, false) => Ok(None),
        }
    }
}

/// Writes REST audit entries into the admin's audit log.
#[derive(Clone)]
pub struct AdminAuditSink {
    pub(crate) db: sea_orm::DatabaseConnection,
}

#[async_trait::async_trait]
impl AuditSink for AdminAuditSink {
    async fn record(&self, e: AuditEvent) {
        let actor = crate::audit::Actor {
            user_id: e.actor_id.and_then(|i| i32::try_from(i).ok()),
            username: &e.actor,
        };
        crate::audit::record(&self.db, actor, &e.event, e.resource.as_deref(), e.object_id, e.detail).await;
    }

    async fn record_in_transaction(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        e: AuditEvent,
    ) -> Result<(), String> {
        crate::audit::try_record(
            txn,
            crate::audit::Actor {
                user_id: e.actor_id.and_then(|id| i32::try_from(id).ok()),
                username: &e.actor,
            },
            &e.event,
            e.resource.as_deref(),
            e.object_id,
            e.detail,
        )
        .await
        .map_err(|error| {
            tracing::error!(%error, "transactional audit insert failed");
            "audit insert failed".to_owned()
        })
    }
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(
                axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        h
    }

    #[test]
    fn cookie_parsing() {
        let h = headers(&[("cookie", "a=1; caravel_admin_session=tok; b=2")]);
        assert_eq!(cookie_value(&h, COOKIE_NAME), Some("tok"));
        assert_eq!(cookie_value(&h, "missing"), None);
        // A cookie whose name merely ends with ours must not match.
        let h = headers(&[("cookie", "x_caravel_admin_session=evil")]);
        assert_eq!(cookie_value(&h, COOKIE_NAME), None);
    }

    #[test]
    fn origin_rules() {
        let cfg =
            AdminConfig { trusted_origins: vec!["https://admin.example.com".into()], ..Default::default() };
        assert!(origin_allowed(&headers(&[("host", "localhost:8000")]), &cfg), "no Origin is allowed");
        assert!(origin_allowed(
            &headers(&[("host", "localhost:8000"), ("origin", "http://localhost:8000")]),
            &cfg
        ));
        assert!(!origin_allowed(
            &headers(&[("host", "localhost:8000"), ("origin", "http://evil.test")]),
            &cfg
        ));
        assert!(!origin_allowed(&headers(&[("host", "localhost:8000"), ("origin", "null")]), &cfg));
        assert!(origin_allowed(
            &headers(&[("host", "internal:80"), ("origin", "https://admin.example.com")]),
            &cfg
        ));
    }
}
