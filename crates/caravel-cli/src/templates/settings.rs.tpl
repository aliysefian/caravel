use caravel_cli::settings::{SettingsError, SettingsLoader};
use serde::Deserialize;

/// This project's own settings, read once when the server starts: from `{{name}}.toml` if there is one, and from
/// `{{PREFIX}}_*` environment variables, which win. A misspelt name or a wrong type stops the server with an explanation.
#[derive(Debug, Deserialize)]
pub struct Settings {
    /// The heading of the public page (`{{PREFIX}}_TITLE`).
    #[serde(default = "default_title")]
    pub title: String,
}

fn default_title() -> String {
    "{{name}}".into()
}

impl Settings {
    pub fn load() -> Result<Self, SettingsError> {
        SettingsLoader::new("{{PREFIX}}").optional_file("{{name}}.toml").load()
    }
}
