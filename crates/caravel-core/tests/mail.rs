//! Message validation against hostile input, and the in-memory backend.

use std::sync::Arc;

use caravel_core::mail::{
    MAX_BODY_BYTES, MAX_DISPLAY_NAME_BYTES, MAX_RECIPIENTS, MAX_SUBJECT_BYTES, MailMessage,
    MailMessageBuilder, Mailbox, Mailer, MemoryMailer, MessageError,
};

fn mailbox(address: &str) -> Mailbox {
    Mailbox::new(address).unwrap()
}

fn draft() -> MailMessageBuilder {
    MailMessage::builder(mailbox("noreply@example.com"))
        .to(mailbox("reader@example.com"))
        .subject("Hello")
        .text("Body")
}

/// Line breaks (ASCII and Unicode), NUL and other control characters.
const HEADER_BREAKERS: [&str; 9] =
    ["\r\nBcc: evil@example.com", "\r", "\n", "\0", "\t", "\u{b}", "\u{7f}", "\u{85}", "\u{2028}"];

#[test]
fn header_injection_is_refused() {
    for breaker in HEADER_BREAKERS {
        for value in [format!("a{breaker}b"), format!("{breaker}b"), format!("a{breaker}")] {
            assert_eq!(
                draft().subject(&value).build().unwrap_err(),
                MessageError::InvalidSubject,
                "{value:?}"
            );
            assert_eq!(
                Mailbox::named(&value, "a@example.com").unwrap_err(),
                MessageError::InvalidDisplayName,
                "{value:?}"
            );
        }
        for address in [
            format!("a@example.com{breaker}"),
            format!("{breaker}a@example.com"),
            format!("a{breaker}b@example.com"),
            format!("a@exa{breaker}mple.com"),
        ] {
            assert_eq!(Mailbox::new(&address).unwrap_err(), MessageError::InvalidAddress, "{address:?}");
        }
    }
}

#[test]
fn encoded_words_cannot_smuggle_control_characters() {
    let smuggled = "Hi =?utf-8?q?=0D=0ABcc:_evil@example.com?=";
    assert_eq!(draft().subject(smuggled).build().unwrap_err(), MessageError::InvalidSubject);
    assert_eq!(Mailbox::named(smuggled, "a@example.com").unwrap_err(), MessageError::InvalidDisplayName);
    assert!(draft().subject("Is a=?b").build().is_ok());
}

#[test]
fn malformed_addresses_are_refused() {
    let long_local = format!("{}@example.com", "a".repeat(65));
    let long_label = format!("a@{}.com", "b".repeat(64));
    let long_domain = format!("a@{}com", "b.".repeat(130));
    for address in [
        "",
        "@",
        "a",
        "a@",
        "@example.com",
        "a@b@example.com",
        "a b@example.com",
        " a@example.com",
        "a@example.com ",
        "a@example.com,b@example.com",
        "a@example.com>",
        "<a@example.com>",
        "Name <a@example.com>",
        "a@example.com> SIZE=1",
        ".a@example.com",
        "a.@example.com",
        "a..b@example.com",
        "\"a b\"@example.com",
        "a@example..com",
        "a@.example.com",
        "a@example.com.",
        "a@-example.com",
        "a@example-.com",
        "a@exa_mple.com",
        "a@127.0.0.1",
        "a@127.1",
        "a@[127.0.0.1]",
        "usér@example.com",
        "a@exämple.com",
        &long_local,
        &long_label,
        &long_domain,
    ] {
        assert_eq!(Mailbox::new(address).unwrap_err(), MessageError::InvalidAddress, "{address:?}");
    }
    for address in
        ["a@example.com", "first.last+tag@mail.example.co.uk", "o'hara@xn--exmple-cua.com", "root@localhost"]
    {
        assert_eq!(mailbox(address).address(), address);
    }
}

#[test]
fn sizes_and_counts_are_bounded() {
    let name = "n".repeat(MAX_DISPLAY_NAME_BYTES);
    assert!(Mailbox::named(&name, "a@example.com").is_ok());
    assert_eq!(Mailbox::named(name + "n", "a@example.com").unwrap_err(), MessageError::InvalidDisplayName);

    let subject = "s".repeat(MAX_SUBJECT_BYTES);
    assert!(draft().subject(&subject).build().is_ok());
    assert_eq!(draft().subject(subject + "s").build().unwrap_err(), MessageError::InvalidSubject);

    // The limit covers to, cc and bcc together. `draft` already has one.
    let mut full = draft();
    for i in 1..MAX_RECIPIENTS {
        let recipient = mailbox(&format!("user{i}@example.com"));
        full = match i % 3 {
            0 => full.to(recipient),
            1 => full.cc(recipient),
            _ => full.bcc(recipient),
        };
    }
    assert!(full.clone().build().is_ok());
    let extra = mailbox("extra@example.com");
    for over in [full.clone().to(extra.clone()), full.clone().cc(extra.clone()), full.bcc(extra)] {
        assert_eq!(over.build().unwrap_err(), MessageError::TooManyRecipients);
    }

    // So does the body limit, for text and HTML.
    let half = "x".repeat(MAX_BODY_BYTES / 2);
    assert!(draft().text(&half).html(&half).build().is_ok());
    assert_eq!(draft().text(&half).html(half + "x").build().unwrap_err(), MessageError::BodyTooLarge);
    assert_eq!(draft().text("x".repeat(MAX_BODY_BYTES + 1)).build().unwrap_err(), MessageError::BodyTooLarge);
}

#[test]
fn incomplete_messages_and_nul_bodies_are_refused() {
    let from = mailbox("noreply@example.com");
    assert_eq!(MailMessage::builder(from.clone()).text("x").build().unwrap_err(), MessageError::NoRecipient);
    assert_eq!(MailMessage::builder(from.clone()).to(from).build().unwrap_err(), MessageError::NoBody);
    assert_eq!(draft().text("a\0b").build().unwrap_err(), MessageError::InvalidBody);
    assert_eq!(draft().html("a\0b").build().unwrap_err(), MessageError::InvalidBody);
}

#[test]
fn debug_output_leaves_the_body_out() {
    let builder = draft().text("https://example.com/reset/SECRET").html("<b>SECRET</b>");
    assert!(!format!("{builder:?}").contains("SECRET"));
    let message = builder.build().unwrap();
    let debug = format!("{message:?}");
    assert!(!debug.contains("SECRET") && debug.contains("reader@example.com"), "{debug}");
}

#[tokio::test]
async fn memory_mailer_captures_messages_behind_a_trait_object() {
    let outbox = MemoryMailer::new();
    let mailer: Arc<dyn Mailer> = Arc::new(outbox.clone());
    let first = draft()
        .to(Mailbox::named("Second Reader", "second@example.com").unwrap())
        .cc(mailbox("cc@example.com"))
        .bcc(mailbox("bcc@example.com"))
        .reply_to(mailbox("editor@example.com"))
        .html("<p>Body</p>")
        .build()
        .unwrap();
    mailer.send(&first).await.unwrap();

    // Another task holding the same handle.
    let other = Arc::clone(&mailer);
    tokio::spawn(async move { other.send(&draft().subject("Again").build().unwrap()).await.unwrap() })
        .await
        .unwrap();

    let messages = outbox.messages();
    assert_eq!(messages.len(), 2);
    let sent = &messages[0];
    assert_eq!(sent.id(), first.id());
    assert_eq!(sent.from().address(), "noreply@example.com");
    assert_eq!(sent.reply_to().unwrap().address(), "editor@example.com");
    assert_eq!(sent.to()[1].name(), Some("Second Reader"));
    assert_eq!(sent.cc()[0].address(), "cc@example.com");
    assert_eq!(sent.bcc()[0].address(), "bcc@example.com");
    assert_eq!((sent.subject(), sent.text(), sent.html()), ("Hello", Some("Body"), Some("<p>Body</p>")));
    assert_eq!(messages[1].subject(), "Again");

    assert_eq!(outbox.take().len(), 2);
    assert!(outbox.messages().is_empty());
}
