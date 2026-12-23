use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ScaffoldError {
    #[error("invalid project name '{0}': use lowercase letters, digits, '-' and '_', starting with a letter")]
    InvalidName(String),
    #[error("destination '{0}' already exists and is not empty")]
    Exists(PathBuf),
    #[error("cannot locate the Caravel framework sources; pass --framework-path <dir containing crates/>")]
    FrameworkNotFound,
    #[error(
        "'{0}' is not a Caravel project (no Cargo.toml and src/lib.rs); run this from the project directory"
    )]
    NotAProject(PathBuf),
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

/// Create `<project>/src/<name>/` with the Django-style app files. Nothing existing is modified: the caller
/// prints the (four) explicit wiring edits.
pub fn start_app(project: &Path, name: &str, model: Option<&str>) -> Result<StartedApp, ScaffoldError> {
    let valid_slug = name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !RESERVED.contains(&name);
    if !valid_slug {
        return Err(ScaffoldError::InvalidName(name.into()));
    }
    let model = match model {
        Some(m) if is_type_name(m) => m.to_owned(),
        Some(m) => return Err(ScaffoldError::InvalidName(m.into())),
        None => camel_case(name),
    };
    if !project.join("Cargo.toml").is_file() || !project.join("src/lib.rs").is_file() {
        return Err(ScaffoldError::NotAProject(project.to_path_buf()));
    }
    let dest = project.join("src").join(name);
    if dest.exists() {
        return Err(ScaffoldError::Exists(dest));
    }
    let migration_name = format!("m{}_create_{name}", utc_stamp());
    let render = |tpl: &str| {
        tpl.replace("{{slug}}", name)
            .replace("{{Model}}", &model)
            .replace("{{migration_name}}", &migration_name)
    };
    let files: [(&str, &str); 9] = [
        ("mod.rs", include_str!("templates/app/mod.rs.tpl")),
        ("models.rs", include_str!("templates/app/models.rs.tpl")),
        ("migration.rs", include_str!("templates/app/migration.rs.tpl")),
        ("serializers.rs", include_str!("templates/app/serializers.rs.tpl")),
        ("permissions.rs", include_str!("templates/app/permissions.rs.tpl")),
        ("services.rs", include_str!("templates/app/services.rs.tpl")),
        ("views.rs", include_str!("templates/app/views.rs.tpl")),
        ("urls.rs", include_str!("templates/app/urls.rs.tpl")),
        ("admin.rs", include_str!("templates/app/admin.rs.tpl")),
    ];
    std::fs::create_dir_all(&dest)?;
    for (rel, tpl) in files {
        std::fs::write(dest.join(rel), render(tpl))?;
    }
    Ok(StartedApp { dir: dest, slug: name.to_owned(), model, migration_name })
}

/// What `start_app` created, for the instructions the CLI prints.
#[derive(Debug)]
pub struct StartedApp {
    pub dir: PathBuf,
    pub slug: String,
    pub model: String,
    pub migration_name: String,
}

impl StartedApp {
    pub fn instructions(&self) -> String {
        let n = &self.slug;
        format!(
            "Created {dir}.\n\nNothing is active yet. Replace the `startapp:` marker comments with these four lines:\n\
             1. src/lib.rs       // startapp:mod         ->  pub mod {n};\n\
             2. src/migrator.rs  // startapp:migration   ->  m.push(Box::new(crate::{n}::migration::Migration));   (migration '{mig}')\n\
             3. src/lib.rs       // startapp:admin       ->  let site = {n}::admin::register(site, db.clone()).expect(\"unique slugs\");\n\
             4. src/lib.rs       // startapp:rest        ->  .merge({n}::urls::router(db.clone()))\n\
             Then: caravel migrate, and grant users access with `caravel grant --username U --model {n} --actions view,add,change,delete`.",
            dir = self.dir.display(),
            mig = self.migration_name,
        )
    }
}

const RESERVED: [&str; 8] = ["admin", "api", "docs", "migrator", "note", "self", "super", "crate"];

fn is_type_name(s: &str) -> bool {
    s.chars().next().is_some_and(|c| c.is_ascii_uppercase()) && s.chars().all(|c| c.is_ascii_alphanumeric())
}

fn camel_case(slug: &str) -> String {
    slug.split('_')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
        })
        .collect()
}

/// `YYYYMMDD_HHMMSS` in UTC, for migration names.
fn utc_stamp() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rem) = ((secs / 86_400) as i64, secs % 86_400);
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}_{:02}{:02}{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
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

    #[test]
    fn camel_case_and_stamp() {
        assert_eq!(camel_case("blog_posts"), "BlogPosts");
        assert_eq!(camel_case("tickets"), "Tickets");
        let stamp = utc_stamp();
        assert_eq!(stamp.len(), 15);
        assert!(stamp.starts_with("20"));
    }

    #[test]
    fn start_app_validates_and_generates() {
        let tmp = tempfile::tempdir().unwrap();
        for bad in ["", "Bad", "1x", "a-b", "admin", "../x", "a b"] {
            assert!(
                matches!(
                    start_app(tmp.path(), bad, None),
                    Err(ScaffoldError::InvalidName(_)) | Err(ScaffoldError::NotAProject(_))
                ),
                "{bad:?}"
            );
        }
        assert!(matches!(start_app(tmp.path(), "tickets", None), Err(ScaffoldError::NotAProject(_))));
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        std::fs::write(tmp.path().join("Cargo.toml"), "").unwrap();
        std::fs::write(tmp.path().join("src/lib.rs"), "").unwrap();
        assert!(matches!(
            start_app(tmp.path(), "tickets", Some("lower")),
            Err(ScaffoldError::InvalidName(_))
        ));
        let app = start_app(tmp.path(), "tickets", Some("Ticket")).unwrap();
        for f in
            ["mod", "models", "migration", "serializers", "permissions", "services", "views", "urls", "admin"]
        {
            let text = std::fs::read_to_string(app.dir.join(format!("{f}.rs"))).unwrap();
            assert!(!text.contains("{{"), "{f}.rs has an unfilled placeholder");
        }
        let views = std::fs::read_to_string(app.dir.join("views.rs")).unwrap();
        assert!(
            views.contains("TicketResource")
                && views.contains(
                    "use super::serializers::{TicketCreate, TicketPatch, TicketResponse, TicketUpdate};"
                ),
            "{views}"
        );
        let migration = std::fs::read_to_string(app.dir.join("migration.rs")).unwrap();
        assert!(migration.contains(&format!("\"{}\"", app.migration_name)));
        assert!(
            matches!(start_app(tmp.path(), "tickets", None), Err(ScaffoldError::Exists(_))),
            "never overwrites"
        );
    }
}
