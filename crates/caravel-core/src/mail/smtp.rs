use std::fmt;
use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use async_trait::async_trait;
use lettre::message::{Mailbox as LettreMailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::transport::smtp::client::{AsyncSmtpConnection, Certificate, TlsParameters};
use lettre::transport::smtp::extension::ClientId;
use lettre::{Address, Message};

use super::message::valid_domain;
use super::{MailError, MailMessage, Mailbox, Mailer, MessageError};

/// Time allowed for one whole delivery, unless configured otherwise.
pub const DEFAULT_SMTP_TIMEOUT: Duration = Duration::from_secs(30);

/// Longest configurable delivery time.
pub const MAX_SMTP_TIMEOUT: Duration = Duration::from_secs(300);

/// How long to wait for the goodbye of a server that already took the message.
const QUIT_TIMEOUT: Duration = Duration::from_secs(2);

/// How the connection is protected. TLS always verifies the certificate and
/// the host name, and there is no fallback from TLS to plaintext.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SmtpSecurity {
    /// TLS from the first byte (port 465).
    ImplicitTls,
    /// Plaintext greeting upgraded with STARTTLS (port 587). Nothing else is
    /// sent if the server does not offer it.
    StartTls,
    /// No encryption (port 25), for a relay on this machine: the host must be
    /// `localhost` (taken as 127.0.0.1) or a loopback address.
    PlaintextLoopback,
}

impl SmtpSecurity {
    fn default_port(self) -> u16 {
        match self {
            Self::ImplicitTls => 465,
            Self::StartTls => 587,
            Self::PlaintextLoopback => 25,
        }
    }
}

/// Settings of an [`SmtpMailer`], checked by [`SmtpMailer::new`].
#[derive(Clone)]
#[must_use]
pub struct SmtpConfig {
    host: String,
    port: u16,
    security: SmtpSecurity,
    credentials: Option<(String, String)>,
    timeout: Duration,
    hello_name: Option<String>,
    root_certificates: Vec<Vec<u8>>,
}

impl SmtpConfig {
    /// `host` is a host name or an IP address, on the usual port for `security`.
    pub fn new(host: impl Into<String>, security: SmtpSecurity) -> Self {
        Self {
            host: host.into(),
            port: security.default_port(),
            security,
            credentials: None,
            timeout: DEFAULT_SMTP_TIMEOUT,
            hello_name: None,
            root_certificates: Vec::new(),
        }
    }

    pub fn port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    /// Log in (AUTH PLAIN or LOGIN) before sending. If the server offers
    /// neither, sending fails.
    pub fn credentials(mut self, username: impl Into<String>, password: impl Into<String>) -> Self {
        self.credentials = Some((username.into(), password.into()));
        self
    }

    /// Limit for one whole delivery, from connecting to the final answer. More
    /// than zero, at most [`MAX_SMTP_TIMEOUT`].
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The name this client introduces itself with (EHLO), ideally the
    /// machine's public host name. Default: the address literal `[127.0.0.1]`.
    pub fn hello_name(mut self, name: impl Into<String>) -> Self {
        self.hello_name = Some(name.into());
        self
    }

    /// Trust a private certificate authority (PEM) besides the system's.
    pub fn root_certificate_pem(mut self, pem: impl Into<Vec<u8>>) -> Self {
        self.root_certificates.push(pem.into());
        self
    }
}

impl fmt::Debug for SmtpConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SmtpConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("security", &self.security)
            .field("credentials", &self.credentials.as_ref().map(|_| "<redacted>"))
            .field("timeout", &self.timeout)
            .field("hello_name", &self.hello_name)
            .field("root_certificates", &self.root_certificates.len())
            .finish()
    }
}

/// Delivers over SMTP, one connection per message. A message goes to all of
/// its recipients or, if the server refuses one of them, to none.
#[derive(Clone)]
pub struct SmtpMailer {
    config: SmtpConfig,
    /// `None` only for [`SmtpSecurity::PlaintextLoopback`].
    tls: Option<TlsParameters>,
    credentials: Option<Credentials>,
    hello_name: ClientId,
}

impl fmt::Debug for SmtpMailer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SmtpMailer").field("config", &self.config).finish_non_exhaustive()
    }
}

impl SmtpMailer {
    /// Checks the settings and loads the system's trusted certificates. Does
    /// not connect.
    pub fn new(mut config: SmtpConfig) -> Result<Self, MailError> {
        let ip = config.host.parse::<IpAddr>().ok();
        if ip.is_none() && !valid_domain(&config.host) {
            return Err(invalid_config("the SMTP host is not a host name or an IP address"));
        }
        if config.port == 0 {
            return Err(invalid_config("the SMTP port must not be 0"));
        }
        if config.timeout.is_zero() || config.timeout > MAX_SMTP_TIMEOUT {
            return Err(invalid_config("the SMTP timeout must be more than 0 and at most 300 seconds"));
        }
        let credentials = match &config.credentials {
            // NUL separates the fields of AUTH PLAIN.
            Some((user, password)) if user.is_empty() || user.contains('\0') || password.contains('\0') => {
                return Err(invalid_config("the SMTP credentials are empty or contain a NUL character"));
            }
            Some((user, password)) => Some(Credentials::new(user.clone(), password.clone())),
            None => None,
        };
        let hello_name = match &config.hello_name {
            Some(name) if valid_domain(name) => ClientId::Domain(name.clone()),
            Some(_) => return Err(invalid_config("the SMTP hello name is not a host name")),
            None => ClientId::Ipv4(Ipv4Addr::LOCALHOST),
        };
        let tls = match config.security {
            SmtpSecurity::PlaintextLoopback => {
                if config.host.eq_ignore_ascii_case("localhost") {
                    // Not left to the resolver, which could point it elsewhere.
                    config.host = Ipv4Addr::LOCALHOST.to_string();
                } else if !ip.is_some_and(|ip| ip.is_loopback()) {
                    return Err(invalid_config("SMTP without TLS is only allowed to a loopback host"));
                }
                None
            }
            SmtpSecurity::ImplicitTls | SmtpSecurity::StartTls => Some(tls_parameters(&config)?),
        };
        Ok(Self { config, tls, credentials, hello_name })
    }

    /// Everything up to the server's answer to the message content.
    async fn deliver(&self, message: &Message) -> Result<AsyncSmtpConnection, MailError> {
        let implicit_tls = match self.config.security {
            SmtpSecurity::ImplicitTls => self.tls.clone(),
            SmtpSecurity::StartTls | SmtpSecurity::PlaintextLoopback => None,
        };
        let mut connection = AsyncSmtpConnection::connect_tokio1(
            (self.config.host.as_str(), self.config.port),
            Some(self.config.timeout),
            &self.hello_name,
            implicit_tls,
            None,
        )
        .await
        .map_err(delivery_error)?;
        if let Some(tls) = &self.tls {
            if !connection.is_encrypted() {
                connection.starttls(tls.clone(), &self.hello_name).await.map_err(delivery_error)?;
            }
            if !connection.is_encrypted() {
                return Err(MailError::Transport("the connection is not encrypted".into()));
            }
        }
        if let Some(credentials) = &self.credentials {
            connection
                .auth(&[Mechanism::Plain, Mechanism::Login], credentials)
                .await
                .map_err(delivery_error)?;
        }
        connection.send(message.envelope(), &message.formatted()).await.map_err(delivery_error)?;
        Ok(connection)
    }
}

#[async_trait]
impl Mailer for SmtpMailer {
    async fn send(&self, message: &MailMessage) -> Result<(), MailError> {
        let message = encode(message)?;
        let mut connection = tokio::time::timeout(self.config.timeout, self.deliver(&message))
            .await
            .map_err(|_| MailError::Timeout)??;
        // The message is accepted: a server that is slow to say goodbye must
        // not turn that into an error, which would invite a second delivery.
        let _ = tokio::time::timeout(QUIT_TIMEOUT, connection.abort()).await;
        Ok(())
    }
}

fn invalid_config(message: &str) -> MailError {
    MailError::Config(message.to_owned())
}

fn tls_parameters(config: &SmtpConfig) -> Result<TlsParameters, MailError> {
    let mut builder = TlsParameters::builder(config.host.clone());
    for pem in &config.root_certificates {
        let certificate =
            Certificate::from_pem(pem).map_err(|_| invalid_config("a root certificate is not valid PEM"))?;
        builder = builder.add_root_certificate(certificate);
    }
    builder.build().map_err(|_| invalid_config("the TLS settings or a root certificate are not usable"))
}

/// Server replies are reduced to their status code: a server may echo what it
/// was sent, credentials included.
fn delivery_error(error: lettre::transport::smtp::Error) -> MailError {
    if let Some(code) = error.status() {
        MailError::Rejected { code: code.into() }
    } else if error.is_timeout() {
        MailError::Timeout
    } else if error.is_response() {
        MailError::Transport("unexpected reply from the mail server".into())
    } else {
        MailError::Transport(error.to_string())
    }
}

fn encode(message: &MailMessage) -> Result<Message, MailError> {
    let from = message.from();
    let domain = from.address().rsplit('@').next().unwrap_or_default();
    let mut builder = Message::builder()
        .message_id(Some(format!("<{}@{domain}>", message.id())))
        .from(mailbox(from)?)
        .subject(message.subject());
    if let Some(reply_to) = message.reply_to() {
        builder = builder.reply_to(mailbox(reply_to)?);
    }
    for to in message.to() {
        builder = builder.to(mailbox(to)?);
    }
    for cc in message.cc() {
        builder = builder.cc(mailbox(cc)?);
    }
    // Used for the envelope only: lettre leaves the header out.
    for bcc in message.bcc() {
        builder = builder.bcc(mailbox(bcc)?);
    }
    match (message.text(), message.html()) {
        (Some(text), Some(html)) => {
            builder.multipart(MultiPart::alternative_plain_html(text.to_owned(), html.to_owned()))
        }
        (None, Some(html)) => builder.singlepart(SinglePart::html(html.to_owned())),
        (text, None) => builder.singlepart(SinglePart::plain(text.unwrap_or_default().to_owned())),
    }
    .map_err(|_| MailError::Transport("the message could not be encoded".into()))
}

fn mailbox(mailbox: &Mailbox) -> Result<LettreMailbox, MessageError> {
    let address: Address = mailbox.address().parse().map_err(|_| MessageError::InvalidAddress)?;
    Ok(LettreMailbox::new(mailbox.name().map(str::to_owned), address))
}
