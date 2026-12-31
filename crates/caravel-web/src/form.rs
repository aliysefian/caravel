use std::collections::BTreeMap;
use std::fmt;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, FromRef, FromRequest, Request};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use caravel_core::{JsonMap, ValidationErrors};
use caravel_http::{ApiError, BODY_LIMIT_BYTES};
use serde::Serialize;

use crate::{PageError, Visitor, Web};

/// Name of the hidden field that carries the CSRF token (`{{ csrf_input }}` in a template).
pub const CSRF_FIELD: &str = "csrf_token";
/// Where the `Authenticator` looks for the token.
const CSRF_HEADER: HeaderName = HeaderName::from_static("x-csrf-token");
/// A body with more fields than this is a 400.
pub const MAX_FORM_FIELDS: usize = 100;
const MAX_NAME_BYTES: usize = 100;

/// A field a form accepts.
#[derive(Debug, Clone, Copy)]
pub struct FormField {
    name: &'static str,
    secret: bool,
}

impl FormField {
    pub const fn new(name: &'static str) -> Self {
        Self { name, secret: false }
    }

    /// A password or similar: its value is never sent back when the form is shown again.
    pub const fn secret(name: &'static str) -> Self {
        Self { name, secret: true }
    }
}

/// A type that can be read from an HTML form. Written by hand: what a client may set is stated, not derived.
///
/// ```
/// use caravel_core::ValidationErrors;
/// use caravel_web::{FormData, FormField, FromForm};
///
/// struct SignUp { email: String, newsletter: bool }
///
/// impl FromForm for SignUp {
///     const FIELDS: &'static [FormField] = &[FormField::new("email"), FormField::new("newsletter")];
///
///     fn from_form(data: &FormData) -> Result<Self, ValidationErrors> {
///         let mut errors = ValidationErrors::new();
///         let email = data.required("email", &mut errors).trim().to_owned();
///         if !email.is_empty() && !email.contains('@') {
///             errors.add("email", "Enter an e-mail address.");
///         }
///         // An unchecked checkbox is not sent at all.
///         let newsletter = data.get("newsletter").is_some();
///         errors.into_result().map(|()| Self { email, newsletter })
///     }
/// }
/// ```
pub trait FromForm: Sized {
    /// Every field the form may contain. Any other field is an error.
    const FIELDS: &'static [FormField];

    /// Convert and validate. Called only when each field is declared, sent at most once and free of NUL characters.
    fn from_form(data: &FormData) -> Result<Self, ValidationErrors>;
}

/// The submitted values of a form's declared fields. `Debug` prints the names only.
pub struct FormData(BTreeMap<&'static str, String>);

impl FormData {
    /// `None` if the field was not sent.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }

    /// The value, or `""` and an error on `name` if it is missing or blank.
    pub fn required(&self, name: &str, errors: &mut ValidationErrors) -> &str {
        match self.get(name) {
            None => errors.add(name, "This field is required."),
            Some(v) if v.trim().is_empty() => errors.add(name, "This field may not be blank."),
            Some(v) => return v,
        }
        ""
    }

    /// The submitted fields as JSON strings, for `caravel_core::validate_record` with a model's metadata.
    pub fn to_json(&self) -> JsonMap {
        self.0.iter().map(|(k, v)| ((*k).to_owned(), v.clone().into())).collect()
    }
}

impl fmt::Debug for FormData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("FormData").field(&self.0.keys()).finish()
    }
}

/// What a template needs to show a form, blank or as it was submitted:
///
/// * `form.fields.<name>.value` and `form.fields.<name>.errors` for every declared field;
/// * `form.errors`: messages that belong to no field.
#[derive(Debug, Clone, Serialize)]
pub struct FormView {
    fields: BTreeMap<&'static str, FieldView>,
    errors: Vec<String>,
}

#[derive(Clone, Default, Serialize)]
struct FieldView {
    value: String,
    errors: Vec<String>,
}

impl fmt::Debug for FieldView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FieldView").field("errors", &self.errors).finish_non_exhaustive()
    }
}

impl FormView {
    /// An empty form, as first shown to the visitor.
    pub fn blank<T: FromForm>() -> Self {
        Self { fields: T::FIELDS.iter().map(|f| (f.name, FieldView::default())).collect(), errors: vec![] }
    }

    /// Fill in a declared field, for example a hidden one or a suggestion. A name the form does not declare is ignored.
    pub fn with_value(mut self, name: &str, value: impl Into<String>) -> Self {
        if let Some(field) = self.fields.get_mut(name) {
            field.value = value.into();
        }
        self
    }

    /// Add messages: next to their field if the form declares it, otherwise to `form.errors`.
    pub fn with_errors(mut self, errors: &ValidationErrors) -> Self {
        for name in errors.fields() {
            let messages = errors.get(name).unwrap_or_default();
            if let Some(field) = self.fields.get_mut(name) {
                field.errors.extend_from_slice(messages);
            } else if name == ValidationErrors::NON_FIELD {
                self.errors.extend_from_slice(messages);
            } else {
                self.errors.extend(messages.iter().map(|m| format!("{name}: {m}")));
            }
        }
        self
    }
}

/// Extractor for a `POST`ed `application/x-www-form-urlencoded` form.
///
/// It reads the body, hands the hidden CSRF field to the `Authenticator` as if it had been the `X-CSRF-Token` header,
/// and only then looks at the other fields. The handler is reached only by a caller who passed that check (or by an
/// anonymous one whose request does not come from another site), so it cannot forget it:
///
/// * other method: 405; other content type: 415; body over the limit: 413;
/// * invalid UTF-8 or more than [`MAX_FORM_FIELDS`] fields: 400;
/// * token missing or wrong, or a cross-site request: 403.
///
/// Mistakes in the data do not reject the request but arrive in `value`, to be shown in the form again:
///
/// ```
/// # use axum::{http::StatusCode, response::{IntoResponse, Response}};
/// # use caravel_web::{Form, FromForm, PageError, see_other};
/// # async fn save<T>(_: T) -> Result<(), PageError> { Ok(()) }
/// async fn sign_up<SignUp: FromForm>(form: Form<SignUp>) -> Result<Response, PageError> {
///     match form.value {
///         Ok(sign_up) => { save(sign_up).await?; see_other("/welcome") }
///         Err(errors) => Ok(form.visitor.page("sign_up.html")
///             .status(StatusCode::UNPROCESSABLE_ENTITY)
///             .with("form", form.view.with_errors(&errors))
///             .into_response()),
///     }
/// }
/// ```
pub struct Form<T> {
    /// The caller, checked.
    pub visitor: Visitor,
    /// The parsed form, or what is wrong with it.
    pub value: Result<T, ValidationErrors>,
    /// The form as submitted, without errors and without the values of secret fields.
    pub view: FormView,
}

impl<S, T> FromRequest<S> for Form<T>
where
    S: Send + Sync,
    Web: FromRef<S>,
    T: FromForm,
{
    type Rejection = PageError;

    async fn from_request(req: Request, state: &S) -> Result<Self, PageError> {
        // The authenticator checks the CSRF token of unsafe methods only.
        if req.method() != Method::POST {
            return Err(PageError::new(StatusCode::METHOD_NOT_ALLOWED));
        }
        if !is_urlencoded(req.headers()) {
            return Err(ApiError::UnsupportedMediaType.into());
        }
        let (mut parts, body) = req.into_parts();
        let mut pairs = parse(&read(body).await?)?;
        move_csrf_token(&mut parts, &mut pairs)?;
        let visitor = Web::from_ref(state).visitor(&parts).await?;

        let (data, view, errors) = sort_out::<T>(pairs);
        let value = errors.into_result().and_then(|()| T::from_form(&data));
        Ok(Self { visitor, value, view })
    }
}

fn is_urlencoded(headers: &HeaderMap) -> bool {
    let Some(value) = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()) else { return false };
    let mut parts = value.split(';').map(str::trim);
    parts.next().is_some_and(|t| t.eq_ignore_ascii_case("application/x-www-form-urlencoded"))
        && parts.all(|p| match p.split_once('=') {
            Some((k, v)) if k.eq_ignore_ascii_case("charset") => {
                v.trim_matches('"').eq_ignore_ascii_case("utf-8")
            }
            _ => true,
        })
}

/// At most [`BODY_LIMIT_BYTES`], whether or not the route is inside the base layers.
async fn read(body: axum::body::Body) -> Result<Bytes, PageError> {
    let mut req = Request::new(body);
    DefaultBodyLimit::max(BODY_LIMIT_BYTES).apply(&mut req);
    Bytes::from_request(req, &()).await.map_err(|e| match e.status() {
        StatusCode::PAYLOAD_TOO_LARGE => ApiError::PayloadTooLarge.into(),
        _ => PageError::new(StatusCode::BAD_REQUEST),
    })
}

/// Name/value pairs in order. Strict where `form_urlencoded` is not: invalid UTF-8 is refused, not replaced.
fn parse(body: &[u8]) -> Result<Vec<(String, String)>, PageError> {
    let bad = || PageError::new(StatusCode::BAD_REQUEST);
    let mut pairs = vec![];
    for pair in body.split(|b| *b == b'&').filter(|p| !p.is_empty()) {
        if pairs.len() == MAX_FORM_FIELDS {
            return Err(bad());
        }
        let split = pair.iter().position(|b| *b == b'=');
        let (name, value) = split.map_or((pair, &[][..]), |i| (&pair[..i], &pair[i + 1..]));
        let name = decode(name).ok_or_else(bad)?;
        if name.len() > MAX_NAME_BYTES || name.contains('\0') {
            return Err(bad());
        }
        pairs.push((name, decode(value).ok_or_else(bad)?));
    }
    Ok(pairs)
}

fn decode(raw: &[u8]) -> Option<String> {
    let spaced: Vec<u8> = raw.iter().map(|b| if *b == b'+' { b' ' } else { *b }).collect();
    percent_encoding::percent_decode(&spaced).decode_utf8().ok().map(Into::into)
}

/// The hidden field takes the place of any `X-CSRF-Token` header, so there is one token to judge. Without the field
/// the header (if any) stays, for scripts that post forms.
fn move_csrf_token(parts: &mut Parts, pairs: &mut Vec<(String, String)>) -> Result<(), PageError> {
    let mut tokens = pairs.extract_if(.., |(name, _)| name == CSRF_FIELD);
    let Some((_, token)) = tokens.next() else { return Ok(()) };
    if tokens.next().is_some() {
        return Err(PageError::new(StatusCode::BAD_REQUEST));
    }
    parts.headers.remove(&CSRF_HEADER);
    // A token that cannot be a header value cannot be right either: leave none, and the authenticator refuses.
    if let Ok(mut value) = HeaderValue::from_str(&token) {
        value.set_sensitive(true);
        parts.headers.insert(CSRF_HEADER, value);
    }
    Ok(())
}

fn sort_out<T: FromForm>(pairs: Vec<(String, String)>) -> (FormData, FormView, ValidationErrors) {
    let mut data = FormData(BTreeMap::new());
    let mut view = FormView::blank::<T>();
    let mut errors = ValidationErrors::new();
    for (name, value) in pairs {
        let Some(field) = T::FIELDS.iter().find(|f| f.name == name) else {
            errors.add(&name, "Unknown field.");
            continue;
        };
        if data.0.contains_key(field.name) {
            errors.add(field.name, "This field was sent more than once.");
            continue;
        }
        if value.contains('\0') {
            errors.add(field.name, "Null characters are not allowed.");
        }
        if !field.secret {
            view.fields.entry(field.name).or_default().value = value.replace('\0', "");
        }
        data.0.insert(field.name, value);
    }
    (data, view, errors)
}
