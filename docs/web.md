# HTML pages and forms

`caravel-web` renders HTML outside the admin: templates embedded in the binary, pages that know their caller, and forms
with CSRF protection and field errors ([ADR-0024](adr/0024-templates-and-forms.md)). The blog's public pages
(`examples/blog/src/pages.rs`, `examples/blog/templates/`) are the complete worked example.

The crate depends on `caravel-core` and `caravel-http` only. It learns who is calling through the
`caravel_http::Authenticator` trait, so an application with the admin passes `AdminSite::authenticator()` and gets the same
sessions, the same CSRF check and the same bearer tokens on its pages as in the admin and the REST API.

## Templates

Templates are [MiniJinja](https://docs.rs/minijinja) (Jinja syntax, close to Django's) in `.html` files, embedded at build
time:

```rust,ignore
use caravel_web::rust_embed::RustEmbed;
use caravel_web::{TemplateError, Templates};

#[derive(RustEmbed)]
#[crate_path = "caravel_web::rust_embed"]
#[folder = "templates/"]            // relative to the crate's Cargo.toml
struct Html;

pub fn templates() -> Result<Templates, TemplateError> {
    Templates::embedded::<Html>()   // "index.html", "account/login.html", ...
}
```

* All templates are parsed when they are loaded: a syntax error, a file that is not `.html` or not UTF-8 is a startup error.
* Every value is HTML-escaped, in text and in **quoted** attributes. Always quote attributes, and do not put visitors' input
  into `href`/`src` without checking its scheme: escaping does not disarm `javascript:`. `|safe` and
  `{% autoescape false %}` switch escaping off; do not use them on anything a visitor can influence.
* An undefined variable or field is an error, not an empty string, also in `{% if %}`. Use `{% if x is defined %}` for
  something optional.
* A render error answers with a generic 500 page. The log gets the template, the line and the kind of error, and never a
  value from the page: `template failed to render template="post.html" failed_in="post.html" line=12 reason=undefined value`.
* `{{ debug() }}` does not exist here, because it prints the whole context.

### Editing templates without rebuilding

In a debug build, `Templates::reload_from` reads the already known templates from disk again for every page:

```rust
use caravel_web::{TemplateError, Templates};

/// `reload`: from your application's settings.
fn templates(embedded: Templates, reload: bool) -> Result<Templates, TemplateError> {
    if reload {
        return embedded.reload_from(concat!(env!("CARGO_MANIFEST_DIR"), "/templates"));
    }
    Ok(embedded)
}
```

It is opt-in and the application's decision; there is no `runserver` flag. The blog has a
[setting](settings.md) for it: `BLOG_RELOAD_TEMPLATES=true cargo run -p blog -- runserver`. A new file still needs a rebuild. A release build does not contain
the code that reads the disk: `reload_from` returns `TemplateError::ReloadUnavailable` there.

## Pages

`Web` holds the templates and the authenticator. Put it in the router's state, extract a `Visitor`, and build the page from
it:

```rust
use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use caravel_http::{Authenticator, apply_base_layers};
use caravel_web::{Page, Templates, Visitor, Web};

async fn index(visitor: Visitor) -> Page {
    visitor.page("index.html").with("posts", ["First", "Second"])
}

/// `authenticator`: `Arc::new(site.authenticator())`; `trusted_origins`: the ones in `AdminConfig`.
fn pages(templates: Templates, authenticator: Arc<dyn Authenticator>, trusted_origins: Vec<String>) -> Router {
    let web = Web::new(templates, authenticator, trusted_origins);
    apply_base_layers(Router::new().route("/", get(index)).with_state(web))
}
```

With other state besides, implement `axum::extract::FromRef<YourState> for Web`, as the blog does.

* **Wrap the routes in `apply_base_layers`.** That adds the Content-Security-Policy and the other security headers, the body
  limit and the timeout. The policy is `default-src 'self'`: no inline scripts, `style` attributes or `<style>` elements.
  Serve a stylesheet from its own route.
* The session cookie must reach the pages: set `AdminConfig::session_cookie_path` to `/`.
* A `Page` is always `Cache-Control: no-store`, because it is rendered for one caller.
* `with(key, value)` accepts anything `Serialize`. The template can show every field, so do not pass records with private
  columns. `status(...)` sets another status than 200.

Two values are always there; replacing them with `with` is a 500:

| Name | Value |
|---|---|
| `caller` | `none`, or `id`, `username`, `is_superuser` |
| `csrf_input` | the hidden field with the token of the caller's session; empty for anonymous and bearer callers |

A visitor whose session has expired is anonymous (they are not locked out of public pages). An invalid `Authorization` header
is a 401.

### Errors

`PageError` is a small generic HTML page. Any `caravel_http::ApiError` converts into it, with the same status; the text is
fixed per status and never repeats what went wrong inside:

```rust
use caravel_http::ApiError;
use caravel_web::{Page, PageError, Visitor};

async fn report(visitor: Visitor) -> Result<Page, PageError> {
    let caller = visitor.principal().ok_or(ApiError::Unauthorized)?;
    if !caller.can("posts", "view") {
        return Err(ApiError::Forbidden("Needs the view grant on posts.").into());
    }
    Ok(visitor.page("report.html"))
}
```

`Visitor` says who is asking; it does not require a sign-in. A page that is not public must check, as above. For a 404 in the
site's own design, return `visitor.page("not_found.html").status(StatusCode::NOT_FOUND)`.

## Forms

A form is a type with a hand-written `FromForm`; there is no derive. `FIELDS` is the allowlist:

```rust
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use caravel_core::ValidationErrors;
use caravel_web::{
    Form, FormData, FormField, FormView, FromForm, Page, PageError, Visitor, see_other,
};

struct SignUp {
    email: String,
    password: String,
    newsletter: bool,
}

impl FromForm for SignUp {
    const FIELDS: &'static [FormField] = &[
        FormField::new("email"),
        FormField::secret("password"),      // never sent back to the browser
        FormField::new("newsletter"),
    ];

    fn from_form(data: &FormData) -> Result<Self, ValidationErrors> {
        let mut errors = ValidationErrors::new();
        let email = data.required("email", &mut errors).trim().to_owned();
        if !email.is_empty() && !email.contains('@') {
            errors.add("email", "Enter an e-mail address.");
        }
        let password = data.required("password", &mut errors).to_owned();
        // An unchecked checkbox is not sent at all.
        let newsletter = data.get("newsletter").is_some();
        errors.into_result().map(|()| Self { email, password, newsletter })
    }
}

async fn show(visitor: Visitor) -> Page {
    visitor.page("sign_up.html").with("form", FormView::blank::<SignUp>())
}

async fn submit(form: Form<SignUp>) -> Result<Response, PageError> {
    match form.value {
        Ok(sign_up) => {
            // ... store it ...
            let _ = (sign_up.email, sign_up.password, sign_up.newsletter);
            see_other("/welcome")
        }
        Err(errors) => Ok(form
            .visitor
            .page("sign_up.html")
            .status(StatusCode::UNPROCESSABLE_ENTITY)
            .with("form", form.view.with_errors(&errors))
            .into_response()),
    }
}
```

Route them with `get(show).post(submit)`. A model's own rules can be reused with
`caravel_core::validate_record(&Model::META, &data.to_json())`; see the blog's `CommentForm`.

The template ties labels, inputs and messages together:

```html
<form method="post">
{{ csrf_input }}
{% if form.errors %}<p role="alert">{{ form.errors|join(" ") }}</p>{% endif %}
{% set email = form.fields.email %}
<label for="email">E-mail</label>
<input id="email" name="email" type="email" required value="{{ email.value }}"
  {% if email.errors %}aria-invalid="true" aria-describedby="email-error"{% endif %}>
{% if email.errors %}<p id="email-error">{{ email.errors|join(" ") }}</p>{% endif %}
<label for="password">Password</label>
<input id="password" name="password" type="password" required>
<button>Sign up</button>
</form>
```

`form.fields.<name>` has `value` and `errors` for every declared field. `form.errors` holds what belongs to no field:
`ValidationErrors::NON_FIELD` messages and unknown fields.

### What the extractor does

| Request | Answer |
|---|---|
| not a `POST` | 405 |
| not `application/x-www-form-urlencoded` (multipart included), or another charset than UTF-8 | 415 |
| body over 1 MiB | 413 |
| invalid UTF-8, more than 100 fields, a field name over 100 bytes or with a NUL, two CSRF tokens | 400 |
| session without its CSRF token, or from a foreign `Origin` | 403 |
| anonymous, and sent by another site | 403 |
| unknown field, field sent twice, NUL in a value, or an error from `from_form` | reaches the handler as `Err` in `form.value` |

`see_other` answers 303 with a path on this site. Anything that could lead elsewhere (`//host`, `/\host`, a scheme, control
characters) is a 400, so it is safe with a `next` parameter.

### CSRF

* **Signed in.** The hidden field is handed to the `Authenticator` as the `X-CSRF-Token` header, and the authenticator decides,
  exactly as for the admin and REST. The token is never read from the URL. Forms must use `method="post"`: with `get` the
  browser would put the token into the URL.
* **Anonymous.** There is no session and no token. A request is refused when its `Origin` is neither this host nor in
  `trusted_origins`, or when `Sec-Fetch-Site` says that another site sent it.
* **Bearer token.** No CSRF check, as in REST: a browser does not add that header by itself.

## Public forms

A form that anyone may send needs a limit. The blog calls `caravel_http::RateLimit` with the peer's address before it does
anything else (10 comments a minute, shared through Redis when `--redis-url` is set). Behind a reverse proxy all visitors
share the proxy's address and so one budget; limit there instead, or raise it.

## Not included

Multipart and file uploads, a derive for forms, CSRF tokens for anonymous visitors, static files with hashed names (M5-04),
custom template filters, translations. The session cookie is `SameSite=Strict`: a visitor who is signed in and arrives through
a link on another site sees the page as anonymous on that first request, and a form sent from that page is refused (403)
because the browser does send the cookie then. Opening the page again from within the site solves it.

The CSRF token is the same for the whole session and appears in the page. If a proxy compresses pages that also repeat
visitors' input, the token's bytes can leak through the response size (BREACH): do not compress HTML with forms.
