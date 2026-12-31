//! [`AccountPages`] with a stub behind it; the real accounts are in `examples/blog/tests/accounts.rs`.

use std::net::IpAddr;
use std::sync::Arc;

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Request, StatusCode, header};
use caravel_http::{Accounts, ApiError, Authenticator, PasswordResetError, Principal, SignIn};
use caravel_web::{AccountPages, TemplateError, Templates, Web};
use http_body_util::BodyExt;
use tower::ServiceExt;

struct Nobody;

#[async_trait]
impl Authenticator for Nobody {
    async fn authenticate(&self, _: &Parts) -> Result<Option<Principal>, ApiError> {
        Ok(None)
    }
}

struct Stub {
    mails: bool,
}

#[async_trait]
impl Accounts for Stub {
    async fn sign_in(&self, ip: Option<IpAddr>, username: &str, _: &str) -> Result<SignIn, ApiError> {
        assert_eq!(ip, None, "a header is not an address");
        match username {
            "alice" => Ok(SignIn::Done(HeaderValue::from_static("session=1"))),
            "busy" => Err(ApiError::TooManyRequests { retry_after_secs: 7 }),
            _ => Err(ApiError::Internal),
        }
    }
    async fn finish_sign_in(&self, _: Option<IpAddr>, _: &str, _: &str) -> Result<HeaderValue, ApiError> {
        Err(ApiError::Unauthorized)
    }
    async fn sign_out(&self, _: &HeaderMap) -> Result<HeaderValue, ApiError> {
        Ok(HeaderValue::from_static("session=; Max-Age=0"))
    }
    fn sends_reset_mail(&self) -> bool {
        self.mails
    }
    async fn request_password_reset(&self, _: Option<IpAddr>, _: &str, _: &str) -> Result<(), ApiError> {
        Ok(())
    }
    async fn reset_password(&self, _: Option<IpAddr>, _: &str, _: &str) -> Result<(), PasswordResetError> {
        Err(PasswordResetError::InvalidToken)
    }
}

const SIGN_IN: (&str, &str) = ("accounts/sign_in.html", "{{ form.errors|join }}{{ can_reset }}");
const CODE: (&str, &str) = ("accounts/code.html", "code");
const FORGOT: (&str, &str) = ("accounts/forgot_password.html", "{{ sent }}");
const RESET: (&str, &str) = ("accounts/reset_password.html", "reset");

fn pages(templates: &[(&'static str, &'static str)], mails: bool) -> Result<Router, TemplateError> {
    let templates = Templates::from_sources(templates.iter().copied()).unwrap();
    let web = Web::new(templates, Arc::new(Nobody), vec![]);
    AccountPages::new(web, Arc::new(Stub { mails })).home("/welcome").router()
}

#[test]
fn a_missing_template_is_found_at_startup() {
    for (missing, mails) in [(SIGN_IN, false), (CODE, false), (RESET, false), (FORGOT, true)] {
        let rest: Vec<_> = [SIGN_IN, CODE, FORGOT, RESET].into_iter().filter(|t| *t != missing).collect();
        match pages(&rest, mails) {
            Err(TemplateError::Missing(name)) => assert_eq!(name, missing.0),
            other => panic!("{}: {:?}", missing.0, other.err()),
        }
    }
    assert!(pages(&[SIGN_IN, CODE, RESET], false).is_ok(), "nothing to mail, no page for it");
}

#[tokio::test]
async fn answers_of_the_accounts_become_pages() {
    let app = pages(&[SIGN_IN, CODE, FORGOT, RESET], true).unwrap();
    let post = |path: &'static str, body: &'static str| {
        let req = Request::post(path)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header("x-forwarded-for", "10.1.2.3")
            .body(Body::from(body))
            .unwrap();
        let app = app.clone();
        async move {
            let (parts, body) = app.oneshot(req).await.unwrap().into_parts();
            let text = String::from_utf8(body.collect().await.unwrap().to_bytes().to_vec()).unwrap();
            (parts.status, parts.headers, text)
        }
    };
    let (status, headers, _) = post("/accounts/sign-in", "username=alice&password=x").await;
    assert_eq!(
        (status, &headers[header::LOCATION]),
        (StatusCode::SEE_OTHER, &HeaderValue::from_static("/welcome"))
    );
    assert_eq!(headers[header::SET_COOKIE], "session=1");
    let (status, headers, _) = post("/accounts/sign-in", "username=busy&password=x").await;
    assert_eq!(
        (status, &headers[header::RETRY_AFTER]),
        (StatusCode::TOO_MANY_REQUESTS, &HeaderValue::from(7))
    );
    let (status, headers, text) = post("/accounts/sign-in", "username=other&password=x").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(!headers.contains_key(header::SET_COOKIE) && text.contains("Something went wrong."));
    // A form cannot smuggle in fields.
    let (status, ..) = post("/accounts/sign-in", "username=alice&password=x&is_superuser=1").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, headers, _) = post("/accounts/sign-out", "").await;
    assert_eq!(
        (status, &headers[header::LOCATION]),
        (StatusCode::SEE_OTHER, &HeaderValue::from_static("/welcome"))
    );
}
