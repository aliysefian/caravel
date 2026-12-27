use std::borrow::Cow;
use std::sync::Arc;

use minijinja::{AutoEscape, Environment, UndefinedBehavior, Value};
use rust_embed::RustEmbed;

/// Why a set of templates could not be loaded. A startup error: it may quote the template, never a value.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TemplateError {
    #[error("{0:?} is in the template folder but is not an .html file")]
    NotHtml(String),
    #[error("template {0:?} is not valid UTF-8")]
    NotUtf8(String),
    #[error("{0}")]
    Syntax(String),
    #[error("cannot read template {name:?} from disk: {reason}")]
    Read { name: String, reason: String },
    #[error("reading templates from disk is only available in debug builds")]
    ReloadUnavailable,
}

/// The application's HTML templates, parsed once at startup. Cheap to clone.
///
/// Every value is HTML-escaped unless the template itself says `|safe`, and using an undefined variable fails the
/// render instead of printing nothing. A name is only ever looked up among the loaded templates, never on disk.
#[derive(Clone)]
pub struct Templates(Arc<Inner>);

struct Inner {
    env: Environment<'static>,
    #[cfg(debug_assertions)]
    reload_from: Option<std::path::PathBuf>,
}

/// The render failed; the reason has been logged and must not reach the client.
pub(crate) struct RenderFailed;

impl Templates {
    /// The files a `RustEmbed` type embeds at build time, named by their path below its folder.
    ///
    /// ```ignore
    /// #[derive(caravel_web::rust_embed::RustEmbed)]
    /// #[crate_path = "caravel_web::rust_embed"]
    /// #[folder = "templates/"]
    /// struct Html;
    ///
    /// let templates = Templates::embedded::<Html>()?;
    /// ```
    pub fn embedded<E: RustEmbed>() -> Result<Self, TemplateError> {
        let mut sources = vec![];
        for name in E::iter() {
            let Some(file) = E::get(&name) else { continue };
            let source = String::from_utf8(file.data.into_owned())
                .map_err(|_| TemplateError::NotUtf8(name.to_string()))?;
            sources.push((name, Cow::Owned(source)));
        }
        Self::build(sources)
    }

    /// `(name, source)` pairs, for tests and applications small enough to keep templates in code.
    pub fn from_sources(
        sources: impl IntoIterator<Item = (&'static str, &'static str)>,
    ) -> Result<Self, TemplateError> {
        Self::build(sources.into_iter().map(|(n, s)| (Cow::Borrowed(n), Cow::Borrowed(s))))
    }

    /// Development only: read the templates from `dir` again for every page, so edits show without a rebuild.
    ///
    /// Only the names already loaded are read, so a new file still needs a rebuild and no other file can be reached.
    /// In a build without debug assertions the code that reads the disk does not exist and this returns
    /// [`TemplateError::ReloadUnavailable`].
    pub fn reload_from(self, dir: impl Into<std::path::PathBuf>) -> Result<Self, TemplateError> {
        #[cfg(debug_assertions)]
        {
            let dir = dir.into();
            let env = self.read_from(&dir)?;
            Ok(Self(Arc::new(Inner { env, reload_from: Some(dir) })))
        }
        #[cfg(not(debug_assertions))]
        {
            let _ = dir;
            Err(TemplateError::ReloadUnavailable)
        }
    }

    fn build(
        sources: impl IntoIterator<Item = (Cow<'static, str>, Cow<'static, str>)>,
    ) -> Result<Self, TemplateError> {
        Ok(Self(Arc::new(Inner {
            env: environment(sources)?,
            #[cfg(debug_assertions)]
            reload_from: None,
        })))
    }

    #[cfg(debug_assertions)]
    fn read_from(&self, dir: &std::path::Path) -> Result<Environment<'static>, TemplateError> {
        let mut sources = vec![];
        for (name, _) in self.0.env.templates() {
            let source = std::fs::read_to_string(dir.join(name))
                .map_err(|e| TemplateError::Read { name: name.to_owned(), reason: e.to_string() })?;
            sources.push((Cow::Owned(name.to_owned()), Cow::Owned(source)));
        }
        environment(sources)
    }

    pub(crate) fn render(&self, name: &str, context: Value) -> Result<String, RenderFailed> {
        #[cfg(debug_assertions)]
        if let Some(dir) = &self.0.reload_from {
            let env = self.read_from(dir).map_err(|error| {
                tracing::error!(template = name, %error, "templates could not be reloaded");
                RenderFailed
            })?;
            return render(&env, name, context);
        }
        render(&self.0.env, name, context)
    }
}

fn environment(
    sources: impl IntoIterator<Item = (Cow<'static, str>, Cow<'static, str>)>,
) -> Result<Environment<'static>, TemplateError> {
    let mut env = Environment::new();
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    env.set_auto_escape_callback(|_| AutoEscape::Html);
    // `{{ debug() }}` prints the whole context, the CSRF token included.
    env.remove_global("debug");
    for (name, source) in sources {
        if !name.ends_with(".html") {
            return Err(TemplateError::NotHtml(name.into_owned()));
        }
        env.add_template_owned(name, source).map_err(|e| TemplateError::Syntax(e.to_string()))?;
    }
    Ok(env)
}

fn render(env: &Environment<'_>, name: &str, context: Value) -> Result<String, RenderFailed> {
    env.get_template(name).and_then(|t| t.render(context)).map_err(|error| {
        // Only the kind and the place. MiniJinja's own message, `Debug` output and error chain can quote values
        // from the context: a visitor's input, or their CSRF token.
        let mut cause = &error;
        while let Some(inner) = std::error::Error::source(cause).and_then(|s| s.downcast_ref()) {
            cause = inner;
        }
        tracing::error!(
            template = name,
            failed_in = cause.name(),
            line = cause.line(),
            reason = %cause.kind(),
            "template failed to render"
        );
        RenderFailed
    })
}
