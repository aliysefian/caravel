//! Sending email: a validated [`MailMessage`], the object-safe [`Mailer`]
//! trait and its backends.
//!
//! * [`MemoryMailer`] keeps messages in memory, for tests.
//! * `SmtpMailer` (cargo feature `smtp`) delivers over SMTP with TLS.
//!
//! Application code holds an `Arc<dyn Mailer>`, so tests swap the backend
//! without touching the code that sends. Guide: `docs/email.md`.
//!
//! ```
//! use caravel_core::mail::{MailError, MailMessage, Mailbox, Mailer};
//!
//! async fn welcome(mailer: &dyn Mailer, address: &str) -> Result<(), MailError> {
//!     let message = MailMessage::builder(Mailbox::named("Blog", "noreply@example.com")?)
//!         .to(Mailbox::new(address)?)
//!         .subject("Welcome")
//!         .text("Thanks for signing up.")
//!         .build()?;
//!     mailer.send(&message).await
//! }
//! ```

mod memory;
mod message;
#[cfg(feature = "smtp")]
mod smtp;

use async_trait::async_trait;

pub use memory::MemoryMailer;
pub use message::{
    MAX_BODY_BYTES, MAX_DISPLAY_NAME_BYTES, MAX_RECIPIENTS, MAX_SUBJECT_BYTES, MailMessage,
    MailMessageBuilder, Mailbox, MessageError,
};
#[cfg(feature = "smtp")]
pub use smtp::{DEFAULT_SMTP_TIMEOUT, MAX_SMTP_TIMEOUT, SmtpConfig, SmtpMailer, SmtpSecurity};

/// Delivers messages. Object-safe: share it as `Arc<dyn Mailer>`.
#[async_trait]
pub trait Mailer: Send + Sync {
    /// Hand `message` over for delivery to all of its recipients. `Ok` means
    /// the backend accepted it, not that it reached an inbox.
    async fn send(&self, message: &MailMessage) -> Result<(), MailError>;
}

/// Why a message could not be sent.
///
/// The text is for logs. It never contains credentials or the wording of the
/// server's replies, but it can name internal hosts: answer clients with a
/// generic error.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MailError {
    /// The message itself is invalid; nothing was sent.
    #[error("invalid message: {0}")]
    Message(#[from] MessageError),
    /// The backend was configured with unusable or unsafe settings.
    #[error("invalid mail configuration: {0}")]
    Config(String),
    /// The server refused the login, the sender, a recipient or the content.
    /// 4xx codes are temporary, 5xx codes are permanent.
    #[error("the mail server refused the request with status {code}")]
    Rejected { code: u16 },
    /// The time limit passed. The outcome is unknown: the server may have
    /// accepted the message, so a retry can deliver it twice.
    #[error("the mail server did not finish within the time limit")]
    Timeout,
    /// Connection, TLS (including certificate verification) or protocol failure.
    #[error("mail transport failed: {0}")]
    Transport(String),
}
