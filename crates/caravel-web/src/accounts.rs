//! Ready-made sign-in, sign-out and password recovery pages. The application supplies the templates.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::Router;
use axum::extract::{ConnectInfo, FromRef, FromRequestParts, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use caravel_core::ValidationErrors;
use caravel_core::mail::Mailbox;
use caravel_http::{Accounts, ApiError, PasswordResetError, SignIn};
use serde::Deserialize;

use crate::page::is_local_path;
use crate::{
    Form, FormData, FormField, FormView, FromForm, PageError, TemplateError, Visitor, Web, see_other,
};

const SIGN_IN: &str = "accounts/sign_in.html";
const CODE: &str = "accounts/code.html";
const FORGOT: &str = "accounts/forgot_password.html";
const RESET: &str = "accounts/reset_password.html";

/// Sign-in, sign-out and password recovery on public pages, for every account of an
/// [`Accounts`] implementation (`AdminSite::accounts()`), staff or not.
///
/// | Path | Template | |
/// |---|---|---|
/// | [`SIGN_IN_PATH`](Self::SIGN_IN_PATH) | `accounts/sign_in.html` | username and password |
/// | [`CODE_PATH`](Self::CODE_PATH) | `accounts/code.html` | the second step, for accounts with two-factor login |
/// | [`SIGN_OUT_PATH`](Self::SIGN_OUT_PATH) | none | `POST` only |
/// | [`FORGOT_PATH`](Self::FORGOT_PATH) | `accounts/forgot_password.html` | asks for a link by mail, if the accounts can send any |
/// | [`RESET_PATH`](Self::RESET_PATH) | `accounts/reset_password.html` | sets a new password with a link or an administrator's token |
///
/// What each template is given is in the guide, `docs/web.md`.
pub struct AccountPages {
    web: Web,
    accounts: Arc<dyn Accounts>,
    home: &'static str,
}

impl AccountPages {
    pub const SIGN_IN_PATH: &str = "/accounts/sign-in";
    pub const CODE_PATH: &str = "/accounts/code";
    pub const SIGN_OUT_PATH: &str = "/accounts/sign-out";
    pub const FORGOT_PATH: &str = "/accounts/forgot-password";
    pub const RESET_PATH: &str = "/accounts/reset-password";

    pub fn new(web: Web, accounts: Arc<dyn Accounts>) -> Self {
        Self { web, accounts, home: "/" }
    }

    /// Where people land after signing in (without a `next`) and after signing out. Default: `/`.
    pub fn home(mut self, path: &'static str) -> Self {
        self.home = path;
        self
    }

    /// The routes, to be merged with the other pages inside `apply_base_layers`. A missing template is an error now
    /// and not on the first request.
    pub fn router(self) -> Result<Router, TemplateError> {
        let mails = self.accounts.sends_reset_mail();
        for name in [SIGN_IN, CODE, RESET].into_iter().chain(mails.then_some(FORGOT)) {
            if !self.web.templates().contains(name) {
                return Err(TemplateError::Missing(name));
            }
        }
        let mut router = Router::new()
            .route(Self::SIGN_IN_PATH, get(show_sign_in).post(sign_in))
            .route(Self::CODE_PATH, get(restart).post(finish))
            .route(Self::SIGN_OUT_PATH, post(sign_out))
            .route(Self::RESET_PATH, get(show_reset).post(reset));
        if mails {
            router = router.route(Self::FORGOT_PATH, get(show_forgot).post(forgot));
        }
        Ok(router.with_state(Pages { web: self.web, accounts: self.accounts, home: self.home }))
    }
}

#[derive(Clone)]
struct Pages {
    web: Web,
    accounts: Arc<dyn Accounts>,
    home: &'static str,
}

impl FromRef<Pages> for Web {
    fn from_ref(pages: &Pages) -> Web {
        pages.web.clone()
    }
}

impl Pages {
    /// `next` if it is a path on this site that is not one of these pages, otherwise the start page.
    fn target<'a>(&'a self, next: &'a str) -> &'a str {
        if is_local_path(next) && !next.starts_with("/accounts/") { next } else { self.home }
    }

    fn signed_in(&self, cookie: HeaderValue, next: &str) -> Result<Response, PageError> {
        with_cookie(see_other(self.target(next))?, cookie)
    }

    fn sign_in_page(
        &self,
        visitor: &Visitor,
        form: FormView,
        status: StatusCode,
        password_changed: bool,
    ) -> Response {
        visitor
            .page(SIGN_IN)
            .status(status)
            .with("form", form)
            .with("password_changed", password_changed)
            .with("can_reset", self.accounts.sends_reset_mail())
            .into_response()
    }
}

fn with_cookie(mut res: Response, cookie: HeaderValue) -> Result<Response, PageError> {
    res.headers_mut().insert(header::SET_COOKIE, cookie);
    Ok(res)
}

/// The peer's address, as in the admin's login: never from a header, which anyone can write.
struct Peer(Option<IpAddr>);

impl<S: Send + Sync> FromRequestParts<S> for Peer {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Self(parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip())))
    }
}

fn only(message: &str) -> ValidationErrors {
    let mut errors = ValidationErrors::new();
    errors.add(ValidationErrors::NON_FIELD, message);
    errors
}

// ----- signing in and out -----------------------------------------------------

struct SignInForm {
    username: String,
    password: String,
    next: String,
}

impl FromForm for SignInForm {
    const FIELDS: &'static [FormField] =
        &[FormField::new("username"), FormField::secret("password"), FormField::new("next")];

    fn from_form(data: &FormData) -> Result<Self, ValidationErrors> {
        let mut errors = ValidationErrors::new();
        let username = data.required("username", &mut errors).trim().to_owned();
        let password = data.required("password", &mut errors).to_owned();
        let next = data.get("next").unwrap_or_default().to_owned();
        errors.into_result().map(|()| Self { username, password, next })
    }
}

#[derive(Deserialize)]
struct SignInQuery {
    #[serde(default)]
    next: String,
    password_changed: Option<String>,
}

async fn show_sign_in(
    State(app): State<Pages>,
    Query(query): Query<SignInQuery>,
    visitor: Visitor,
) -> Result<Response, PageError> {
    if visitor.principal().is_some() {
        return see_other(app.target(&query.next));
    }
    let next = if is_local_path(&query.next) { query.next } else { String::new() };
    let form = FormView::blank::<SignInForm>().with_value("next", next);
    Ok(app.sign_in_page(&visitor, form, StatusCode::OK, query.password_changed.is_some()))
}

async fn sign_in(
    State(app): State<Pages>,
    Peer(ip): Peer,
    form: Form<SignInForm>,
) -> Result<Response, PageError> {
    let Form { visitor, value, view } = form;
    let errors = match value {
        Ok(f) => match app.accounts.sign_in(ip, &f.username, &f.password).await {
            Ok(SignIn::Done(cookie)) => return app.signed_in(cookie, &f.next),
            Ok(SignIn::CodeRequired(pending)) => {
                let form =
                    FormView::blank::<CodeForm>().with_value("pending", pending).with_value("next", f.next);
                return Ok(visitor.page(CODE).with("form", form).into_response());
            }
            Err(ApiError::Unauthorized) => only("The username or the password is not correct."),
            Err(e) => return Err(e.into()),
        },
        Err(errors) => errors,
    };
    Ok(app.sign_in_page(&visitor, view.with_errors(&errors), StatusCode::UNPROCESSABLE_ENTITY, false))
}

struct CodeForm {
    pending: String,
    code: String,
    next: String,
}

impl FromForm for CodeForm {
    const FIELDS: &'static [FormField] =
        &[FormField::new("pending"), FormField::secret("code"), FormField::new("next")];

    fn from_form(data: &FormData) -> Result<Self, ValidationErrors> {
        let mut errors = ValidationErrors::new();
        let code = data.required("code", &mut errors).to_owned();
        let pending = data.get("pending").unwrap_or_default().to_owned();
        let next = data.get("next").unwrap_or_default().to_owned();
        errors.into_result().map(|()| Self { pending, code, next })
    }
}

/// The second step has no address of its own to come back to.
async fn restart() -> Result<Response, PageError> {
    see_other(AccountPages::SIGN_IN_PATH)
}

async fn finish(
    State(app): State<Pages>,
    Peer(ip): Peer,
    form: Form<CodeForm>,
) -> Result<Response, PageError> {
    let Form { visitor, value, view } = form;
    let mut errors = ValidationErrors::new();
    match value {
        Ok(f) => match app.accounts.finish_sign_in(ip, &f.pending, &f.code).await {
            Ok(cookie) => return app.signed_in(cookie, &f.next),
            Err(ApiError::Forbidden(_)) => errors.add("code", "This code is not correct."),
            Err(ApiError::Unauthorized) => {
                let errors = only("This sign-in took too long or was already finished. Please start again.");
                let form = FormView::blank::<SignInForm>().with_value("next", f.next).with_errors(&errors);
                return Ok(app.sign_in_page(&visitor, form, StatusCode::UNPROCESSABLE_ENTITY, false));
            }
            Err(e) => return Err(e.into()),
        },
        Err(e) => errors = e,
    }
    let page = visitor.page(CODE).status(StatusCode::UNPROCESSABLE_ENTITY);
    Ok(page.with("form", view.with_errors(&errors)).into_response())
}

struct NoFields;

impl FromForm for NoFields {
    const FIELDS: &'static [FormField] = &[];

    fn from_form(_: &FormData) -> Result<Self, ValidationErrors> {
        Ok(Self)
    }
}

/// `Form` has checked the session's CSRF token, so no other site can sign anyone out.
async fn sign_out(
    State(app): State<Pages>,
    headers: HeaderMap,
    _: Form<NoFields>,
) -> Result<Response, PageError> {
    let cookie = app.accounts.sign_out(&headers).await?;
    with_cookie(see_other(app.home)?, cookie)
}

// ----- password recovery --------------------------------------------------------

struct ForgotForm {
    email: String,
}

impl FromForm for ForgotForm {
    const FIELDS: &'static [FormField] = &[FormField::new("email")];

    fn from_form(data: &FormData) -> Result<Self, ValidationErrors> {
        let mut errors = ValidationErrors::new();
        let email = data.required("email", &mut errors).trim().to_owned();
        if !email.is_empty() && Mailbox::new(email.as_str()).is_err() {
            errors.add("email", "Enter a valid email address.");
        }
        errors.into_result().map(|()| Self { email })
    }
}

#[derive(Deserialize)]
struct ForgotQuery {
    sent: Option<String>,
}

async fn show_forgot(Query(query): Query<ForgotQuery>, visitor: Visitor) -> Response {
    let form = FormView::blank::<ForgotForm>();
    visitor.page(FORGOT).with("form", form).with("sent", query.sent.is_some()).into_response()
}

/// The same answer whether or not the address belongs to an account.
async fn forgot(
    State(app): State<Pages>,
    Peer(ip): Peer,
    form: Form<ForgotForm>,
) -> Result<Response, PageError> {
    match form.value {
        Ok(f) => {
            app.accounts.request_password_reset(ip, &f.email, AccountPages::RESET_PATH).await?;
            see_other(&format!("{}?sent=1", AccountPages::FORGOT_PATH))
        }
        Err(errors) => Ok(form
            .visitor
            .page(FORGOT)
            .status(StatusCode::UNPROCESSABLE_ENTITY)
            .with("form", form.view.with_errors(&errors))
            .with("sent", false)
            .into_response()),
    }
}

struct ResetForm {
    token: String,
    password: String,
}

impl FromForm for ResetForm {
    const FIELDS: &'static [FormField] =
        &[FormField::new("token"), FormField::secret("password"), FormField::secret("password_again")];

    fn from_form(data: &FormData) -> Result<Self, ValidationErrors> {
        let mut errors = ValidationErrors::new();
        let token = data.required("token", &mut errors).trim().to_owned();
        let password = data.required("password", &mut errors).to_owned();
        let again = data.required("password_again", &mut errors);
        if !again.is_empty() && !password.is_empty() && again != password {
            errors.add("password_again", "The two passwords are not the same.");
        }
        errors.into_result().map(|()| Self { token, password })
    }
}

#[derive(Deserialize)]
struct ResetQuery {
    #[serde(default)]
    token: String,
}

async fn show_reset(Query(query): Query<ResetQuery>, visitor: Visitor) -> Response {
    let form = FormView::blank::<ResetForm>().with_value("token", query.token);
    // The address holds the token, so no `Referer` repeats it, not even to this site. Not `no-referrer`: browsers then
    // post the form with `Origin: null`, which is refused.
    let headers = [(header::REFERRER_POLICY, "strict-origin")];
    (headers, visitor.page(RESET).with("form", form)).into_response()
}

async fn reset(
    State(app): State<Pages>,
    Peer(ip): Peer,
    form: Form<ResetForm>,
) -> Result<Response, PageError> {
    let Form { visitor, value, view } = form;
    let mut errors = ValidationErrors::new();
    match value {
        Ok(f) => match app.accounts.reset_password(ip, &f.token, &f.password).await {
            Ok(()) => return see_other(&format!("{}?password_changed=1", AccountPages::SIGN_IN_PATH)),
            Err(PasswordResetError::InvalidToken) => {
                errors = only("This link does not work: it is incomplete, too old or was already used.");
            }
            Err(PasswordResetError::Password(reason)) => errors.add("password", reason),
            Err(e) => return Err(ApiError::from(e).into()),
        },
        Err(e) => errors = e,
    }
    let page = visitor.page(RESET).status(StatusCode::UNPROCESSABLE_ENTITY);
    Ok(page.with("form", view.with_errors(&errors)).into_response())
}
