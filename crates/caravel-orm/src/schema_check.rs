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
/// `PRAGMA table_info` (SQLite) or `information_schema` (PostgreSQL) and cannot see `CHECK` constraints or triggers.
pub async fn check_schema<M: AdminModel>(db: &DatabaseConnection) -> Result<Vec<String>, sea_orm::DbErr> {
    let table = M::Entity::default().table_name().to_owned();
    let cols = introspect(db, &table).await?;
    if cols.is_empty() {
        return Ok(vec![format!("table '{table}' does not exist")]);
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

struct Col {
    name: String,
    /// Lower-cased declared type, e.g. `varchar(200)`, `integer`, `text`, `boolean`.
    ty: String,
    not_null: bool,
    pk: bool,
}

async fn introspect(db: &DatabaseConnection, table: &str) -> Result<Vec<Col>, sea_orm::DbErr> {
    match db.get_database_backend() {
        DbBackend::Postgres => {
            // Names are bound as a parameter; `information_schema` is limited to the current schema.
            let sql = "SELECT c.column_name, c.data_type, c.character_maximum_length, c.is_nullable, \
                EXISTS (SELECT 1 FROM information_schema.table_constraints tc \
                  JOIN information_schema.key_column_usage k ON k.constraint_name = tc.constraint_name \
                   AND k.table_schema = tc.table_schema AND k.table_name = tc.table_name \
                  WHERE tc.constraint_type = 'PRIMARY KEY' AND tc.table_schema = c.table_schema \
                   AND tc.table_name = c.table_name AND k.column_name = c.column_name) AS is_pk \
                FROM information_schema.columns c \
                WHERE c.table_schema = current_schema() AND c.table_name = $1 ORDER BY c.ordinal_position";
            let rows = db
                .query_all_raw(Statement::from_sql_and_values(DbBackend::Postgres, sql, [table.into()]))
                .await?;
            let mut cols = Vec::new();
            for r in &rows {
                let data_type: String = r.try_get("", "data_type")?;
                let len: Option<i32> = r.try_get("", "character_maximum_length")?;
                let ty = match (data_type.as_str(), len) {
                    ("character varying", Some(n)) => format!("varchar({n})"),
                    ("character varying", None) => "varchar".to_owned(),
                    ("character", Some(n)) => format!("char({n})"),
                    (other, _) => other.to_lowercase(),
                };
                cols.push(Col {
                    name: r.try_get("", "column_name")?,
                    ty,
                    not_null: r.try_get::<String>("", "is_nullable")? == "NO",
                    pk: r.try_get("", "is_pk")?,
                });
            }
            Ok(cols)
        }
        _ => {
            // The name comes from compiled code, but quote it anyway.
            let sql = format!("PRAGMA table_info(\"{}\")", table.replace('"', "\"\""));
            let rows = db.query_all_raw(Statement::from_string(DbBackend::Sqlite, sql)).await?;
            let mut cols = Vec::new();
            for r in &rows {
                cols.push(Col {
                    name: r.try_get("", "name")?,
                    ty: r.try_get::<String>("", "type")?.to_lowercase(),
                    not_null: r.try_get::<i32>("", "notnull")? != 0,
                    pk: r.try_get::<i32>("", "pk")? != 0,
                });
            }
            Ok(cols)
        }
    }
}
