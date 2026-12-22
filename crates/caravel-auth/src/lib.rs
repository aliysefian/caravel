//! # caravel-auth
//!
//! Identity for Caravel: accounts, sessions, grants, groups, API tokens and TOTP
//! ([ADR-0021](https://github.com/aliysefian/caravel/blob/main/docs/adr/0021-auth-crate.md)).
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
//! * [`migration`] — the identity tables' migrations. Applied names
//!   (`m2026…_caravel_admin_*`) are persisted in user databases and are final;
//!   they move with this crate unchanged.
//!
//! The cookie/CSRF request glue (`Authed`, `SessionAuthenticator`, the login
//! rate limiting) stays in `caravel-admin`, which owns the `/admin/` surface;
//! token and TOTP authenticators join this crate in M4-04/M4-06.

pub mod auth;
pub mod groups;
pub mod migration;
pub mod permissions;

pub use migration::migrations;
