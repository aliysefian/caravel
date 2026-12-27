//! This application's own settings (`docs/settings.md`): `blog.toml` and `BLOG_*` variables.

use caravel_cli::settings::{SettingsError, SettingsLoader};
use caravel_rest::{DocsAccess, DocsConfig};
use serde::Deserialize;

#[derive(Debug, Default, Deserialize)]
pub struct BlogSettings {
    /// Who may read the API documentation (`BLOG_API_DOCS`).
    #[serde(default)]
    pub api_docs: ApiDocs,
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
        Self::loader().load()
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
