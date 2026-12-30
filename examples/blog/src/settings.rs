//! This application's own settings (`docs/settings.md`): `blog.toml` and `BLOG_*` variables.

use std::path::PathBuf;

use caravel_cli::settings::{Problems, SettingsError, SettingsLoader};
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
}

fn default_media_dir() -> PathBuf {
    "media".into()
}

impl Default for BlogSettings {
    fn default() -> Self {
        Self { api_docs: ApiDocs::default(), reload_templates: false, media_dir: default_media_dir() }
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

    fn check(&self, problems: &mut Problems) {
        if self.reload_templates && !cfg!(debug_assertions) {
            problems.add("reload_templates", "only available in debug builds");
        }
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
