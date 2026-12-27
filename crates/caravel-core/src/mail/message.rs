use std::fmt;

use uuid::Uuid;

/// Most recipients (to + cc + bcc) of one message: what RFC 5321 requires every
/// server to accept.
pub const MAX_RECIPIENTS: usize = 100;

/// Largest text and HTML body, counted together.
pub const MAX_BODY_BYTES: usize = 1024 * 1024;

/// Longest subject.
pub const MAX_SUBJECT_BYTES: usize = 998;

/// Longest display name of a [`Mailbox`].
pub const MAX_DISPLAY_NAME_BYTES: usize = 256;

/// Why a message or an address was refused. The text never repeats the
/// offending input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MessageError {
    #[error("the email address is not valid")]
    InvalidAddress,
    #[error("the display name contains characters that are not allowed or is too long")]
    InvalidDisplayName,
    #[error("the subject contains characters that are not allowed or is too long")]
    InvalidSubject,
    #[error("the body contains a NUL character")]
    InvalidBody,
    #[error("the message has no recipient")]
    NoRecipient,
    #[error("the message has more than {MAX_RECIPIENTS} recipients")]
    TooManyRecipients,
    #[error("the message has no body")]
    NoBody,
    #[error("the body is larger than {MAX_BODY_BYTES} bytes")]
    BodyTooLarge,
}

/// A validated email address with an optional display name.
///
/// Only the common ASCII form `local-part@domain` is accepted: no quoted local
/// parts, no IP-address domains, and internationalized domains only in their
/// `xn--` form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mailbox {
    address: String,
    name: Option<String>,
}

impl Mailbox {
    /// `address` is the bare address; `Name <address>` is not parsed.
    pub fn new(address: impl Into<String>) -> Result<Self, MessageError> {
        let address = address.into();
        if !valid_address(&address) {
            return Err(MessageError::InvalidAddress);
        }
        Ok(Self { address, name: None })
    }

    /// An address shown under `name`. A blank name is the same as none.
    pub fn named(name: impl Into<String>, address: impl Into<String>) -> Result<Self, MessageError> {
        let mailbox = Self::new(address)?;
        let name = name.into();
        if name.len() > MAX_DISPLAY_NAME_BYTES || unsafe_in_header(&name) {
            return Err(MessageError::InvalidDisplayName);
        }
        Ok(Self { name: (!name.trim().is_empty()).then_some(name), ..mailbox })
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

/// A validated message: it can only be made by [`MailMessage::builder`].
#[derive(Clone)]
pub struct MailMessage {
    id: Uuid,
    from: Mailbox,
    reply_to: Option<Mailbox>,
    to: Vec<Mailbox>,
    cc: Vec<Mailbox>,
    bcc: Vec<Mailbox>,
    subject: String,
    text: Option<String>,
    html: Option<String>,
}

impl MailMessage {
    pub fn builder(from: Mailbox) -> MailMessageBuilder {
        MailMessageBuilder {
            message: Self {
                id: Uuid::new_v4(),
                from,
                reply_to: None,
                to: Vec::new(),
                cc: Vec::new(),
                bcc: Vec::new(),
                subject: String::new(),
                text: None,
                html: None,
            },
        }
    }

    /// Identifies this message. The SMTP backend derives the `Message-ID`
    /// header from it, so resending the same value keeps the same header.
    pub fn id(&self) -> Uuid {
        self.id
    }

    pub fn from(&self) -> &Mailbox {
        &self.from
    }

    pub fn reply_to(&self) -> Option<&Mailbox> {
        self.reply_to.as_ref()
    }

    pub fn to(&self) -> &[Mailbox] {
        &self.to
    }

    pub fn cc(&self) -> &[Mailbox] {
        &self.cc
    }

    /// Recipients who get the message without being listed in its headers.
    pub fn bcc(&self) -> &[Mailbox] {
        &self.bcc
    }

    pub fn subject(&self) -> &str {
        &self.subject
    }

    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    pub fn html(&self) -> Option<&str> {
        self.html.as_deref()
    }
}

/// Bodies often carry secrets (sign-in or reset links), so only their sizes
/// are shown.
impl fmt::Debug for MailMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MailMessage")
            .field("id", &self.id)
            .field("from", &self.from)
            .field("reply_to", &self.reply_to)
            .field("to", &self.to)
            .field("cc", &self.cc)
            .field("bcc", &self.bcc)
            .field("subject", &self.subject)
            .field("text_bytes", &self.text.as_ref().map(String::len))
            .field("html_bytes", &self.html.as_ref().map(String::len))
            .finish()
    }
}

/// Builds a [`MailMessage`]; everything is checked by
/// [`MailMessageBuilder::build`].
#[derive(Debug, Clone)]
#[must_use]
pub struct MailMessageBuilder {
    message: MailMessage,
}

impl MailMessageBuilder {
    /// Add a recipient. Call it again for more.
    pub fn to(mut self, mailbox: Mailbox) -> Self {
        self.message.to.push(mailbox);
        self
    }

    /// Add a copy recipient, visible to everyone.
    pub fn cc(mut self, mailbox: Mailbox) -> Self {
        self.message.cc.push(mailbox);
        self
    }

    /// Add a hidden recipient.
    pub fn bcc(mut self, mailbox: Mailbox) -> Self {
        self.message.bcc.push(mailbox);
        self
    }

    /// Where answers go, when not to the sender.
    pub fn reply_to(mut self, mailbox: Mailbox) -> Self {
        self.message.reply_to = Some(mailbox);
        self
    }

    pub fn subject(mut self, subject: impl Into<String>) -> Self {
        self.message.subject = subject.into();
        self
    }

    /// The plain-text body.
    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.message.text = Some(text.into());
        self
    }

    /// The HTML body. It is sent as given: escape untrusted values first. With
    /// a text body too, readers get both as alternatives.
    pub fn html(mut self, html: impl Into<String>) -> Self {
        self.message.html = Some(html.into());
        self
    }

    pub fn build(self) -> Result<MailMessage, MessageError> {
        let message = self.message;
        if message.subject.len() > MAX_SUBJECT_BYTES || unsafe_in_header(&message.subject) {
            return Err(MessageError::InvalidSubject);
        }
        match message.to.len() + message.cc.len() + message.bcc.len() {
            0 => return Err(MessageError::NoRecipient),
            n if n > MAX_RECIPIENTS => return Err(MessageError::TooManyRecipients),
            _ => {}
        }
        let bodies = [message.text.as_deref(), message.html.as_deref()];
        if bodies.iter().all(Option::is_none) {
            return Err(MessageError::NoBody);
        }
        if bodies.iter().flatten().map(|body| body.len()).sum::<usize>() > MAX_BODY_BYTES {
            return Err(MessageError::BodyTooLarge);
        }
        if bodies.iter().flatten().any(|body| body.contains('\0')) {
            return Err(MessageError::InvalidBody);
        }
        Ok(message)
    }
}

/// Anything that could end or break a header line, Unicode separators included,
/// and ready-made RFC 2047 encoded words (`=?utf-8?q?...?=`): mail programs
/// would decode those, bringing back the characters refused here.
fn unsafe_in_header(value: &str) -> bool {
    value.contains(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        || value.split_once("=?").is_some_and(|(_, rest)| rest.contains("?="))
}

fn valid_address(address: &str) -> bool {
    let Some((local, domain)) = address.split_once('@') else { return false };
    address.len() <= 254
        && local.len() <= 64
        && local.split('.').all(|atom| {
            !atom.is_empty()
                && atom.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~".contains(&b))
        })
        && valid_domain(domain)
}

/// An ASCII host name. A name ending in a numeric label is refused: that is an
/// IP address or a misspelt one.
pub(super) fn valid_domain(domain: &str) -> bool {
    domain.len() <= 253
        && domain.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        && !domain.rsplit('.').next().unwrap_or_default().bytes().all(|b| b.is_ascii_digit())
}
