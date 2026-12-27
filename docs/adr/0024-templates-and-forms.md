# ADR-0024: Templates and forms outside the admin

**Status:** Accepted (2026-12-27; proposed 2026-12-13). Gates tasks M5-01…M5-04 in [docs/tasks.md](../tasks.md). Also listed under M4 in the
roadmap because it adds a crate and must be decided together with ADR-0021.

## Context

Caravel renders nothing but the embedded admin and Swagger UI; applications that want a public HTML page write raw Axum
handlers and their own escaping, CSRF and error rendering. Django's answer (templates + forms + CSRF middleware) is the
part of "full-stack" most visibly missing ([feats.md](../../feats.md)).

Requirements inherited from the rest of the framework: output escaping on by default; templates embedded in the binary
(no file lookups at runtime, ADR-0007); template errors must never reach the client (`ApiError::Internal` carries no
detail); forms must reuse `ValidationErrors` so one validation vocabulary covers admin, REST and pages (ADR-0015); CSRF
must reuse the session's token and `Origin` check (ADR-0006); responses must pass through the base layers and CSP.

## Decision (proposed)

### Engine: MiniJinja, embedded

`minijinja` with autoescape for `.html`, templates embedded via `rust-embed` from `templates/` at build time and
reloaded from disk only in debug builds behind `--reload-templates`. Jinja syntax is the closest thing to Django
templates, which is the familiarity this framework trades on; the runtime cost of a non-compiled engine is acceptable for
server-rendered pages and keeps hot reload possible. Askama (compile-time, typed) was the alternative; see below.

### A tenth crate: `caravel-web`

```
caravel-web → core, http          (minijinja, rust-embed)
```

It owns `Templates` (engine + embedded sources), a `Page` responder (renders with the request's CSRF token and the
current `Principal` in context, sets `Content-Type`, inherits the base layers and CSP; render errors become 500 with
no detail and a `tracing` event), and the `Form` machinery. It depends on neither `admin`, `auth` nor `rest`; identity
arrives through `caravel_http::Principal`. The admin UI is unaffected and stays React.

### Forms

A `Form` is a plain struct with `FromForm` (hand-written in the first version, consistent with ADR-0016: no derive until
the pattern is proven) that parses `application/x-www-form-urlencoded` or multipart with the existing body limits,
validates through the model's rules or custom code into `ValidationErrors`, and re-renders with per-field errors and the
submitted values. CSRF: the hidden field must match the session token and the `Origin` check applies, exactly as for
JSON. File uploads are out of scope for the first version.

### The blog gets a front end

`examples/blog` gains a public index, a post page and a comment form, so the tests cover a real page: XSS probes in post
bodies, a missing CSRF field, an oversized body, a template that fails to render, and the CSP header on page responses.

## Alternatives considered

* **Askama.** Compile-time checked templates fit the "typed" ethos, but require a rebuild per template edit, and its syntax
  diverges from Jinja where Django users look first. Could be offered later as an alternative `Templates` backend.
* **Tera.** Jinja-like too. MiniJinja is smaller, embeds cleanly without filesystem loaders, and is written by the
  author of Jinja2, so its semantics track the original. Either would work; this is a taste decision open for review.
* **No templates, JSON + a JS framework only.** That is what exists today and what the gap list criticizes.
* **Put templates in `caravel-http`.** Rejected: `http` is the thin shared layer every crate depends on; an engine
  there would reach REST-only applications too.

## Consequences

* Ten framework crates (with ADR-0021); AGENTS.md and ADR-0001 amended.
* A new kind of client input (form bodies, multipart later) → hostile-case tests in `examples/blog/tests/security.rs`.
* Static files (M5-04), email (M5-05) and i18n (M5-08) build on this crate; each still needs its own task and, for i18n,
  its own ADR.

## Amendments (implementation, 2026-12-27)

* Reloading templates from disk is `Templates::reload_from`, which the application calls (the blog has a setting for it), instead of
  a `--reload-templates` flag: the `runserver` arguments are a frozen public type. Release builds do not contain that code.
* Forms are urlencoded only; multipart is a 415.
* The body's token is handed to the `Authenticator` as `X-CSRF-Token`, so there is one CSRF authority. Anonymous forms have no
  token and are refused by `Origin`/`Sec-Fetch-Site`. On pages an expired session is an anonymous visitor, not a 401.
