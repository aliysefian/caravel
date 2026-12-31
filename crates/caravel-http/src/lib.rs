//! HTTP-level building blocks. Knows about Axum and `caravel-core`, nothing
//! about the database or the admin.

mod accounts;
pub mod cache;
mod conditional;
mod error;
mod layers;
pub mod media;
mod origin;
mod rate_limit;
mod redis_connection;
mod redis_limiter;
mod security;
mod serve;
mod token;

pub use accounts::{Accounts, PasswordResetError, SignIn};
pub use conditional::if_none_match;
pub use error::{ApiError, ApiJson};
pub use layers::{
    BODY_LIMIT_BYTES, REQUEST_TIMEOUT, UPLOAD_TIMEOUT, UploadRoutes, apply_base_layers,
    apply_base_layers_with_uploads, security_headers,
};
pub use origin::{is_cross_site, origin_allowed};
pub use rate_limit::{RateLimit, RateLimiter};
pub use redis_limiter::RedisRateLimiter;
pub use security::{AuditEvent, AuditSink, Authenticator, Principal};
pub use serve::{BindError, check_bind_policy, serve, serve_listener};
pub use token::{ct_eq, random_token};
