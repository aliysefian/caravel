# HTML pages and forms

`caravel-web` renders HTML outside the admin: templates and static files embedded in the binary, pages that know their
caller, and forms with CSRF protection and field errors ([ADR-0024](adr/0024-templates-and-forms.md)). The blog's public pages
(`examples/blog/src/pages.rs`, `examples/blog/templates/`) are the complete worked example.

The crate depends on `caravel-core` and `caravel-http` only. It learns who is calling through the
`caravel_http::Authenticator` trait, so an application with the admin passes `AdminSite::authenticator()` and gets the same
sessions, the same CSRF check and the same bearer tokens on its pages as in the admin and the REST API.

## Templates

Templates are [MiniJinja](https://docs.rs/minijinja) (Jinja syntax, close to Django's) in `.html` files, embedded at build
time:

```rust
use caravel_web::rust_embed::RustEmbed;
use caravel_web::{TemplateError, Templates};

#[derive(RustEmbed)]
#[crate_path = "caravel_web::rust_embed"]
#[folder = "tests/templates/"]      // "templates/" in your project; relative to Cargo.toml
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

[`caravel runserver --reload`](cli.md#--reload) needs no setting and also covers Rust code and new files, but rebuilds each time.

## Static files

Stylesheets, scripts, images and fonts are embedded like templates and served below `/static/`:

```rust
use axum::Router;
use caravel_web::{StaticFileError, StaticFiles, Templates, TemplateError};
use caravel_web::rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[crate_path = "caravel_web::rust_embed"]
#[folder = "tests/static/"]         // "static/" in your project
struct Assets;

fn static_files() -> Result<StaticFiles, StaticFileError> {
    StaticFiles::embedded::<Assets>()
}

/// Wrap the result in `apply_base_layers`, together with your pages.
fn mount(pages: Router, templates: Templates, files: &StaticFiles) -> (Router, Templates) {
    (pages.merge(files.router()), templates.with_static(files))
}
```

```html
<link rel="stylesheet" href="{{ static("css/site.css") }}">
```

* The link becomes `/static/css/site.3fa9c1d2b07e.css`. The middle part is a hash of the content, so browsers may keep the file
  for a year (`Cache-Control: public, max-age=31536000, immutable`): when the file changes, so does its address.
* A name that does not exist fails the page (500, logged as `no such static file` with template and line). In Rust,
  `files.url("css/site.css")` gives the same address or an error. Templates are not searched for such mistakes at
  startup: request each page once in a test.
* **The name without the hash** (`/static/css/site.css`) answers too, with `Cache-Control: no-cache`: the browser asks each time
  and gets a 304 if nothing changed. References that cannot carry a hash depend on this; it is slower, but never stale.
* An address with an old hash is a 404. During a rolling deployment, a page from one version can therefore miss its files
  if another version answers the second request.
* `GET` and `HEAD` only (405 otherwise). `ETag` and `If-None-Match` work. There are no directory listings, and a request is only ever
  compared with the embedded names, so it cannot reach another file. The Content-Security-Policy is the same as everywhere.
* Files and folders that start with a dot, and names that end in `~`, are not served.
* Everything in the folder is public. It is meant for your own files, not for uploads.

### `url()` in stylesheets

Stylesheets are served as they are; the addresses inside them are not rewritten. A relative reference such as
`url(../dot.png)` works, through the name without the hash. The same holds for `import` in JavaScript. To have such a file
kept for a year, link it from the template instead.

### SVG and HTML

Files that can contain scripts (SVG, HTML, XML) and files of unknown type are sent with `Content-Disposition: attachment`: opened by
themselves they are downloaded, not shown as a page of your site. An SVG still works in `<img>`, where its scripts do not
run. To publish an HTML page, make it a template.

### New files, and editing without rebuilding

Cargo notices an edited file, but not a new one. Projects made with `caravel new` have a `build.rs` for that:

```rust,ignore
fn main() {
    println!("cargo::rerun-if-changed=templates");
    println!("cargo::rerun-if-changed=static");
}
```

`StaticFiles::reload_from` works like the one for templates: debug builds only, known names only. The blog's
`BLOG_RELOAD_TEMPLATES=true` turns on both.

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

## Sign-in, sign-out and forgotten passwords

`AccountPages` gives every account, staff or not, these pages. You write the templates; the blog's are in
`examples/blog/templates/accounts/`. Design: [ADR-0029](adr/0029-accounts-on-public-pages.md).

```rust,ignore
config.session_cookie_path = "/".into();        // before AdminSite::new: the cookie must reach your pages
// ... site, web ...
let accounts = site.accounts()?;                // the admin's accounts, limits and audit log
let account_pages = AccountPages::new(web.clone(), Arc::new(accounts)).home("/").router()?;
let public = apply_base_layers(Router::new().merge(pages).merge(account_pages));
```

| Path | Template | Besides `csrf_input` it gets |
|---|---|---|
| `/accounts/sign-in` | `accounts/sign_in.html` | `form` (`username`, `password`, `next`), `password_changed`, `can_reset` |
| `/accounts/code` | `accounts/code.html` | `form` (`pending`, `code`, `next`): the second step of two-factor login |
| `/accounts/sign-out` | none | takes only `POST` |
| `/accounts/forgot-password` | `accounts/forgot_password.html` | `form` (`email`), `sent`; only when mail is set up |
| `/accounts/reset-password` | `accounts/reset_password.html` | `form` (`token`, `password`, `password_again`) |

Every form is a `POST` to its own path with `{{ csrf_input }}`; send `pending`, `next` and `token` back in hidden fields. A missing
template stops the server at start-up.

Link to `/accounts/sign-in?next=/posts/3` to bring people back to where they were; anything but a path on this site is ignored. Signing out
is a form, never a link:

```html
<form method="post" action="/accounts/sign-out">{{ csrf_input }}<button>Sign out</button></form>
```

Attempts are limited together with the admin's login, so behind a reverse proxy the limit per address counts all visitors as
one: raise `AdminConfig::login_attempts_per_ip` and limit at the proxy.

### Forgotten passwords

Accounts may have an email address, set in the admin, by the owner (*Email address* in the admin's sidebar) or with
`setemail` on the [command line](cli.md). It is **not verified**, and whoever reads mail at that address can take over the account.

```rust,ignore
let mail = PasswordResetMail::new(mailer, Mailbox::named("Blog", "noreply@example.com")?, "https://www.example.com")?;
let accounts = site.accounts()?.with_password_reset(mail);      // `mailer`: see email.md
```

The last argument is the address of your site; links are made from it and never from the request. A link works once, for an hour. The page
answers the same whether or not an account has the address, and an address can be asked for only as often as a login can fail
(5 times in 15 minutes by default). A mail that cannot be sent is an error in the server's log and nowhere else, so
watch for `a password reset mail was not sent`.

## Public forms

A form that anyone may send needs a limit. The blog calls `caravel_http::RateLimit` with the peer's address before it does
anything else (10 comments a minute, shared through Redis when `--redis-url` is set). Behind a reverse proxy all visitors
share the proxy's address and so one budget; limit there instead, or raise it.

## Not included

Forms with files (the admin and REST do take uploads: [media.md](media.md)), a derive for forms, CSRF tokens for anonymous visitors, compression and range requests for static files,
custom template filters, translations, registration.

The session cookie is `SameSite=Lax`: browsers send it when a visitor follows a link from another site, but not with another site's forms
or scripts. A `GET` handler must therefore never change anything.

The CSRF token is the same for the whole session and appears in the page. If a proxy compresses pages that also repeat
visitors' input, the token's bytes can leak through the response size (BREACH): do not compress HTML with forms.
