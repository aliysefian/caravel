use std::time::Duration;

#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct AdminConfig {
    /// Set the `Secure` cookie attribute. Must be true whenever the admin is
    /// reached over HTTPS (i.e. behind a TLS-terminating proxy).
    pub secure_cookies: bool,
    /// `Path` attribute of the session cookie. `/admin` (default) keeps the cookie away from every other
    /// route. An application that serves a REST API next to the admin and wants it to accept the same
    /// session must widen this to a prefix covering both (e.g. `/`); see docs/rest-framework.md. Public sign-in
    /// pages ([`AdminSite::accounts`](crate::AdminSite::accounts)) need `/`.
    pub session_cookie_path: String,
    /// Extra `Origin` values (e.g. `https://admin.example.com`) accepted for
    /// state-changing requests, for deployments where the proxy rewrites `Host`.
    pub trusted_origins: Vec<String>,
    /// Session expires after this much inactivity.
    pub session_idle_timeout: Duration,
    /// Session expires this long after login regardless of activity.
    pub session_max_age: Duration,
    /// Login attempts allowed per client address per window.
    pub login_attempts_per_ip: usize,
    /// Login attempts allowed per username per window.
    pub login_attempts_per_user: usize,
    pub login_window: Duration,
    /// Share the login rate limits between instances through Redis (`redis://host:6379/0`). `None` keeps
    /// them in this process's memory. If Redis is unreachable at run time the limiter degrades to the
    /// per-process one, with a warning.
    pub redis_url: Option<String>,
    /// Namespace for this application's Redis keys, so several apps can share one Redis.
    pub redis_prefix: String,
    /// Queue-name prefix for this application's background jobs, matching
    /// `caravel worker --queue-namespace`. The jobs dashboard (ADR-0023) reads the
    /// queue keys under this namespace, so it must be the namespace the workers use.
    pub queue_namespace: String,
    /// The name authenticator apps show for this site's two-factor codes, next to the username.
    pub totp_issuer: String,
}

impl Default for AdminConfig {
    fn default() -> Self {
        Self {
            secure_cookies: false,
            session_cookie_path: "/admin".to_owned(),
            trusted_origins: vec![],
            session_idle_timeout: Duration::from_secs(2 * 60 * 60),
            session_max_age: Duration::from_secs(12 * 60 * 60),
            login_attempts_per_ip: 20,
            login_attempts_per_user: 5,
            login_window: Duration::from_secs(15 * 60),
            redis_url: None,
            redis_prefix: "caravel".to_owned(),
            queue_namespace: "caravel".to_owned(),
            totp_issuer: "Caravel".to_owned(),
        }
    }
}
