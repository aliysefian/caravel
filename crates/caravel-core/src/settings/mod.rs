//! Typed application settings, loaded once at startup.
//!
//! An application describes its settings as a plain serde struct and loads it with a
//! [`SettingsLoader`] from an optional TOML file and the environment. Every problem that can be found is
//! reported in one [`SettingsError`], naming the setting and where its value came from, and **never the
//! value itself**: any of them may be a secret in the wrong place.
//!
//! ```
//! use caravel_core::settings::{Problems, Secret, SettingsLoader};
//!
//! #[derive(serde::Deserialize)]
//! struct Settings {
//!     #[serde(default = "default_title")]
//!     title: String,
//!     smtp: Smtp,
//! }
//!
//! #[derive(serde::Deserialize)]
//! struct Smtp {
//!     host: String,
//!     #[serde(default = "default_port")]
//!     port: u16,
//!     password: Option<Secret>,
//! }
//!
//! fn default_title() -> String { "My shop".into() }
//! fn default_port() -> u16 { 587 }
//!
//! impl Settings {
//!     fn check(&self, problems: &mut Problems) {
//!         if self.smtp.host.is_empty() {
//!             problems.add("smtp.host", "must not be empty");
//!         }
//!     }
//! }
//!
//! // `environment` replaces the process environment, which is what tests want.
//! let settings: Settings = SettingsLoader::new("SHOP")
//!     .optional_file("shop.toml")
//!     .environment([("SHOP_SMTP__HOST", "mail.example.com"), ("SHOP_SMTP__PASSWORD", "hunter2")])
//!     .load_with(Settings::check)?;
//! assert_eq!(settings.smtp.host, "mail.example.com");
//! assert_eq!(settings.smtp.port, 587);
//! assert_eq!(format!("{:?}", settings.smtp.password), "Some(Secret(***))");
//! # Ok::<(), caravel_core::settings::SettingsError>(())
//! ```
//!
//! The rules (precedence, variable names, conversions) are in `docs/settings.md`.

mod de;
mod secret;

use std::ffi::OsString;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;

use de::{EnvNode, Resolver};
pub use secret::Secret;

/// Largest settings file that is read.
pub const MAX_SETTINGS_FILE_BYTES: u64 = 256 * 1024;

/// Problems kept in one [`SettingsError`]; more than this helps nobody.
const MAX_PROBLEMS: usize = 100;
/// Deepest `A__B__C` nesting accepted in a variable name.
const MAX_ENV_DEPTH: usize = 32;

/// Loads an application's settings struct. See the [module documentation](self).
pub struct SettingsLoader {
    prefix: String,
    file: Option<PathBuf>,
    optional_file: Option<PathBuf>,
    ignored: Vec<String>,
    environment: Option<Vec<(OsString, OsString)>>,
}

/// Prints the prefix only: an injected environment may hold secrets.
impl fmt::Debug for SettingsLoader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SettingsLoader").field("prefix", &self.prefix).finish_non_exhaustive()
    }
}

impl SettingsLoader {
    /// `prefix` is the application's own environment prefix without the trailing underscore: with
    /// `"SHOP"`, the field `smtp.host` is read from `SHOP_SMTP__HOST`. Upper-case letters, digits and
    /// single underscores; `CARAVEL` is reserved for the framework. An invalid prefix is reported by
    /// [`SettingsLoader::load`].
    pub fn new(prefix: impl Into<String>) -> Self {
        Self { prefix: prefix.into(), file: None, optional_file: None, ignored: vec![], environment: None }
    }

    /// Read this file. It must exist. Use it for a path the operator typed, such as a command-line
    /// argument; it takes precedence over `<PREFIX>_SETTINGS_FILE` and [`SettingsLoader::optional_file`].
    pub fn file(mut self, path: impl Into<PathBuf>) -> Self {
        self.file = Some(path.into());
        self
    }

    /// Read this file if it exists, unless `<PREFIX>_SETTINGS_FILE` names another one (which must exist).
    pub fn optional_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.optional_file = Some(path.into());
        self
    }

    /// Accept (and ignore) a variable that carries the prefix but is not a setting, such as one read by
    /// a wrapper script. Without this, unknown variables with the prefix are errors.
    pub fn ignore_var(mut self, name: impl Into<String>) -> Self {
        self.ignored.push(name.into());
        self
    }

    /// Use these variables instead of the process environment.
    pub fn environment<K, V>(mut self, vars: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: Into<OsString>,
        V: Into<OsString>,
    {
        self.environment = Some(vars.into_iter().map(|(k, v)| (k.into(), v.into())).collect());
        self
    }

    /// Load the settings without an extra validation step.
    pub fn load<T: DeserializeOwned>(self) -> Result<T, SettingsError> {
        self.load_with(|_, _| {})
    }

    /// Load the settings, then let `validate` report what the types cannot express. It runs when every
    /// setting has a usable value, and what it reports is returned together with any unknown settings.
    pub fn load_with<T: DeserializeOwned>(
        self,
        validate: impl FnOnce(&T, &mut Problems),
    ) -> Result<T, SettingsError> {
        if let Some(message) = prefix_problem(&self.prefix) {
            return Err(SettingsError {
                problems: vec![SettingsProblem { setting: None, source: SettingSource::Unset, message }],
                incomplete: true,
            });
        }
        let vars = self.environment.unwrap_or_else(|| std::env::vars_os().collect());
        let file_var = format!("{}_SETTINGS_FILE", self.prefix);
        let mut problems = vec![];
        let mut env = EnvNode::default();
        let mut file_from_env = None;
        for (name, value) in vars {
            let Some(rest) = strip_prefix(&name, &self.prefix) else { continue };
            let Some(name) = name.to_str() else {
                let shown = clean(&name.to_string_lossy());
                problems.push(SettingsProblem {
                    setting: None,
                    source: SettingSource::Env(shown),
                    message: "the name of this variable is not valid UTF-8".into(),
                });
                continue;
            };
            if name == file_var {
                file_from_env = Some(PathBuf::from(value));
            } else if !self.ignored.iter().any(|i| i == name) && !env.insert(name, rest, value) {
                problems.push(SettingsProblem {
                    setting: None,
                    source: SettingSource::Env(clean(name)),
                    message: format!(
                        "unknown setting: names are `{}_FIELD` or `{}_SECTION__FIELD`, in upper-case \
                         letters, digits and underscores",
                        self.prefix, self.prefix
                    ),
                });
            }
        }

        let (path, required) = match (self.file, file_from_env, self.optional_file) {
            (Some(path), ..) | (None, Some(path), _) => (Some(path), true),
            (None, None, path) => (path, false),
        };
        let mut file_failed = false;
        let mut text = None;
        if let Some(path) = &path {
            match read_file(path, required) {
                Ok(content) => text = content,
                Err(message) => {
                    file_failed = true;
                    problems.push(SettingsProblem {
                        setting: None,
                        source: SettingSource::File { path: path.clone(), line: None },
                        message,
                    });
                }
            }
        }
        let table = match text.as_deref().map(toml::de::DeTable::parse) {
            None => None,
            Some(Ok(table)) => Some(table),
            Some(Err(error)) => {
                file_failed = true;
                let (line, message) = syntax_problem(&error, text.as_deref().unwrap_or_default());
                problems.push(SettingsProblem {
                    setting: None,
                    source: SettingSource::File { path: path.clone().unwrap_or_default(), line },
                    message,
                });
                None
            }
        };

        let resolver = Resolver::new(
            &self.prefix,
            path.as_deref().unwrap_or(Path::new("")),
            text.as_deref().unwrap_or_default(),
            table.as_ref().map(|t| t.get_ref()),
            &env,
        );
        let (value, mut found, mut incomplete) = resolver.run::<T>();
        if file_failed {
            // Everything the file would have provided looks missing: only the variables were checked.
            found.retain(|p| matches!(p.source, SettingSource::Env(_)));
            incomplete = true;
        } else if let Some(value) = &value {
            let mut reported = Problems::default();
            validate(value, &mut reported);
            for (setting, message) in reported.items {
                let source = resolver.source_of(&setting);
                found.push(SettingsProblem { setting: Some(setting), source, message });
            }
        }
        found.sort_by(|a, b| a.setting.cmp(&b.setting));
        problems.extend(found);
        if problems.len() > MAX_PROBLEMS {
            problems.truncate(MAX_PROBLEMS);
            incomplete = true;
        }
        match value {
            Some(value) if problems.is_empty() => Ok(value),
            _ => Err(SettingsError { problems, incomplete }),
        }
    }
}

/// Collects what a validation function finds. See [`SettingsLoader::load_with`].
#[derive(Debug, Default)]
pub struct Problems {
    items: Vec<(String, String)>,
}

impl Problems {
    /// Report a problem with the setting at `setting` (its path in the file, such as `smtp.port`). The
    /// source is looked up. The message is shown as is: describe the rule, do not quote the value.
    pub fn add(&mut self, setting: impl Into<String>, message: impl Into<String>) {
        self.items.push((setting.into(), message.into()));
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// Where a setting's value came from.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SettingSource {
    /// This environment variable.
    Env(String),
    /// The settings file, and the line (from 1) when it is known.
    File { path: PathBuf, line: Option<usize> },
    /// Nowhere: the setting is missing, or has its default.
    Unset,
}

impl fmt::Display for SettingSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Env(name) => write!(f, "environment variable {name}"),
            Self::File { path, line } => {
                write!(f, "{}", clean(&path.to_string_lossy()))?;
                line.map_or(Ok(()), |line| write!(f, " line {line}"))
            }
            Self::Unset => f.write_str("not set"),
        }
    }
}

/// One thing that is wrong. No part of it contains a setting's value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsProblem {
    setting: Option<String>,
    source: SettingSource,
    message: String,
}

impl SettingsProblem {
    /// Path of the setting (`smtp.port`), or `None` when the problem is not about one (an unreadable file).
    pub fn setting(&self) -> Option<&str> {
        self.setting.as_deref()
    }

    pub fn source(&self) -> &SettingSource {
        &self.source
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for SettingsProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(setting) = &self.setting {
            write!(f, "{setting}: ")?;
        }
        f.write_str(&self.message)?;
        match &self.source {
            SettingSource::Unset => Ok(()),
            source => write!(f, " ({source})"),
        }
    }
}

/// Everything found wrong with the settings. `Display` prints one line per problem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsError {
    problems: Vec<SettingsProblem>,
    incomplete: bool,
}

impl SettingsError {
    pub fn problems(&self) -> &[SettingsProblem] {
        &self.problems
    }

    /// Whether some settings could not be checked because of the problems listed, so that fixing these
    /// may reveal more (an unparsable file, for example).
    pub fn is_incomplete(&self) -> bool {
        self.incomplete
    }
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let n = self.problems.len();
        write!(f, "invalid settings ({n} problem{})", if n == 1 { "" } else { "s" })?;
        for problem in &self.problems {
            write!(f, "\n  - {problem}")?;
        }
        if self.incomplete {
            f.write_str("\n  other settings could not be checked until this is fixed")?;
        }
        Ok(())
    }
}

impl std::error::Error for SettingsError {}

fn prefix_problem(prefix: &str) -> Option<String> {
    let valid = prefix.starts_with(|c: char| c.is_ascii_uppercase())
        && prefix.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && !prefix.contains("__")
        && !prefix.ends_with('_');
    if !valid {
        Some(
            "the application's environment prefix must be upper-case letters, digits and single \
              underscores, without a trailing underscore"
                .into(),
        )
    } else if prefix == "CARAVEL" || prefix.starts_with("CARAVEL_") {
        Some("the environment prefix CARAVEL is reserved for the framework's own variables".into())
    } else {
        None
    }
}

/// What follows `<PREFIX>_`, as text when it is UTF-8. `None`: not the application's variable.
fn strip_prefix<'a>(name: &'a OsString, prefix: &str) -> Option<&'a str> {
    let rest = name.as_encoded_bytes().strip_prefix(prefix.as_bytes())?.strip_prefix(b"_")?;
    Some(std::str::from_utf8(rest).unwrap_or_default())
}

/// `Ok(None)`: the file is absent and may be.
fn read_file(path: &Path, required: bool) -> Result<Option<String>, String> {
    let failed = |e: std::io::Error| format!("cannot read the settings file: {e}");
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // A dangling symlink is a broken deployment, not an absent file.
            if !required && std::fs::symlink_metadata(path).is_err() {
                return Ok(None);
            }
            return Err("the settings file does not exist".into());
        }
        Err(e) => return Err(failed(e)),
    };
    // Also keeps a FIFO from blocking startup forever.
    if !metadata.is_file() {
        return Err(if metadata.is_dir() {
            "the settings file is a directory".into()
        } else {
            "the settings file is not a regular file".into()
        });
    }
    let mut bytes = vec![];
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_SETTINGS_FILE_BYTES + 1).read_to_end(&mut bytes))
        .map_err(failed)?;
    if bytes.len() as u64 > MAX_SETTINGS_FILE_BYTES {
        return Err(format!("the settings file is larger than {} KiB", MAX_SETTINGS_FILE_BYTES / 1024));
    }
    String::from_utf8(bytes).map(Some).map_err(|_| "the settings file is not valid UTF-8".into())
}

/// Position and a fixed text. The parser's own rendering quotes the offending line, which may well be
/// `password = hunter2` with the quotes forgotten.
fn syntax_problem(error: &toml::de::Error, text: &str) -> (Option<usize>, String) {
    let what = match error.message() {
        "duplicate key" => "the same key is set twice",
        _ => "not valid TOML",
    };
    let Some(span) = error.span() else { return (None, what.into()) };
    let before = &text.as_bytes()[..span.start.min(text.len())];
    let line = before.iter().filter(|b| **b == b'\n').count() + 1;
    let column = before.iter().rev().take_while(|b| **b != b'\n').count() + 1;
    let message = format!("{what} at column {column}; the line is not shown because it may hold a secret");
    (Some(line), message)
}

/// Names come from files and the environment: keep them on one line and of a sensible length.
fn clean(name: &str) -> String {
    let mut out: String = name.chars().take(200).flat_map(char::escape_debug).collect();
    if name.chars().nth(200).is_some() {
        out.push('…');
    }
    out
}
