//! The contract behind public sign-in pages: `caravel-web` renders them, the admin's accounts implement
//! [`Accounts`], and neither depends on the other.

use std::fmt;
use std::net::IpAddr;

use async_trait::async_trait;
use axum::http::{HeaderMap, HeaderValue};

use crate::ApiError;

/// Signing in and out, and password recovery, for pages outside the admin.
///
/// Implementations limit the attempts and write the audit log. They do **not** see where a request came from: the
/// caller must have refused cross-site requests and checked the CSRF token of an existing session, as
/// `caravel_web::Form` does.
///
/// `ip` is the peer's address, `None` if unknown (all such callers then share one budget).
#[async_trait]
pub trait Accounts: Send + Sync {
    /// Check username and password. [`ApiError::Unauthorized`] for an unknown or inactive account and for a wrong
    /// password alike.
    async fn sign_in(&self, ip: Option<IpAddr>, username: &str, password: &str) -> Result<SignIn, ApiError>;

    /// Finish a sign-in that needed a code: one from the authenticator app or a recovery code. Returns the
    /// `Set-Cookie` value of the new session.
    ///
    /// [`ApiError::Forbidden`]: the code is wrong, `pending` can be used again. [`ApiError::Unauthorized`]: `pending`
    /// is unknown, used or expired, or the account has changed; start again.
    async fn finish_sign_in(
        &self,
        ip: Option<IpAddr>,
        pending: &str,
        code: &str,
    ) -> Result<HeaderValue, ApiError>;

    /// End the session these request headers carry, whoever owns it. Returns the `Set-Cookie` value that removes
    /// the cookie, also when there was no session.
    async fn sign_out(&self, headers: &HeaderMap) -> Result<HeaderValue, ApiError>;

    /// Whether [`Accounts::request_password_reset`] can send anything.
    fn sends_reset_mail(&self) -> bool {
        false
    }

    /// Mail a reset link to the account with this address, if there is one. The answer must not tell, by its content
    /// or its timing, whether there is.
    ///
    /// `path` is where the link leads on this site: an absolute path, to which `?token=…` is added. The host comes
    /// from the implementation's configuration and never from the request, whose `Host` header anyone can choose.
    async fn request_password_reset(
        &self,
        ip: Option<IpAddr>,
        email: &str,
        path: &str,
    ) -> Result<(), ApiError>;

    /// Set a new password with a reset token, once. Ends the account's sessions; signs nobody in.
    async fn reset_password(
        &self,
        ip: Option<IpAddr>,
        token: &str,
        new_password: &str,
    ) -> Result<(), PasswordResetError>;
}

/// What a right password leads to.
pub enum SignIn {
    /// Signed in. The value for `Set-Cookie`, a secret.
    Done(HeaderValue),
    /// The account has two-factor login. The secret to send back with the code, for
    /// [`Accounts::finish_sign_in`]; it is not a session.
    CodeRequired(String),
}

/// Never shows the secrets.
impl fmt::Debug for SignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Done(_) => "Done",
            Self::CodeRequired(_) => "CodeRequired",
        })
    }
}

/// Why a password was not replaced.
#[derive(Debug)]
#[non_exhaustive]
pub enum PasswordResetError {
    /// Unknown, expired or used, without saying which.
    InvalidToken,
    /// The new password is not acceptable; the text says why. The token can be used again.
    Password(String),
    Api(ApiError),
}

impl From<ApiError> for PasswordResetError {
    fn from(e: ApiError) -> Self {
        Self::Api(e)
    }
}

/// The answers of the JSON API.
impl From<PasswordResetError> for ApiError {
    fn from(e: PasswordResetError) -> Self {
        match e {
            PasswordResetError::InvalidToken => {
                ApiError::BadRequest("Invalid or expired reset token.".into())
            }
            PasswordResetError::Password(reason) => ApiError::BadRequest(reason),
            PasswordResetError::Api(e) => e,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_has_no_secrets() {
        for value in [
            SignIn::Done(HeaderValue::from_static("session=s3cret")),
            SignIn::CodeRequired("cl_s3cret".into()),
        ] {
            assert!(!format!("{value:?}").contains("s3cret"));
        }
    }
}
