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
/// place the intent is recorded); nullability; primary key; declared foreign
/// keys and unique indexes. It cannot see `CHECK` constraints or triggers.
pub async fn check_schema<M: AdminModel>(db: &DatabaseConnection) -> Result<Vec<String>, sea_orm::DbErr> {
    let table = M::Entity::default().table_name().to_owned();
    let Some(schema) = inspect_table(db, &table).await? else {
        return Ok(vec![format!("table '{table}' does not exist")]);
    };
    let cols = &schema.columns;

    let mut problems = Vec::new();
    for f in M::META.fields {
        let Some(c) = cols.iter().find(|c| c.name == f.name) else {
            problems.push(format!("{}.{}: no such column in the database", M::META.name, f.name));
            continue;
        };
        let at = format!("{}.{}", M::META.name, f.name);
        let declared_len = c
            .declared_type
            .split_once('(')
            .and_then(|(_, rest)| rest.trim_end_matches(')').split(',').next()?.trim().parse::<usize>().ok());
        let base = c.declared_type.split('(').next().unwrap_or("").trim();
        match f.kind {
            FieldKind::Integer if !base.contains("int") => {
                problems.push(format!("{at}: integer field but column type is '{}'", c.declared_type));
            }
            FieldKind::Boolean if !(base.contains("bool") || base.contains("int")) => {
                problems.push(format!("{at}: boolean field but column type is '{}'", c.declared_type));
            }
            FieldKind::Text if !base.contains("text") => {
                problems.push(format!("{at}: text field but column type is '{}'", c.declared_type));
            }
            FieldKind::String => {
                if !(base.contains("char") || base.contains("text") || base.contains("string")) {
                    problems.push(format!("{at}: string field but column type is '{}'", c.declared_type));
                } else if declared_len != f.max_length {
                    problems.push(format!(
                        "{at}: max_length is {:?} in the model but the column is declared '{}'",
                        f.max_length, c.declared_type
                    ));
                }
            }
            FieldKind::Date if !base.contains("date") => {
                problems.push(format!("{at}: date field but column type is '{}'", c.declared_type));
            }
            FieldKind::Time if !(base == "time" || base.contains("time without time zone")) => {
                problems.push(format!("{at}: time field but column type is '{}'", c.declared_type));
            }
            FieldKind::DateTime if !(base.contains("timestamp") || base.contains("datetime")) => {
                problems.push(format!("{at}: date-time field but column type is '{}'", c.declared_type));
            }
            FieldKind::Decimal => {
                if !(base.contains("decimal") || base.contains("numeric")) {
                    problems.push(format!("{at}: decimal field but column type is '{}'", c.declared_type));
                } else if declared_numbers(&c.declared_type) != f.max_digits.zip(f.decimal_places) {
                    problems.push(format!(
                        "{at}: decimal precision is ({:?}, {:?}) in the model but the column is declared '{}'",
                        f.max_digits, f.decimal_places, c.declared_type
                    ));
                }
            }
            FieldKind::Enum
                if !(base.contains("char") || base.contains("text") || base.contains("string")) =>
            {
                problems.push(format!("{at}: enum field but column type is '{}'", c.declared_type));
            }
            FieldKind::Uuid if !(base.contains("uuid") || base.contains("blob")) => {
                problems.push(format!("{at}: UUID field but column type is '{}'", c.declared_type));
            }
            FieldKind::Json if !(base.contains("json") || base.contains("text")) => {
                problems.push(format!("{at}: JSON field but column type is '{}'", c.declared_type));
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
        if f.primary_key != c.primary_key {
            problems.push(format!("{at}: primary-key mismatch between model and database"));
        }
    }
    for c in cols {
        if M::META.field(&c.name).is_none() {
            problems.push(format!("{}: database column '{}' has no model field", M::META.name, c.name));
        }
    }
    let constraints = &schema.constraints;
    for f in M::META.fields {
        if let Some(expected) = f.foreign_key
            && !constraints
                .foreign_keys
                .iter()
                .any(|(from, target, to)| from == f.name && target == expected.table && to == expected.column)
        {
            problems.push(format!(
                "{}.{}: expected foreign key to {}.{}",
                M::META.name,
                f.name,
                expected.table,
                expected.column
            ));
        }
        if f.unique && !has_unique(&constraints.unique_indexes, &[f.name]) {
            problems.push(format!("{}.{}: expected unique constraint or index", M::META.name, f.name));
        }
    }
    for columns in M::META.unique_together {
        if !has_unique(&constraints.unique_indexes, columns) {
            problems.push(format!(
                "{}: expected unique constraint or index on ({})",
                M::META.name,
                columns.join(", ")
            ));
        }
    }
    Ok(problems)
}

fn has_unique(indexes: &[Vec<String>], fields: &[&str]) -> bool {
    let mut expected = fields.to_vec();
    expected.sort_unstable();
    indexes.iter().any(|index| {
        let mut actual: Vec<&str> = index.iter().map(String::as_str).collect();
        actual.sort_unstable();
        actual == expected
    })
}

fn declared_numbers(declared_type: &str) -> Option<(u32, u32)> {
    let (_, values) = declared_type.split_once('(')?;
    let mut values = values.trim_end_matches(')').split(',').map(str::trim);
    Some((values.next()?.parse().ok()?, values.next()?.parse().ok()?))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableConstraints {
    pub foreign_keys: Vec<(String, String, String)>,
    pub unique_indexes: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableSchema {
    pub columns: Vec<ColumnSchema>,
    pub constraints: TableConstraints,
}

fn quoted(identifier: &str) -> String {
    format!("\"{}\"", identifier.replace('"', "\"\""))
}

async fn introspect_constraints(
    db: &DatabaseConnection,
    table: &str,
) -> Result<TableConstraints, sea_orm::DbErr> {
    let mut out = TableConstraints::default();
    match db.get_database_backend() {
        DbBackend::Postgres => {
            let fk_sql = "SELECT src_att.attname AS source_column, target.relname AS target_table, \
                target_att.attname AS target_column FROM pg_constraint c \
                JOIN pg_class src ON src.oid = c.conrelid \
                JOIN pg_namespace n ON n.oid = src.relnamespace \
                JOIN pg_class target ON target.oid = c.confrelid \
                JOIN pg_attribute src_att ON src_att.attrelid = src.oid AND src_att.attnum = c.conkey[1] \
                JOIN pg_attribute target_att ON target_att.attrelid = target.oid AND target_att.attnum = c.confkey[1] \
                WHERE src.relname = $1 AND n.nspname = current_schema() \
                AND c.contype = 'f' AND cardinality(c.conkey) = 1";
            for row in db
                .query_all_raw(Statement::from_sql_and_values(DbBackend::Postgres, fk_sql, [table.into()]))
                .await?
            {
                out.foreign_keys.push((
                    row.try_get("", "source_column")?,
                    row.try_get("", "target_table")?,
                    row.try_get("", "target_column")?,
                ));
            }
            let unique_sql = "SELECT string_agg(a.attname, ',' ORDER BY key.pos) AS columns \
                FROM pg_index i JOIN pg_class t ON t.oid = i.indrelid \
                JOIN pg_namespace n ON n.oid = t.relnamespace \
                JOIN LATERAL unnest(i.indkey) WITH ORDINALITY AS key(attnum, pos) ON true \
                JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = key.attnum \
                WHERE t.relname = $1 AND n.nspname = current_schema() \
                AND i.indisunique AND i.indpred IS NULL AND i.indexprs IS NULL \
                GROUP BY i.indexrelid";
            for row in db
                .query_all_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    unique_sql,
                    [table.into()],
                ))
                .await?
            {
                let columns: String = row.try_get("", "columns")?;
                out.unique_indexes.push(columns.split(',').map(str::to_owned).collect());
            }
        }
        _ => {
            let table = quoted(table);
            let fk_sql = format!("PRAGMA foreign_key_list({table})");
            let fk_rows = db.query_all_raw(Statement::from_string(DbBackend::Sqlite, fk_sql)).await?;
            for row in &fk_rows {
                let id: i32 = row.try_get("", "id")?;
                let seq: i32 = row.try_get("", "seq")?;
                if seq == 0
                    && !fk_rows.iter().any(|r| {
                        r.try_get::<i32>("", "id").ok() == Some(id)
                            && r.try_get::<i32>("", "seq").ok().is_some_and(|s| s > 0)
                    })
                {
                    out.foreign_keys.push((
                        row.try_get("", "from")?,
                        row.try_get("", "table")?,
                        row.try_get("", "to")?,
                    ));
                }
            }
            let index_sql = format!("PRAGMA index_list({table})");
            for row in db.query_all_raw(Statement::from_string(DbBackend::Sqlite, index_sql)).await? {
                if row.try_get::<i32>("", "unique")? == 0 || row.try_get::<i32>("", "partial")? != 0 {
                    continue;
                }
                let name: String = row.try_get("", "name")?;
                let info_sql = format!("PRAGMA index_info({})", quoted(&name));
                let cols = db.query_all_raw(Statement::from_string(DbBackend::Sqlite, info_sql)).await?;
                let mut names = Vec::new();
                for col in &cols {
                    if let Some(name) = col.try_get::<Option<String>>("", "name")? {
                        names.push(name);
                    }
                }
                if names.len() == cols.len() {
                    out.unique_indexes.push(names);
                }
            }
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnSchema {
    pub name: String,
    /// Lower-cased declared type, e.g. `varchar(200)`, `integer`, `text`, `boolean`.
    pub declared_type: String,
    pub not_null: bool,
    pub primary_key: bool,
}

/// Inspect one table in the current schema. `None` means the table does not exist.
pub async fn inspect_table(
    db: &DatabaseConnection,
    table: &str,
) -> Result<Option<TableSchema>, sea_orm::DbErr> {
    let columns = introspect_columns(db, table).await?;
    if columns.is_empty() {
        return Ok(None);
    }
    let constraints = introspect_constraints(db, table).await?;
    Ok(Some(TableSchema { columns, constraints }))
}

async fn introspect_columns(
    db: &DatabaseConnection,
    table: &str,
) -> Result<Vec<ColumnSchema>, sea_orm::DbErr> {
    match db.get_database_backend() {
        DbBackend::Postgres => {
            // Names are bound as a parameter; `information_schema` is limited to the current schema.
            let sql = "SELECT c.column_name, c.data_type, c.character_maximum_length, \
                c.numeric_precision, c.numeric_scale, c.is_nullable, \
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
                let precision: Option<i32> = r.try_get("", "numeric_precision")?;
                let scale: Option<i32> = r.try_get("", "numeric_scale")?;
                let ty = match (data_type.as_str(), len, precision, scale) {
                    ("character varying", Some(n), _, _) => format!("varchar({n})"),
                    ("character varying", None, _, _) => "varchar".to_owned(),
                    ("character", Some(n), _, _) => format!("char({n})"),
                    ("numeric" | "decimal", _, Some(p), Some(s)) => format!("numeric({p},{s})"),
                    (other, _, _, _) => other.to_lowercase(),
                };
                cols.push(ColumnSchema {
                    name: r.try_get("", "column_name")?,
                    declared_type: ty,
                    not_null: r.try_get::<String>("", "is_nullable")? == "NO",
                    primary_key: r.try_get("", "is_pk")?,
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
                cols.push(ColumnSchema {
                    name: r.try_get("", "name")?,
                    declared_type: r.try_get::<String>("", "type")?.to_lowercase(),
                    not_null: r.try_get::<i32>("", "notnull")? != 0,
                    primary_key: r.try_get::<i32>("", "pk")? != 0,
                });
            }
            Ok(cols)
        }
    }
}
