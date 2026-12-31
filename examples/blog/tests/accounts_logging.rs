//! No password, reset token, code state or email address of the public account pages reaches the log, at any level.
//!
//! A test binary of its own: it installs the process-wide subscriber.

mod common;

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{StatusCode, header};
use caravel_admin::auth;
use common::{PASSWORD, TestApp};

#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);

impl Write for Buffer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn secrets_and_addresses_stay_out_of_the_log() {
    let logs = Buffer::default();
    let writer = logs.clone();
    tracing_subscriber::fmt()
        .with_max_level(tracing_subscriber::filter::LevelFilter::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();
    let app = TestApp::new().await;
    auth::create_user(&app.db, "reader", PASSWORD, false, false).await.unwrap();
    auth::set_email(&app.db, app.user_id("reader").await, Some("reader@example.com")).await.unwrap();

    let r = app.post_form("/accounts/forgot-password", "email=reader%40example.com", None, &[]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let mut sent = vec![];
    while sent.is_empty() {
        tokio::time::sleep(Duration::from_millis(25)).await;
        sent = app.mailer.take();
    }
    let text = sent[0].text().unwrap().to_owned();
    let token = text.split("?token=").nth(1).unwrap().split_whitespace().next().unwrap().to_owned();
    // The token is part of this address, which is what a request log usually shows.
    let uri = format!("/accounts/reset-password?token={token}");
    assert_eq!(app.get(&uri, None).await.status, StatusCode::OK);
    let new = "planted-new-password";
    let body = format!("token={token}&password={new}&password_again={new}");
    assert_eq!(
        app.post_form("/accounts/reset-password", body, None, &[]).await.status,
        StatusCode::SEE_OTHER
    );
    let body = format!("username=reader&password={new}");
    let r = app.post_form("/accounts/sign-in", body, None, &[]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let cookie = r.headers[header::SET_COOKIE].to_str().unwrap();
    let session = cookie.split(['=', ';']).nth(1).unwrap().to_owned();

    let log = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("path=\"/accounts/reset-password\""), "requests are logged: {log}");
    for secret in [token.as_str(), new, &session, "reader@example.com", "reader%40example.com"] {
        assert!(!log.contains(secret), "{secret} was logged");
    }
}
