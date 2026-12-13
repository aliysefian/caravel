//! # caravel-auth
//!
//! Identity for Caravel: accounts, sessions, grants, groups, API tokens and TOTP
//! ([ADR-0021](https://github.com/aliysefian/caravel/blob/main/docs/adr/0021-auth-crate.md)).
//!
//! The dependency rule: `caravel-auth` depends downward only (`core`, `http`,
//! `orm`); `caravel-admin` and `caravel-cli` consume it; `caravel-rest` depends
//! on neither `admin` nor `auth` — it keeps reaching identity through the
//! `caravel_http` [`Authenticator`](caravel_http) trait, which this crate will
//! implement (session and bearer) once the identity code moves out of
//! `caravel-admin` (task M4-02).
//!
//! Until that move lands this crate is a skeleton: the account tables, sessions,
//! grants and groups still live in `caravel-admin`, with their migration names
//! unchanged (applied names are persisted in user databases).
