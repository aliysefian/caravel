# Sending email

`caravel_core::mail` has a validated message type, the `Mailer` trait and two backends:

| Backend | Availability | Use |
|---|---|---|
| `MemoryMailer` | always | tests: keeps messages so they can be inspected |
| `SmtpMailer` | cargo feature `smtp` of `caravel-core` (off by default) | delivery over SMTP with TLS |

```toml
[dependencies]
caravel-core = { version = "0.0.1", features = ["smtp"] }
```

The framework itself sends one kind of mail, and only if you ask for it: password reset links
([web.md](web.md#forgotten-passwords)).

## Sending a message

Write application code against `dyn Mailer`, so tests can swap the backend:

```rust
use caravel_core::mail::{MailError, MailMessage, Mailbox, Mailer};

pub async fn send_welcome(mailer: &dyn Mailer, address: &str) -> Result<(), MailError> {
    let message = MailMessage::builder(Mailbox::named("My Blog", "noreply@example.com")?)
        .to(Mailbox::new(address)?)
        .subject("Welcome")
        .text("Thanks for signing up.")
        .html("<p>Thanks for signing up.</p>")
        .build()?;
    mailer.send(&message).await
}
```

`to`, `cc` and `bcc` can be repeated; `bcc` recipients do not appear in the headers. A message needs a recipient and a
text or HTML body. HTML is sent as given, so escape untrusted values yourself.

## SMTP

```rust
use std::sync::Arc;
use std::time::Duration;

use caravel_core::mail::{MailError, Mailer, SmtpConfig, SmtpMailer, SmtpSecurity};

pub fn mailer(host: &str, username: &str, password: &str) -> Result<Arc<dyn Mailer>, MailError> {
    let config = SmtpConfig::new(host, SmtpSecurity::StartTls)
        .credentials(username, password)
        .hello_name("app.example.com")
        .timeout(Duration::from_secs(20));
    Ok(Arc::new(SmtpMailer::new(config)?))
}
```

Build it once at startup: `SmtpMailer::new` refuses unusable settings, but does not connect.

| `SmtpSecurity` | Default port | Behaviour |
|---|---|---|
| `ImplicitTls` | 465 | TLS from the first byte |
| `StartTls` | 587 | STARTTLS is required; without it, sending fails before the login or the message is sent |
| `PlaintextLoopback` | 25 | no encryption; only `localhost` (taken as 127.0.0.1) or a loopback address |

* TLS always verifies the certificate and the host name against the system's trusted certificates. For a private
  certificate authority, add it with `root_certificate_pem`. Verification cannot be turned off.
* `timeout` limits the whole delivery (default 30 seconds, at most 300).
* `Debug` output and errors never contain the username or the password. If your application also depends on `lettre`, do
  not enable its `tracing` feature: at debug level it logs the whole SMTP dialogue, including the login.
* Each message uses its own connection. If the server refuses one recipient, nobody gets the message.

## Limits

| Limit | Value |
|---|---|
| Recipients per message (`to` + `cc` + `bcc`) | 100 |
| Text and HTML body together | 1 MiB |
| Subject | 998 bytes |
| Display name | 256 bytes |

Subjects and display names with line breaks, other control characters or ready-made encoded words (`=?utf-8?q?...?=`)
are refused, so untrusted text cannot add headers. Addresses must be plain ASCII `local-part@domain`; write
internationalized domains in their `xn--` form. There are no attachments, custom headers or DKIM signing (let the relay sign).

These limits apply to one message. If visitors can trigger email, also rate-limit that endpoint.

## Errors

| `MailError` | Meaning |
|---|---|
| `Message` | the message or an address is invalid; nothing was sent |
| `Config` | the SMTP settings are unusable or unsafe |
| `Rejected { code }` | the server refused; 4xx is temporary, 5xx is permanent |
| `Timeout` | the outcome is unknown, so a retry can deliver the message twice |
| `Transport` | connection, TLS or protocol failure |

Log the error and give clients a generic answer such as `ApiError::Internal`: the text can name internal hosts. The enum
is `#[non_exhaustive]`, so keep a catch-all arm.

An SMTP delivery can take seconds. Prefer sending from a [background job](production.md) over a request handler.

## Testing

```rust
use std::sync::Arc;

use caravel_core::mail::{Mailer, MemoryMailer};

#[tokio::test]
async fn welcome_email_is_sent() {
    let outbox = MemoryMailer::new();
    let mailer: Arc<dyn Mailer> = Arc::new(outbox.clone());

    send_welcome(mailer.as_ref(), "reader@example.com").await.unwrap();

    let messages = outbox.messages();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].to()[0].address(), "reader@example.com");
    assert_eq!(messages[0].subject(), "Welcome");
}
```

Clones of a `MemoryMailer` share one outbox; `take()` empties it.
