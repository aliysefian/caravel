//! # caravel-auth
//!
//! Identity for Caravel: accounts, sessions, grants, groups, API tokens,
//! password reset tokens and an optional second factor ([ADR-0021](https://github.com/aliysefian/caravel/blob/main/docs/adr/0021-auth-crate.md)).
//!
//! The dependency rule: `caravel-auth` depends downward only (`core`, `http`,
//! `orm`); `caravel-admin` and `caravel-cli` consume it; `caravel-rest` depends
//! on neither `admin` nor `auth` — it keeps reaching identity through the
//! `caravel_http` [`Authenticator`](caravel_http) trait.
//!
//! ## What lives here
//!
//! * [`auth`] — the account and session tables (`admin_users`,
//!   `admin_sessions`), Argon2id password rules and account creation.
//! * [`permissions`] — per-user, per-model grants and [`permissions::load`],
//!   the single seam where effective permissions are assembled (ADR-0020).
//! * [`groups`] — named bundles of grants and their memberships.
//! * [`tokens`] — bearer / API tokens (`auth_tokens`): the table, the storage
//!   and [`tokens::BearerAuthenticator`]. A token acts as its owner: the
//!   owner's grants, groups, `is_staff` and `is_active` are re-read on every
//!   request, and tokens never widen authority.
//! * [`resets`] — single-use password reset tokens (`auth_password_resets`,
//!   M4-07): issued by an administrator, redeemed exactly once.
//! * [`totp`] — the optional second factor (`auth_totp`, M4-06): secrets,
//!   recovery codes, and the state between the two steps of a login.
//! * [`migration`] — the identity tables' migrations. Applied names
//!   (`m2026…_caravel_admin_*`) are persisted in user databases and are final;
//!   they move with this crate unchanged.
//!
//! The cookie/CSRF request glue (`Authed`, `SessionAuthenticator`, the login
//! rate limiting) stays in `caravel-admin`, which owns the `/admin/` surface.
//! The session-or-bearer composite is there too, beside
//! `SessionAuthenticator`: the cookie half is admin's, and a request carrying
//! both a bearer token and a session cookie is rejected (400) rather than
//! guessed (ADR-0021).

pub mod auth;
pub mod groups;
pub mod migration;
pub mod permissions;
pub mod resets;
pub mod tokens;
pub mod totp;

pub use migration::migrations;
