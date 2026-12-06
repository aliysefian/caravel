use caravel_core::FieldKind;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, EntityName, Statement};

use crate::AdminModel;

/// Compare a model's admin metadata with the actual SQLite table and return one
/// message per disagreement (empty = consistent). Intended for application test
/// suites, run after migrations:
///
/// ```ignore
/// assert_eq!(caravel_orm::check_schema::<post::Model>(&db).await.unwrap(), Vec::<String>::new());
/// ```
///
/// Checked: the table exists; every field has a column and vice versa; the
/// declared type fits the field kind; `max_length` equals the declared
/// `VARCHAR(n)` (SQLite does not enforce it, so the declaration is the only
/// place the intent is recorded); nullability; primary key. It reads
/// `PRAGMA table_info` and cannot see `CHECK` constraints or triggers.
pub async fn check_schema<M: AdminModel>(db: &DatabaseConnection) -> Result<Vec<String>, sea_orm::DbErr> {
    let table = M::Entity::default().table_name().to_owned();
    // The name comes from compiled code, but quote it anyway.
    let sql = format!("PRAGMA table_info(\"{}\")", table.replace('"', "\"\""));
    let rows = db.query_all_raw(Statement::from_string(DbBackend::Sqlite, sql)).await?;
    if rows.is_empty() {
        return Ok(vec![format!("table '{table}' does not exist")]);
    }
    struct Col {
        name: String,
        ty: String,
        not_null: bool,
        pk: bool,
    }
    let mut cols = Vec::new();
    for r in &rows {
        cols.push(Col {
            name: r.try_get("", "name")?,
            ty: r.try_get::<String>("", "type")?.to_lowercase(),
            not_null: r.try_get::<i32>("", "notnull")? != 0,
            pk: r.try_get::<i32>("", "pk")? != 0,
        });
    }

    let mut problems = Vec::new();
    for f in M::META.fields {
        let Some(c) = cols.iter().find(|c| c.name == f.name) else {
            problems.push(format!("{}.{}: no such column in the database", M::META.name, f.name));
            continue;
        };
        let at = format!("{}.{}", M::META.name, f.name);
        let declared_len = c
            .ty
            .split_once('(')
            .and_then(|(_, rest)| rest.trim_end_matches(')').split(',').next()?.trim().parse::<usize>().ok());
        let base = c.ty.split('(').next().unwrap_or("").trim();
        match f.kind {
            FieldKind::Integer if !base.contains("int") => {
                problems.push(format!("{at}: integer field but column type is '{}'", c.ty));
            }
            FieldKind::Boolean if !(base.contains("bool") || base.contains("int")) => {
                problems.push(format!("{at}: boolean field but column type is '{}'", c.ty));
            }
            FieldKind::Text if !base.contains("text") => {
                problems.push(format!("{at}: text field but column type is '{}'", c.ty));
            }
            FieldKind::String => {
                if !(base.contains("char") || base.contains("text") || base.contains("string")) {
                    problems.push(format!("{at}: string field but column type is '{}'", c.ty));
                } else if declared_len != f.max_length {
                    problems.push(format!(
                        "{at}: max_length is {:?} in the model but the column is declared '{}'",
                        f.max_length, c.ty
                    ));
                }
            }
            _ => {}
        }
        if !f.primary_key && c.not_null == f.nullable {
            problems.push(format!(
                "{at}: model says {} but the column is {}",
                if f.nullable { "nullable" } else { "required" },
                if c.not_null { "NOT NULL" } else { "nullable" }
            ));
        }
        if f.primary_key != c.pk {
            problems.push(format!("{at}: primary-key mismatch between model and database"));
        }
    }
    for c in &cols {
        if M::META.field(&c.name).is_none() {
            problems.push(format!("{}: database column '{}' has no model field", M::META.name, c.name));
        }
    }
    Ok(problems)
}
