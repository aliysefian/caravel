//! No secret, code or challenge of the second factor reaches the logs or the audit log.
//!
//! A test binary of its own: it installs the process-wide subscriber.

mod common;

use std::io::Write;
use std::sync::{Arc, Mutex};

use axum::http::{Method, StatusCode, header};
use caravel_admin::audit::entity as audit_log;
use caravel_admin::auth;
use common::{PASSWORD, TestApp};
use sea_orm::EntityTrait;
use serde_json::json;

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
async fn secrets_stay_out_of_logs_and_audit_entries() {
    const TOTP: &str = "/admin/api/account/totp";
    let logs = Buffer::default();
    let writer = logs.clone();
    tracing_subscriber::fmt()
        .with_max_level(tracing_subscriber::filter::LevelFilter::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();

    let app = TestApp::new().await;
    let s = app.login().await;
    let started = app.post(TOTP, json!({"current_password": PASSWORD}), Some(&s)).await;
    let secret = started.body["secret"].as_str().unwrap().to_owned();
    let tag = started.headers[header::ETAG].to_str().unwrap();
    let app_code = |offset: i64| {
        let secret = totp_rs::Secret::try_from_base32(&secret).unwrap();
        let totp = totp_rs::Builder::new().with_secret(secret).build().unwrap();
        totp.generate(u64::try_from(auth::now() + offset * 30).unwrap()).to_string()
    };
    let (first, second) = (app_code(0), app_code(1));
    let done =
        app.send(Method::PUT, TOTP, Some(json!({"code": first})), Some(&s), &[("if-match", tag)]).await;
    assert_eq!(done.status, StatusCode::OK, "{:?}", done.body);
    let recovery = done.body["recovery_codes"][0].as_str().unwrap().to_owned();

    let mut hidden = vec![secret.clone(), recovery.clone(), recovery.replace('-', "")];
    // A wrong code, a right one, a recovery code, and an internal error on the way.
    for (factor, expected) in [
        (json!({"code": first}), StatusCode::FORBIDDEN),
        (json!({"code": second}), StatusCode::OK),
        (json!({"recovery_code": recovery}), StatusCode::OK),
    ] {
        let login = app.login_as("admin", PASSWORD, "10.0.0.1:1").await;
        let challenge = login.body["challenge"].as_str().unwrap().to_owned();
        let mut body = factor;
        body["challenge"] = json!(challenge);
        assert_eq!(app.post("/admin/api/login/totp", body, None).await.status, expected);
        hidden.push(challenge);
    }
    {
        use sea_orm::ConnectionTrait;
        let login = app.login_as("admin", PASSWORD, "10.0.0.1:1").await;
        let challenge = login.body["challenge"].as_str().unwrap().to_owned();
        app.db.execute_unprepared("ALTER TABLE auth_totp RENAME TO moved").await.unwrap();
        let body = json!({"challenge": challenge, "code": second});
        let broken = app.post("/admin/api/login/totp", body, None).await;
        assert_eq!(broken.status, StatusCode::INTERNAL_SERVER_ERROR);
        hidden.push(challenge);
    }

    let logs = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(logs.contains("second-factor operation failed"), "the log was captured");
    assert!(logs.contains("/admin/api/login/totp"), "requests are logged at this level");
    let audit = audit_log::Entity::find().all(&app.db).await.unwrap();
    let details: Vec<_> = audit.iter().filter_map(|e| e.detail.clone()).collect();
    for value in &hidden {
        assert!(!logs.contains(value.as_str()), "a secret value is in the logs");
        assert!(!details.iter().any(|d| d.contains(value.as_str())), "{details:?}");
    }
    // Six digits also occur in ids and timestamps, so the codes are looked for as whole words.
    for code in [&first, &second] {
        let mut words = logs.split(|c: char| !c.is_ascii_alphanumeric());
        assert!(!words.any(|w| w == code), "a code is in the logs");
        assert!(!details.iter().any(|d| d.contains(code.as_str())), "{details:?}");
    }
}
