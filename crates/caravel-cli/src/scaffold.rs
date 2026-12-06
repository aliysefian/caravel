use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum ScaffoldError {
    #[error("invalid project name '{0}': use lowercase letters, digits, '-' and '_', starting with a letter")]
    InvalidName(String),
    #[error("destination '{0}' already exists and is not empty")]
    Exists(PathBuf),
    #[error("cannot locate the Caravel framework sources; pass --framework-path <dir containing crates/>")]
    FrameworkNotFound,
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

/// Where the framework crates live. Caravel is not published to crates.io
/// yet, so generated projects use path dependencies.
pub fn default_framework_path() -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().ok()?;
    p.join("crates/caravel-core").is_dir().then_some(p)
}

/// Create `<parent>/<name>` containing a working project (one `Note` model).
pub fn new_project(
    parent: &Path,
    name: &str,
    framework_path: Option<&Path>,
) -> Result<PathBuf, ScaffoldError> {
    let valid = name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if !valid {
        return Err(ScaffoldError::InvalidName(name.into()));
    }
    let framework = match framework_path {
        Some(p) => p.canonicalize()?,
        None => default_framework_path().ok_or(ScaffoldError::FrameworkNotFound)?,
    };
    if !framework.join("crates/caravel-core").is_dir() {
        return Err(ScaffoldError::FrameworkNotFound);
    }
    let dest = parent.join(name);
    if dest.exists() && std::fs::read_dir(&dest)?.next().is_some() {
        return Err(ScaffoldError::Exists(dest));
    }
    let crate_name = name.replace('-', "_");
    let render = |tpl: &str| {
        tpl.replace("{{name}}", name)
            .replace("{{crate_name}}", &crate_name)
            .replace("{{framework_path}}", &framework.display().to_string())
    };
    let files: [(&str, &str); 7] = [
        ("Cargo.toml", include_str!("templates/Cargo.toml.tpl")),
        (".gitignore", include_str!("templates/gitignore.tpl")),
        ("src/main.rs", include_str!("templates/main.rs.tpl")),
        ("src/lib.rs", include_str!("templates/lib.rs.tpl")),
        ("src/note.rs", include_str!("templates/note.rs.tpl")),
        ("src/migrator.rs", include_str!("templates/migrator.rs.tpl")),
        ("src/migrator/m0001_create_note.rs", include_str!("templates/m0001_create_note.rs.tpl")),
    ];
    for (rel, tpl) in files {
        let path = dest.join(rel);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, render(tpl))?;
    }
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_names_and_existing_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        for bad in ["", "Bad", "1abc", "a b", "../x", "a/b"] {
            assert!(
                matches!(new_project(tmp.path(), bad, None), Err(ScaffoldError::InvalidName(_))),
                "{bad:?}"
            );
        }
        std::fs::create_dir(tmp.path().join("taken")).unwrap();
        std::fs::write(tmp.path().join("taken/x"), "").unwrap();
        assert!(matches!(new_project(tmp.path(), "taken", None), Err(ScaffoldError::Exists(_))));
    }

    #[test]
    fn generates_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = new_project(tmp.path(), "my-site", None).unwrap();
        let cargo = std::fs::read_to_string(dest.join("Cargo.toml")).unwrap();
        assert!(cargo.contains("name = \"my-site\""));
        assert!(!cargo.contains("{{"));
        let main = std::fs::read_to_string(dest.join("src/main.rs")).unwrap();
        assert!(main.contains("my_site::App"));
        assert!(dest.join("src/migrator/m0001_create_note.rs").is_file());
    }
}
