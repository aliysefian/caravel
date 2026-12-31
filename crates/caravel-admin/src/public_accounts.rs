//! The admin's accounts for pages outside the admin (ADR-0029): sign-in, sign-out and password recovery behind
//! `caravel_http::Accounts`. The steps are the ones of the admin's own API, with the same limits and audit entries.

use std::net::IpAddr;
use std::sync::Arc;

use axum::http::{HeaderMap, HeaderValue, Uri};
use caravel_core::mail::{MailMessage, Mailbox, Mailer};
use caravel_http::{Accounts, ApiError, PasswordResetError, SignIn};
use sea_orm::{ColumnTrait, DbErr, EntityTrait, QueryFilter, QuerySelect, TransactionTrait};
use serde_json::json;
use tokio::sync::Semaphore;

use crate::api::{PasswordStep, check_budget, ip_key, password_step};
use crate::audit::{self, Actor};
use crate::auth::{self, hash_token, session, user};
use crate::resets;
use crate::session::{self as sessions, COOKIE_NAME, cookie_value};
use crate::site::AdminState;
use crate::totp_api::{Factor, second_step};

/// Connections to the mail server at a time. Further mails wait in memory.
const MAILS_AT_ONCE: usize = 4;

/// The configuration cannot work.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AccountsError {
    #[error("public sign-in pages need `AdminConfig::session_cookie_path = \"/\"`, not {0:?}")]
    CookiePath(String),
    #[error(
        "the public URL must be https://host or https://host:port (http:// only for this machine): {0:?}"
    )]
    PublicUrl(String),
}

/// How password reset links are mailed. Accounts without an address get none.
#[derive(Clone)]
pub struct PasswordResetMail {
    mailer: Arc<dyn Mailer>,
    from: Mailbox,
    /// Without a trailing slash.
    public_url: String,
    /// The host in `public_url`.
    site: String,
}

impl PasswordResetMail {
    /// `public_url` is the address visitors use, such as `https://www.example.com`: links are built from it and never
    /// from a request, whose `Host` header anyone can choose. `http` is accepted for this machine only, because the
    /// link is a credential.
    pub fn new(mailer: Arc<dyn Mailer>, from: Mailbox, public_url: &str) -> Result<Self, AccountsError> {
        let bad = || AccountsError::PublicUrl(public_url.to_owned());
        let base = public_url.strip_suffix('/').unwrap_or(public_url);
        let uri: Uri = base.parse().map_err(|_| bad())?;
        let (Some(scheme), Some(authority)) = (uri.scheme_str(), uri.authority()) else { return Err(bad()) };
        let local = matches!(authority.host(), "localhost" | "127.0.0.1" | "[::1]");
        let plain = base.eq_ignore_ascii_case(&format!("{scheme}://{authority}"));
        if !plain || authority.as_str().contains('@') || !(scheme == "https" || scheme == "http" && local) {
            return Err(bad());
        }
        Ok(Self { mailer, from, public_url: base.to_owned(), site: authority.to_string() })
    }

    fn message(&self, to: &str, username: &str, link: &str) -> Result<MailMessage, String> {
        let site = &self.site;
        let minutes = resets::RESET_TTL_SECS / 60;
        MailMessage::builder(self.from.clone())
            .to(Mailbox::new(to).map_err(|e| e.to_string())?)
            .subject(format!("Reset your password on {site}"))
            .text(format!(
                "Someone asked for a new password for your account {username} on {site}.\n\n\
                 Choose one here:\n\n{link}\n\n\
                 The link works once, for {minutes} minutes. If it was not you, ignore this message: \
                 your password stays as it is.\n"
            ))
            .build()
            .map_err(|e| e.to_string())
    }
}

/// The admin's accounts behind [`Accounts`], made by [`AdminSite::accounts`](crate::AdminSite::accounts).
#[derive(Clone)]
pub struct AdminAccounts {
    state: AdminState,
    mail: Option<PasswordResetMail>,
    slots: Arc<Semaphore>,
}

impl AdminAccounts {
    pub(crate) fn new(state: AdminState) -> Result<Self, AccountsError> {
        if state.config.session_cookie_path != "/" {
            return Err(AccountsError::CookiePath(state.config.session_cookie_path.clone()));
        }
        Ok(Self { state, mail: None, slots: Arc::new(Semaphore::new(MAILS_AT_ONCE)) })
    }

    /// Let people request a reset link by mail.
    pub fn with_password_reset(mut self, mail: PasswordResetMail) -> Self {
        self.mail = Some(mail);
        self
    }

    fn cookie(&self, token: &str) -> Result<HeaderValue, ApiError> {
        secret_header(&sessions::set_cookie(token, &self.state.config))
    }
}

fn secret_header(value: &str) -> Result<HeaderValue, ApiError> {
    let mut value = HeaderValue::from_str(value).map_err(|e| {
        tracing::error!(error = %e, "session_cookie_path is no valid cookie attribute");
        ApiError::Internal
    })?;
    value.set_sensitive(true);
    Ok(value)
}

#[async_trait::async_trait]
impl Accounts for AdminAccounts {
    async fn sign_in(&self, ip: Option<IpAddr>, username: &str, password: &str) -> Result<SignIn, ApiError> {
        match password_step(&self.state, ip, username, password.to_owned()).await? {
            PasswordStep::SignedIn { token, .. } => Ok(SignIn::Done(self.cookie(&token)?)),
            PasswordStep::CodeRequired(challenge) => Ok(SignIn::CodeRequired(challenge)),
        }
    }

    async fn finish_sign_in(
        &self,
        ip: Option<IpAddr>,
        pending: &str,
        code: &str,
    ) -> Result<HeaderValue, ApiError> {
        let (_, token, _) = second_step(&self.state, ip, pending, Factor::from_input(code)).await?;
        self.cookie(&token)
    }

    async fn sign_out(&self, headers: &HeaderMap) -> Result<HeaderValue, ApiError> {
        let failed = |error: DbErr| {
            tracing::error!(%error, "sign-out failed");
            ApiError::Internal
        };
        if let Some(token) = cookie_value(headers, COOKIE_NAME) {
            let db = &self.state.db;
            let ended = session::Entity::find()
                .filter(session::Column::TokenHash.eq(hash_token(token)))
                .one(db)
                .await
                .map_err(failed)?;
            if let Some(row) = ended {
                let owner = user::Entity::find_by_id(row.user_id).one(db).await.map_err(failed)?;
                session::Entity::delete_by_id(row.id).exec(db).await.map_err(failed)?;
                let username = owner.map(|u| u.username).unwrap_or_default();
                let actor = Actor { user_id: Some(row.user_id), username: &username };
                audit::record(db, actor, "logout", None, None, None).await;
            }
        }
        secret_header(&sessions::clear_cookie(&self.state.config))
    }

    fn sends_reset_mail(&self) -> bool {
        self.mail.is_some()
    }

    async fn request_password_reset(
        &self,
        ip: Option<IpAddr>,
        email: &str,
        path: &str,
    ) -> Result<(), ApiError> {
        let Some(mail) = self.mail.clone() else { return Err(ApiError::NotFound) };
        check_budget(&*self.state.reset_limiter, &ip_key("reset:request", ip)).await?;
        let email = auth::normalize_email(email).map_err(|e| ApiError::BadRequest(e.to_string()))?;
        // Against flooding a mailbox. Counted for every address, so that the answer does not tell which are known.
        check_budget(&*self.state.user_limiter, &format!("reset:mail:{email}")).await?;

        // Everything that depends on the address happens after the answer, or its duration would tell.
        let (state, slots, path) = (self.state.clone(), self.slots.clone(), path.to_owned());
        tokio::spawn(async move {
            let _slot = slots.acquire_owned().await;
            // The reason only: an address in the log would tell who asked.
            if let Err(error) = send_reset(&state, &mail, &email, &path).await {
                tracing::error!(%error, "a password reset mail was not sent");
            }
        });
        Ok(())
    }

    async fn reset_password(
        &self,
        ip: Option<IpAddr>,
        token: &str,
        new_password: &str,
    ) -> Result<(), PasswordResetError> {
        crate::reset_api::redeem(&self.state, ip, token, new_password.to_owned()).await
    }
}

async fn send_reset(
    state: &AdminState,
    mail: &PasswordResetMail,
    email: &str,
    path: &str,
) -> Result<(), String> {
    let db_error = |e: DbErr| e.to_string();
    let txn = state.db.begin().await.map_err(db_error)?;
    // Locked (PostgreSQL; SQLite has one writer): a change of the address at the same time either is seen here, or
    // finds and ends the token.
    let owner = user::Entity::find()
        .filter(user::Column::Email.eq(email))
        .filter(user::Column::IsActive.eq(true))
        .lock_shared()
        .one(&txn)
        .await
        .map_err(db_error)?;
    let Some(owner) = owner else { return Ok(()) };
    let (row, token) = resets::add_reset(&txn, owner.id).await.map_err(|e| e.to_string())?;
    let link = format!("{}{path}?token={token}", mail.public_url);
    let message = mail.message(email, &owner.username, &link)?;
    let actor = Actor { user_id: Some(owner.id), username: &owner.username };
    let detail = json!({ "via": "email", "reset": { "id": row.id, "expires_at": row.expires_at } });
    audit::try_record(&txn, actor, "reset_token_requested", None, None, Some(detail))
        .await
        .map_err(db_error)?;
    txn.commit().await.map_err(db_error)?;
    mail.mailer.send(&message).await.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use caravel_core::mail::MemoryMailer;

    use super::*;

    fn mail(public_url: &str) -> Result<PasswordResetMail, AccountsError> {
        let from = Mailbox::new("noreply@example.com").unwrap();
        PasswordResetMail::new(Arc::new(MemoryMailer::default()), from, public_url)
    }

    #[test]
    fn links_need_an_unambiguous_and_encrypted_base() {
        for (url, base) in [
            ("https://www.example.com", "https://www.example.com"),
            ("https://www.example.com/", "https://www.example.com"),
            ("https://example.com:8443", "https://example.com:8443"),
            ("http://localhost:8000", "http://localhost:8000"),
            ("http://127.0.0.1:8000/", "http://127.0.0.1:8000"),
            ("http://[::1]:8000", "http://[::1]:8000"),
        ] {
            assert_eq!(mail(url).ok().map(|m| m.public_url).as_deref(), Some(base), "{url}");
        }
        for bad in [
            "",
            "/",
            "www.example.com",
            "http://www.example.com",
            "http://localhost.evil.test",
            "ftp://example.com",
            "https://",
            "https://user:pw@example.com",
            "https://example.com/app",
            "https://example.com//",
            "https://example.com?x=1",
            "https://example.com#x",
            "https://exam ple.com",
        ] {
            assert!(mail(bad).is_err(), "{bad:?}");
        }
    }
}
