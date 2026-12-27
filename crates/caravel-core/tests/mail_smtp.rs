//! The SMTP backend against a small in-process server on loopback.
//!
//! This file is not gated on the `smtp` feature on purpose: the crate's
//! dev-dependencies turn it on, and if that ever stops working this must fail
//! to compile instead of silently testing nothing.
//!
//! `tls/` holds a certificate for `localhost` signed by a throw-away CA whose
//! key was discarded. Both are for these tests only.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use caravel_core::mail::{
    MAX_SMTP_TIMEOUT, MailError, MailMessage, Mailbox, Mailer, SmtpConfig, SmtpMailer, SmtpSecurity,
};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};

const CA: &[u8] = include_bytes!("tls/ca.pem");
const CERTIFICATE: &[u8] = include_bytes!("tls/server.pem");
const KEY: &[u8] = include_bytes!("tls/server.key");

const USER: &str = "mail-user";
const PASSWORD: &str = "hunter2-secret";
/// base64 of `\0mail-user\0hunter2-secret`.
const PLAIN_LOGIN: &str = "AG1haWwtdXNlcgBodW50ZXIyLXNlY3JldA==";

/// How the fake server behaves. The default accepts everything in plaintext.
#[derive(Clone, Copy, Default)]
struct Script {
    implicit_tls: bool,
    offer_starttls: bool,
    offer_auth: bool,
    /// Send this right behind the reply to STARTTLS, still in plaintext.
    inject_after_starttls: &'static str,
    /// Answer commands starting with `.0` with `.1`.
    refuse: Option<(&'static str, &'static str)>,
    /// Go silent at the first command starting with this; "greeting" and
    /// "content" stand for those two moments.
    hang_at: Option<&'static str>,
}

struct Server {
    port: u16,
    /// Every line received, and `<TLS>` where a handshake completed.
    lines: Arc<Mutex<Vec<String>>>,
}

impl Server {
    async fn start(script: Script) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let lines = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&lines);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                // An error here is the client hanging up, which some tests want.
                let _ = serve(stream, script, &log).await;
            }
        });
        Self { port, lines }
    }

    fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }

    fn config(&self, host: &str, security: SmtpSecurity) -> SmtpConfig {
        SmtpConfig::new(host, security).port(self.port).timeout(Duration::from_secs(10))
    }

    fn plaintext(&self) -> SmtpConfig {
        self.config("127.0.0.1", SmtpSecurity::PlaintextLoopback)
    }

    /// The TLS name is `localhost`, the one in the certificate.
    fn tls(&self, security: SmtpSecurity) -> SmtpConfig {
        self.config("localhost", security).root_certificate_pem(CA)
    }
}

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

async fn accept_tls(stream: impl Io + 'static, log: &Mutex<Vec<String>>) -> std::io::Result<Box<dyn Io>> {
    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from_pem_slice(CERTIFICATE).unwrap()],
            PrivateKeyDer::from_pem_slice(KEY).unwrap(),
        )
        .unwrap();
    let stream = TlsAcceptor::from(Arc::new(config)).accept(stream).await?;
    log.lock().unwrap().push("<TLS>".into());
    Ok(Box::new(stream))
}

async fn serve(stream: impl Io + 'static, script: Script, log: &Mutex<Vec<String>>) -> std::io::Result<()> {
    let mut encrypted = script.implicit_tls;
    let stream = if encrypted { accept_tls(stream, log).await? } else { Box::new(stream) };
    let mut stream = BufReader::new(stream);
    if script.hang_at == Some("greeting") {
        std::future::pending::<()>().await;
    }
    stream.write_all(b"220 fake ESMTP\r\n").await?;
    stream.flush().await?;
    let mut in_content = false;
    loop {
        let mut line = String::new();
        if stream.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let line = line.strip_suffix("\r\n").unwrap_or(&line).to_owned();
        log.lock().unwrap().push(line.clone());
        let hang = |moment: &str| script.hang_at == Some(moment);
        if in_content {
            if line != "." {
                continue;
            }
            in_content = false;
            if hang("content") {
                std::future::pending::<()>().await;
            }
            stream.write_all(b"250 queued\r\n").await?;
            stream.flush().await?;
            continue;
        }
        if script.hang_at.is_some_and(|command| line.starts_with(command)) {
            std::future::pending::<()>().await;
        }
        let command = line.split(' ').next().unwrap_or_default();
        let reply = match script.refuse {
            Some((prefix, reply)) if line.starts_with(prefix) => reply.to_owned(),
            _ => match command {
                "EHLO" => {
                    let starttls = if script.offer_starttls && !encrypted { "250-STARTTLS\r\n" } else { "" };
                    let auth = if script.offer_auth { "250-AUTH PLAIN LOGIN\r\n" } else { "" };
                    format!("250-fake\r\n{starttls}{auth}250 8BITMIME")
                }
                "AUTH" => "235 welcome".into(),
                "DATA" => {
                    in_content = true;
                    "354 go ahead".into()
                }
                "STARTTLS" => format!("220 go ahead\r\n{}", script.inject_after_starttls).trim_end().into(),
                "QUIT" => "221 bye".into(),
                "MAIL" | "RCPT" => "250 ok".into(),
                _ => "500 what?".into(),
            },
        };
        stream.write_all(format!("{reply}\r\n").as_bytes()).await?;
        stream.flush().await?;
        if command == "STARTTLS" {
            stream = BufReader::new(accept_tls(stream.into_inner(), log).await?);
            encrypted = true;
        } else if command == "QUIT" {
            return Ok(());
        }
    }
}

fn mailbox(address: &str) -> Mailbox {
    Mailbox::new(address).unwrap()
}

fn message() -> MailMessage {
    MailMessage::builder(mailbox("noreply@example.com"))
        .to(mailbox("reader@example.com"))
        .subject("Hello")
        .text("CONTENT")
        .build()
        .unwrap()
}

async fn send(config: SmtpConfig, message: &MailMessage) -> Result<(), MailError> {
    SmtpMailer::new(config).unwrap().send(message).await
}

/// The lines between DATA and the final dot.
fn content(lines: &[String]) -> &[String] {
    let start = lines.iter().position(|line| line == "DATA").expect("DATA was sent") + 1;
    let end = lines.iter().position(|line| line == ".").expect("the content was ended");
    &lines[start..end]
}

fn assert_nothing_sensitive(lines: &[String]) {
    for line in lines {
        for command in ["AUTH", "MAIL", "RCPT", "DATA"] {
            assert!(!line.starts_with(command), "{lines:?}");
        }
        assert!(!line.contains("CONTENT") && !line.contains(PLAIN_LOGIN), "{lines:?}");
    }
}

#[tokio::test]
async fn plaintext_loopback_dialogue() {
    let server = Server::start(Script::default()).await;
    let mailer: Arc<dyn Mailer> =
        Arc::new(SmtpMailer::new(server.plaintext().hello_name("app.example.com")).unwrap());
    let message = MailMessage::builder(Mailbox::named("The Blog", "noreply@example.com").unwrap())
        .to(mailbox("one@example.com"))
        .cc(mailbox("two@example.com"))
        .bcc(mailbox("hidden@example.com"))
        .reply_to(mailbox("editor@example.com"))
        .subject("سلام")
        .text("plain part")
        .html("<p>html part</p>")
        .build()
        .unwrap();
    mailer.send(&message).await.unwrap();

    let lines = server.lines();
    let data = lines.iter().position(|line| line == "DATA").unwrap();
    assert_eq!(
        lines[..data],
        [
            "EHLO app.example.com",
            "MAIL FROM:<noreply@example.com>",
            "RCPT TO:<one@example.com>",
            "RCPT TO:<two@example.com>",
            "RCPT TO:<hidden@example.com>",
        ]
    );
    assert_eq!(lines.last().unwrap(), "QUIT");
    let content = content(&lines).join("\n");
    assert!(content.contains(&format!("Message-ID: <{}@example.com>", message.id())), "{content}");
    for expected in
        ["noreply@example.com", "To: one@example.com", "Cc: two@example.com", "editor@example.com"]
    {
        assert!(content.contains(expected), "{expected}: {content}");
    }
    assert!(content.contains("multipart/alternative"), "{content}");
    assert!(content.contains("plain part") && content.contains("<p>html part</p>"), "{content}");
    assert!(!content.contains("hidden@example.com") && !content.contains("Bcc"), "{content}");
    assert!(content.contains("Subject: =?utf-8?"), "{content}");
}

#[tokio::test]
async fn hostile_text_cannot_leave_its_place() {
    let server = Server::start(Script::default()).await;
    let body = "a\r\n.\r\nMAIL FROM:<evil@example.com>\nb\n.\nQUIT\rc\r.\rRSET\r\n..end";
    let message = MailMessage::builder(
        Mailbox::named("Bank\" <boss@bank.example>, \"x", "noreply@example.com").unwrap(),
    )
    .to(mailbox("reader@example.com"))
    .subject("Bcc: evil@example.com")
    .text(body)
    .build()
    .unwrap();
    send(server.plaintext(), &message).await.unwrap();

    let lines = server.lines();
    // One envelope, one end of content, and only the real recipient.
    assert_eq!(lines.iter().filter(|line| *line == ".").count(), 1, "{lines:?}");
    assert_eq!(lines.iter().filter(|line| line.starts_with("RCPT")).count(), 1, "{lines:?}");
    let content = content(&lines);
    // A lone CR or LF could end the content for a lenient server further on.
    assert!(content.iter().all(|line| !line.contains(['\r', '\n'])), "{content:?}");
    let blank = content.iter().position(String::is_empty).unwrap();
    let (headers, received) = (&content[..blank], &content[blank + 1..]);
    let unstuffed: Vec<_> = received.iter().map(|line| line.strip_prefix('.').unwrap_or(line)).collect();
    assert_eq!(
        unstuffed.join("\n").trim_end(),
        "a\n.\nMAIL FROM:<evil@example.com>\nb\n.\nQUIT=0Dc=0D.=0DRSET\n..end"
    );
    assert!(!headers.iter().any(|line| line.to_lowercase().starts_with("bcc")), "{headers:?}");
    let from = headers.iter().find(|line| line.starts_with("From:")).unwrap();
    assert!(from.matches('<').count() == 1 && from.ends_with(" <noreply@example.com>"), "{from}");
}

#[tokio::test]
async fn implicit_tls_with_login() {
    let server = Server::start(Script { implicit_tls: true, offer_auth: true, ..Default::default() }).await;
    send(server.tls(SmtpSecurity::ImplicitTls).credentials(USER, PASSWORD), &message()).await.unwrap();
    let lines = server.lines();
    assert_eq!(lines[0], "<TLS>");
    assert_eq!(lines[2], format!("AUTH PLAIN {PLAIN_LOGIN}"));
    assert!(content(&lines).contains(&"CONTENT".to_owned()));
}

#[tokio::test]
async fn starttls_encrypts_before_login_and_content() {
    let server = Server::start(Script { offer_starttls: true, offer_auth: true, ..Default::default() }).await;
    send(server.tls(SmtpSecurity::StartTls).credentials(USER, PASSWORD), &message()).await.unwrap();
    let lines = server.lines();
    let tls = lines.iter().position(|line| line == "<TLS>").unwrap();
    assert_eq!(lines[..tls], ["EHLO [127.0.0.1]", "STARTTLS"]);
    assert_eq!(lines[tls + 2], format!("AUTH PLAIN {PLAIN_LOGIN}"));
    assert!(content(&lines).contains(&"CONTENT".to_owned()));
}

#[tokio::test]
async fn missing_starttls_fails_before_anything_sensitive_is_sent() {
    let server = Server::start(Script { offer_auth: true, ..Default::default() }).await;
    let config = server.tls(SmtpSecurity::StartTls).credentials(USER, PASSWORD);
    let error = send(config, &message()).await.unwrap_err();
    assert!(matches!(error, MailError::Transport(_)), "{error:?}");
    assert!(error.to_string().contains("STARTTLS"), "{error}");
    assert_nothing_sensitive(&server.lines());
}

#[tokio::test]
async fn refused_or_tampered_starttls_fails_before_anything_sensitive_is_sent() {
    for script in [
        Script { refuse: Some(("STARTTLS", "454 not now")), ..Default::default() },
        Script { inject_after_starttls: "250-evil\r\n250 AUTH PLAIN", ..Default::default() },
    ] {
        let server = Server::start(Script { offer_starttls: true, offer_auth: true, ..script }).await;
        let config = server.tls(SmtpSecurity::StartTls).credentials(USER, PASSWORD);
        send(config, &message()).await.unwrap_err();
        assert_nothing_sensitive(&server.lines());
    }
}

#[tokio::test]
async fn certificates_are_verified() {
    for security in [SmtpSecurity::ImplicitTls, SmtpSecurity::StartTls] {
        let script = Script {
            implicit_tls: security == SmtpSecurity::ImplicitTls,
            offer_starttls: true,
            offer_auth: true,
            ..Default::default()
        };
        let server = Server::start(script).await;
        for config in [
            // An authority this machine does not trust.
            server.config("localhost", security),
            // The right authority, but the certificate is for another name.
            server.config("127.0.0.1", security).root_certificate_pem(CA),
        ] {
            let error = send(config.credentials(USER, PASSWORD), &message()).await.unwrap_err();
            assert!(matches!(error, MailError::Transport(_)), "{error:?}");
            assert!(error.to_string().contains("certificate"), "{error}");
        }
        assert_nothing_sensitive(&server.lines());
    }
}

#[tokio::test]
async fn rejections_carry_the_status_and_nothing_else() {
    // This server repeats the login it was sent, as some do.
    let refuse_login = Script {
        offer_auth: true,
        refuse: Some(("AUTH", "535 bad login AG1haWwtdXNlcgBodW50ZXIyLXNlY3JldA== hunter2-secret")),
        ..Default::default()
    };
    let refuse_second = Script { refuse: Some(("RCPT TO:<two@", "550 no such user")), ..Default::default() };
    let busy = Script { refuse: Some(("MAIL", "451 try later")), ..Default::default() };
    let two_recipients = MailMessage::builder(mailbox("noreply@example.com"))
        .to(mailbox("one@example.com"))
        .to(mailbox("two@example.com"))
        .text("CONTENT")
        .build()
        .unwrap();
    for (script, login, status) in
        [(refuse_login, true, 535), (refuse_second, false, 550), (busy, false, 451)]
    {
        let server = Server::start(script).await;
        let config = server.plaintext();
        let config = if login { config.credentials(USER, PASSWORD) } else { config };
        let error = send(config, &two_recipients).await.unwrap_err();
        assert!(matches!(error, MailError::Rejected { code } if code == status), "{error:?}");
        for text in [format!("{error}"), format!("{error:?}")] {
            for secret in [USER, PASSWORD, PLAIN_LOGIN, "bad login", "no such user"] {
                assert!(!text.contains(secret), "{text}");
            }
        }
        // One refused recipient stops the message for all of them.
        let lines = server.lines();
        assert!(!lines.iter().any(|line| line == "DATA" || line.contains("CONTENT")), "{lines:?}");
    }
}

#[tokio::test]
async fn a_login_the_server_does_not_offer_is_an_error() {
    let server = Server::start(Script::default()).await;
    let error = send(server.plaintext().credentials(USER, PASSWORD), &message()).await.unwrap_err();
    assert!(matches!(error, MailError::Transport(_)), "{error:?}");
    assert_nothing_sensitive(&server.lines());
}

#[tokio::test]
async fn a_hanging_server_times_out() {
    for moment in ["greeting", "EHLO", "RCPT", "content"] {
        let server = Server::start(Script { hang_at: Some(moment), ..Default::default() }).await;
        let started = Instant::now();
        let config = server.plaintext().timeout(Duration::from_millis(300));
        let error = send(config, &message()).await.unwrap_err();
        assert!(matches!(error, MailError::Timeout), "{moment}: {error:?}");
        assert!(started.elapsed() < Duration::from_secs(5), "{moment}: {:?}", started.elapsed());
    }
}

#[tokio::test]
async fn an_accepted_message_is_a_success_even_if_the_goodbye_hangs() {
    let server = Server::start(Script { hang_at: Some("QUIT"), ..Default::default() }).await;
    send(server.plaintext(), &message()).await.unwrap();
}

#[tokio::test]
async fn an_unreachable_server_is_a_transport_error() {
    let port = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
    let config = SmtpConfig::new("127.0.0.1", SmtpSecurity::PlaintextLoopback).port(port);
    let error = send(config, &message()).await.unwrap_err();
    assert!(matches!(error, MailError::Transport(_)), "{error:?}");
}

#[test]
fn plaintext_is_only_for_loopback() {
    let new = |host: &str| SmtpMailer::new(SmtpConfig::new(host, SmtpSecurity::PlaintextLoopback));
    for host in ["localhost", "LOCALHOST", "127.0.0.1", "127.8.9.10", "::1"] {
        assert!(new(host).is_ok(), "{host}");
    }
    for host in [
        "mail.example.com",
        "localhost.example.com",
        "localhost.",
        "127.0.0.1.example.com",
        "0.0.0.0",
        "::",
        "10.0.0.1",
        "192.168.1.1",
        "::ffff:10.0.0.1",
        "2001:db8::1",
        "127.1",
        "",
    ] {
        assert!(matches!(new(host), Err(MailError::Config(_))), "{host}");
    }
}

#[test]
fn unusable_settings_are_refused() {
    let config = || SmtpConfig::new("mail.example.com", SmtpSecurity::StartTls);
    assert!(SmtpMailer::new(config().timeout(MAX_SMTP_TIMEOUT)).is_ok());
    for bad in [
        SmtpConfig::new("mail.example.com\r\nQUIT", SmtpSecurity::StartTls),
        SmtpConfig::new("user@mail.example.com", SmtpSecurity::ImplicitTls),
        config().port(0),
        config().timeout(Duration::ZERO),
        config().timeout(MAX_SMTP_TIMEOUT + Duration::from_millis(1)),
        config().hello_name("app\r\nMAIL FROM:<evil@example.com>"),
        config().hello_name(""),
        config().credentials("", PASSWORD),
        config().credentials("a\0b", PASSWORD),
        config().credentials(USER, "a\0b"),
        config().root_certificate_pem("not a certificate"),
    ] {
        let error = SmtpMailer::new(bad.clone()).expect_err(&format!("{bad:?}"));
        assert!(matches!(error, MailError::Config(_)), "{error:?}");
        assert!(!format!("{error} {error:?}").contains(PASSWORD), "{error:?}");
    }
}

#[test]
fn debug_output_hides_the_login() {
    let config = SmtpConfig::new("mail.example.com", SmtpSecurity::StartTls).credentials(USER, PASSWORD);
    let mailer = SmtpMailer::new(config.clone()).unwrap();
    for text in [format!("{config:?}"), format!("{mailer:?}"), format!("{mailer:#?}")] {
        assert!(!text.contains(USER) && !text.contains(PASSWORD), "{text}");
        assert!(text.contains("mail.example.com") && text.contains("<redacted>"), "{text}");
    }
}
