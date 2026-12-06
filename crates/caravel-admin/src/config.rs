use std::time::Duration;

#[derive(Debug, Clone)]
pub struct AdminConfig {
    /// Set the `Secure` cookie attribute. Must be true whenever the admin is
    /// reached over HTTPS (i.e. behind a TLS-terminating proxy).
    pub secure_cookies: bool,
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
}

impl Default for AdminConfig {
    fn default() -> Self {
        Self {
            secure_cookies: false,
            trusted_origins: vec![],
            session_idle_timeout: Duration::from_secs(2 * 60 * 60),
            session_max_age: Duration::from_secs(12 * 60 * 60),
            login_attempts_per_ip: 20,
            login_attempts_per_user: 5,
            login_window: Duration::from_secs(15 * 60),
        }
    }
}
