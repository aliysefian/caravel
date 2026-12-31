//! This application's own settings (`docs/settings.md`): `blog.toml` and `BLOG_*` variables.

use std::path::PathBuf;
use std::sync::Arc;

use caravel_admin::PasswordResetMail;
use caravel_cli::settings::{Problems, Secret, SettingsError, SettingsLoader};
use caravel_core::mail::{Mailbox, SmtpConfig, SmtpMailer, SmtpSecurity};
use caravel_rest::{DocsAccess, DocsConfig};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct BlogSettings {
    /// Who may read the API documentation (`BLOG_API_DOCS`).
    #[serde(default)]
    pub api_docs: ApiDocs,
    /// Read the page templates and static files from the source tree for every request (`BLOG_RELOAD_TEMPLATES`).
    /// Debug builds only.
    #[serde(default)]
    pub reload_templates: bool,
    /// The directory for uploaded files (`BLOG_MEDIA_DIR`), created by the first upload.
    #[serde(default = "default_media_dir")]
    pub media_dir: PathBuf,
    /// The address visitors use, such as `https://blog.example.com` (`BLOG_PUBLIC_URL`). Links in mails need it.
    #[serde(default)]
    pub public_url: Option<String>,
    /// The mail server for password reset links (`BLOG_SMTP__HOST`, ...). Without it the blog offers no reset by mail.
    #[serde(default)]
    pub smtp: Option<Smtp>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Smtp {
    pub host: String,
    pub port: Option<u16>,
    #[serde(default)]
    pub security: Security,
    pub username: Option<String>,
    pub password: Option<Secret>,
    /// The sender's address.
    pub from: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    #[default]
    Starttls,
    Tls,
    /// For a mail server on this machine only.
    Plaintext,
}

fn default_media_dir() -> PathBuf {
    "media".into()
}

impl Default for BlogSettings {
    fn default() -> Self {
        Self {
            api_docs: ApiDocs::default(),
            reload_templates: false,
            media_dir: default_media_dir(),
            public_url: None,
            smtp: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApiDocs {
    Off,
    Public,
    #[default]
    Authenticated,
    Admin,
}

impl BlogSettings {
    pub fn load() -> Result<Self, SettingsError> {
        Self::loader().load_with(Self::check)
    }

    /// The rules that concern more than one setting.
    pub fn check(&self, problems: &mut Problems) {
        if self.reload_templates && !cfg!(debug_assertions) {
            problems.add("reload_templates", "only available in debug builds");
        }
        if let Err(e) = self.reset_mail() {
            problems.add("smtp", e);
        }
    }

    /// `None` without a mail server. The error says what is wrong and contains no secret.
    pub fn reset_mail(&self) -> Result<Option<PasswordResetMail>, String> {
        let Some(smtp) = &self.smtp else { return Ok(None) };
        let public_url = self.public_url.as_deref().ok_or("reset links need public_url as well")?;
        let security = match smtp.security {
            Security::Starttls => SmtpSecurity::StartTls,
            Security::Tls => SmtpSecurity::ImplicitTls,
            Security::Plaintext => SmtpSecurity::PlaintextLoopback,
        };
        let mut config = SmtpConfig::new(&smtp.host, security);
        if let Some(port) = smtp.port {
            config = config.port(port);
        }
        config = match (&smtp.username, &smtp.password) {
            (Some(username), Some(password)) => config.credentials(username, password.expose()),
            (None, None) => config,
            _ => return Err("set both username and password, or neither".into()),
        };
        let mailer = SmtpMailer::new(config).map_err(|e| e.to_string())?;
        let from = Mailbox::named("Blog", &smtp.from).map_err(|e| format!("from: {e}"))?;
        PasswordResetMail::new(Arc::new(mailer), from, public_url).map(Some).map_err(|e| e.to_string())
    }

    /// The rules without the loading, so that tests can supply their own environment and file.
    pub fn loader() -> SettingsLoader {
        SettingsLoader::new("BLOG")
            .optional_file("blog.toml")
            // Names the binary to run for the e2e and client scripts, which pass their environment on.
            .ignore_var("BLOG_BIN")
    }
}

impl ApiDocs {
    pub fn config(self) -> DocsConfig {
        let access = match self {
            Self::Off => return DocsConfig::disabled(),
            Self::Public => DocsAccess::Public,
            Self::Authenticated => DocsAccess::Authenticated,
            Self::Admin => DocsAccess::Admin,
        };
        DocsConfig { access, ..DocsConfig::default() }
    }
}
