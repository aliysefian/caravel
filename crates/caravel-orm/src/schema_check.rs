use caravel_core::FieldKind;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, EntityName, Statement};

use crate::AdminModel;

/// Compare a model's admin metadata with the actual table and return one
/// message per disagreement (empty = consistent). Intended for application test
/// suites, run after migrations:
///
/// ```
/// # mod post {
/// #     use sea_orm::entity::prelude::*;
/// #     #[derive(Clone, Debug, PartialEq, DeriveEntityModel, caravel_orm::AdminModel)]
/// #     #[sea_orm(table_name = "posts")]
/// #     #[admin(name = "Post", slug = "posts")]
/// #     pub struct Model { #[sea_orm(primary_key)] pub id: i32, #[admin(max_length = 200)] pub title: String }
/// #     #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)] pub enum Relation {}
/// #     impl ActiveModelBehavior for ActiveModel {}
/// # }
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let test = caravel_orm::testing::TestDatabase::new().await; let db = &test.db;
/// # use sea_orm::ConnectionTrait;
/// # db.execute_unprepared("CREATE TABLE posts (id INTEGER PRIMARY KEY, title VARCHAR(200) NOT NULL)").await?;
/// let problems = caravel_orm::check_schema::<post::Model>(db).await?;
/// assert_eq!(problems, Vec::<String>::new());
/// # Ok(()) }
/// ```
///
/// Checked: the table exists; every field has a column and vice versa; the
/// declared type fits the field kind; `max_length` equals the declared
/// `VARCHAR(n)` (SQLite does not enforce it, so the declaration is the only
/// place the intent is recorded); nullability; primary key; declared foreign
/// keys and unique indexes. For `CHECK` constraints and triggers see [`check_table_rules`].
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
            FieldKind::String | FieldKind::File | FieldKind::Image => {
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

/// A rule the database enforces by itself and the model's metadata does not describe.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct TableRule {
    pub kind: TableRuleKind,
    /// `None` for a `CHECK` without a name (SQLite; PostgreSQL names every constraint).
    pub name: Option<String>,
    /// The condition of a `CHECK`, or the statement that creates the trigger, as the database reports it.
    pub definition: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TableRuleKind {
    Check,
    Trigger,
}

/// The `CHECK` constraints and triggers of one table in the current schema, sorted by kind and name.
pub async fn inspect_table_rules(
    db: &DatabaseConnection,
    table: &str,
) -> Result<Vec<TableRule>, sea_orm::DbErr> {
    let mut rules = Vec::new();
    match db.get_database_backend() {
        DbBackend::Postgres => {
            let sql = "SELECT 'c' AS kind, c.conname::text AS name, \
                  pg_get_expr(c.conbin, c.conrelid) AS definition \
                FROM pg_constraint c JOIN pg_class t ON t.oid = c.conrelid \
                JOIN pg_namespace n ON n.oid = t.relnamespace \
                WHERE t.relname = $1 AND n.nspname = current_schema() AND c.contype = 'c' \
                UNION ALL \
                SELECT 't', g.tgname::text, pg_get_triggerdef(g.oid) \
                FROM pg_trigger g JOIN pg_class t ON t.oid = g.tgrelid \
                JOIN pg_namespace n ON n.oid = t.relnamespace \
                WHERE t.relname = $1 AND n.nspname = current_schema() AND NOT g.tgisinternal";
            let query = Statement::from_sql_and_values(DbBackend::Postgres, sql, [table.into()]);
            for row in db.query_all_raw(query).await? {
                let kind = match row.try_get::<String>("", "kind")?.as_str() {
                    "c" => TableRuleKind::Check,
                    _ => TableRuleKind::Trigger,
                };
                rules.push(TableRule {
                    kind,
                    name: Some(row.try_get("", "name")?),
                    definition: row.try_get("", "definition")?,
                });
            }
        }
        _ => {
            // SQLite has no catalogue of CHECK constraints, only the statement that created the table (which it
            // keeps up to date when columns are added). Table names are compared without regard to case.
            let sql = "SELECT type, name, sql FROM sqlite_master \
                WHERE tbl_name = ? COLLATE NOCASE AND type IN ('table', 'trigger')";
            let query = Statement::from_sql_and_values(DbBackend::Sqlite, sql, [table.into()]);
            for row in db.query_all_raw(query).await? {
                let sql: String = row.try_get("", "sql")?;
                if row.try_get::<String>("", "type")? == "trigger" {
                    let name = Some(row.try_get("", "name")?);
                    rules.push(TableRule { kind: TableRuleKind::Trigger, name, definition: sql });
                } else {
                    rules.extend(sqlite_checks(&sql));
                }
            }
        }
    }
    rules.sort_by(|a, b| (a.kind as u8, &a.name, &a.definition).cmp(&(b.kind as u8, &b.name, &b.definition)));
    Ok(rules)
}

/// Compare the `CHECK` constraints and triggers of a model's table with the ones the application knows about, and
/// return one message per disagreement (empty = consistent). For application test suites, next to [`check_schema`].
///
/// These rules act outside the framework: a `CHECK` that the model's own validation does not repeat turns a client's
/// mistake into a server error, and a trigger can change rows behind the admin's back. The metadata cannot express
/// them, so list the ones you have accounted for, by name:
///
/// ```
/// # use sea_orm::entity::prelude::*;
/// # mod post {
/// #     use sea_orm::entity::prelude::*;
/// #     #[derive(Clone, Debug, PartialEq, DeriveEntityModel, caravel_orm::AdminModel)]
/// #     #[sea_orm(table_name = "posts")]
/// #     #[admin(name = "Post", slug = "posts")]
/// #     pub struct Model { #[sea_orm(primary_key)] pub id: i32, #[admin(text)] pub body: String }
/// #     #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)] pub enum Relation {}
/// #     impl ActiveModelBehavior for ActiveModel {}
/// # }
/// # #[tokio::main(flavor = "current_thread")] async fn main() {
/// # let test = caravel_orm::testing::TestDatabase::new().await; let db = &test.db;
/// # let sql = "CREATE TABLE posts (id INTEGER PRIMARY KEY, body TEXT NOT NULL, \
/// #     CONSTRAINT body_not_empty CHECK (body <> ''))";
/// # db.execute_unprepared(sql).await.unwrap();
/// let problems = caravel_orm::check_table_rules::<post::Model>(db, &["body_not_empty"]).await.unwrap();
/// assert_eq!(problems, Vec::<String>::new());
/// # }
/// ```
///
/// A `CHECK` without a name is always reported: name it in the migration. Conditions are not compared with
/// `min`, `max`, `choices` or other field rules.
pub async fn check_table_rules<M: AdminModel>(
    db: &DatabaseConnection,
    known: &[&str],
) -> Result<Vec<String>, sea_orm::DbErr> {
    let entity = M::Entity::default();
    let table = entity.table_name();
    if introspect_columns(db, table).await?.is_empty() {
        return Ok(vec![format!("table '{table}' does not exist")]);
    }
    let rules = inspect_table_rules(db, table).await?;
    let model = M::META.name;
    let mut problems = Vec::new();
    for rule in &rules {
        let what = match rule.kind {
            TableRuleKind::Check => "CHECK constraint",
            TableRuleKind::Trigger => "trigger",
        };
        match &rule.name {
            Some(name) if known.contains(&name.as_str()) => {}
            Some(name) => problems.push(format!("{model}: unknown {what} '{name}': {}", rule.definition)),
            None => problems.push(format!("{model}: {what} without a name: {}", rule.definition)),
        }
    }
    for name in known {
        if !rules.iter().any(|r| r.name.as_deref() == Some(*name)) {
            problems.push(format!("{model}: expected a CHECK constraint or trigger named '{name}'"));
        }
    }
    Ok(problems)
}

/// One piece of a `CREATE TABLE` statement.
#[derive(Debug, PartialEq)]
enum Token<'a> {
    /// Keyword, number or unquoted name.
    Word(&'a str),
    /// `"name"`, `[name]`, `` `name` `` or `'text'`, unquoted.
    Quoted(String),
    Symbol(char),
}

/// Tokens with their byte ranges. Comments and white space are dropped.
fn sql_tokens(sql: &str) -> Vec<(Token<'_>, std::ops::Range<usize>)> {
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(c) = sql[at..].chars().next() {
        let rest = &sql[at..];
        let len = if c.is_whitespace() {
            c.len_utf8()
        } else if rest.starts_with("--") {
            rest.find('\n').unwrap_or(rest.len())
        } else if rest.starts_with("/*") {
            rest.find("*/").map_or(rest.len(), |end| end + 2)
        } else if let Some(close) = match c {
            '\'' | '"' | '`' => Some(c),
            '[' => Some(']'),
            _ => None,
        } {
            let mut text = String::new();
            let mut len = 1;
            while let Some(c) = rest[len..].chars().next() {
                len += c.len_utf8();
                if c == close {
                    // A doubled quote stands for itself; brackets have no such escape.
                    if close == ']' || !rest[len..].starts_with(close) {
                        break;
                    }
                    len += close.len_utf8();
                }
                text.push(c);
            }
            tokens.push((Token::Quoted(text), at..at + len));
            len
        } else if c.is_alphanumeric() || c == '_' {
            let len =
                rest.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')).unwrap_or(rest.len());
            tokens.push((Token::Word(&rest[..len]), at..at + len));
            len
        } else {
            tokens.push((Token::Symbol(c), at..at + c.len_utf8()));
            c.len_utf8()
        };
        at += len;
    }
    tokens
}

/// The `CHECK (...)` clauses of a `CREATE TABLE` statement that SQLite has accepted. `CHECK` and `CONSTRAINT` are
/// reserved there, so an unquoted one is never a column's name.
fn sqlite_checks(sql: &str) -> Vec<TableRule> {
    let tokens = sql_tokens(sql);
    let keyword =
        |i: usize, word: &str| matches!(&tokens[i].0, Token::Word(w) if w.eq_ignore_ascii_case(word));
    let mut rules = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if !keyword(i, "CHECK") || tokens.get(i + 1).is_none_or(|t| t.0 != Token::Symbol('(')) {
            i += 1;
            continue;
        }
        let name = match i.checked_sub(2) {
            Some(before) if keyword(before, "CONSTRAINT") => match &tokens[i - 1].0 {
                Token::Word(name) => Some((*name).to_owned()),
                Token::Quoted(name) => Some(name.clone()),
                Token::Symbol(_) => None,
            },
            _ => None,
        };
        let start = tokens[i + 1].1.end;
        let mut depth = 0;
        i += 1;
        while i < tokens.len() {
            match tokens[i].0 {
                Token::Symbol('(') => depth += 1,
                Token::Symbol(')') => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                break;
            }
            i += 1;
        }
        let end = tokens.get(i).map_or(sql.len(), |t| t.1.start);
        let definition = sql[start..end].trim().to_owned();
        rules.push(TableRule { kind: TableRuleKind::Check, name, definition });
    }
    rules
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checks(sql: &str) -> Vec<(Option<String>, String)> {
        sqlite_checks(sql).into_iter().map(|r| (r.name, r.definition)).collect()
    }

    #[test]
    fn check_clauses_are_found_wherever_sqlite_allows_them() {
        let sql = r#"CREATE TABLE "a" (
            id INTEGER PRIMARY KEY, -- CHECK (in a comment)
            n INT CHECK(n > (1 + 2) * 3),
            "check" TEXT DEFAULT 'CHECK (x)' /* CHECK (no) */ CONSTRAINT "it""s" check ("check" <> ')('),
            kind TEXT CONSTRAINT [the kind] CHECK (kind IN ('a', 'it''s')),
            checked INT, recheck INT,
            CONSTRAINT é_rule CHECK (n < 10 OR kind = 'é')
        )"#;
        let name = |s: &str| Some(s.to_owned());
        assert_eq!(
            checks(sql),
            [
                (None, "n > (1 + 2) * 3".into()),
                (name("it\"s"), "\"check\" <> ')('".into()),
                (name("the kind"), "kind IN ('a', 'it''s')".into()),
                (name("é_rule"), "n < 10 OR kind = 'é'".into()),
            ]
        );
        assert!(checks("CREATE TABLE t (id INTEGER)").is_empty());
    }

    #[test]
    fn unfinished_statements_do_not_panic() {
        let sql = "CREATE TABLE t (a INT CONSTRAINT x CHECK (a > 'é' AND (b)), \"q\"\"\" TEXT /* é */)";
        for end in (0..=sql.len()).filter(|i| sql.is_char_boundary(*i)) {
            let _ = checks(&sql[..end]);
        }
    }
}
