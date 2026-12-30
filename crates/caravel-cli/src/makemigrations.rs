use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use caravel_admin::RegisteredModel;
use caravel_orm::{ColumnSchema, FieldKind, FieldMeta, TableSchema};
use chrono::Utc;
use sea_orm::DatabaseConnection;

use crate::CliError;

#[derive(Debug)]
struct Plan {
    up: Vec<String>,
    down: Vec<String>,
    review: Vec<String>,
}

impl Plan {
    fn new() -> Self {
        Self { up: Vec::new(), down: Vec::new(), review: Vec::new() }
    }

    fn is_empty(&self) -> bool {
        self.up.is_empty() && self.review.is_empty()
    }
}

pub(crate) async fn generate(
    db: &DatabaseConnection,
    models: &[RegisteredModel],
    name: &str,
    output_dir: &Path,
    allow_destructive: bool,
) -> Result<Option<PathBuf>, CliError> {
    validate_name(name)?;
    let mut schemas = BTreeMap::new();
    for model in models {
        schemas.insert(model.table.clone(), caravel_orm::inspect_table(db, &model.table).await?);
    }
    for target in models
        .iter()
        .flat_map(|model| model.meta.fields.iter().filter_map(|field| field.foreign_key))
        .map(|foreign_key| foreign_key.table)
    {
        if !schemas.contains_key(target) {
            schemas.insert(target.to_owned(), caravel_orm::inspect_table(db, target).await?);
        }
    }
    let plan = build_plan(models, &schemas)?;
    if plan.is_empty() {
        println!("No model changes detected.");
        return Ok(None);
    }
    if !plan.review.is_empty() && !allow_destructive {
        return Err(CliError::Input(format!(
            "{} change(s) require manual review; inspect the schema and rerun with --allow-destructive to generate a guarded file:\n  - {}",
            plan.review.len(),
            plan.review.join("\n  - ")
        )));
    }

    std::fs::create_dir_all(output_dir)?;
    let migration_name = format!("m{}_{}", Utc::now().format("%Y%m%d_%H%M%S"), name);
    let path = output_dir.join(format!("{migration_name}.rs"));
    if path.exists() {
        return Err(CliError::Input(format!("migration already exists: {}", path.display())));
    }
    std::fs::write(&path, render(&migration_name, &plan))?;
    println!("Wrote {}", path.display());
    // A guarded file refuses to run, so registering it would only block `migrate`.
    if plan.review.is_empty()
        && let Some(migrator) = register(output_dir, &migration_name)?
    {
        println!("Added it to {}. Review the file, then run `migrate`.", migrator.display());
    } else {
        println!("Register it in your Migrator once you have reviewed it:");
        println!("  mod {migration_name};");
        println!("  m.push(Box::new({migration_name}::Migration));");
    }
    Ok(Some(path))
}

/// Adds the migration to the module that owns `output_dir` (`src/migrator.rs` for `src/migrator`,
/// or `mod.rs` inside it). Returns `None`, changing nothing, unless that file has the scaffolded shape.
fn register(output_dir: &Path, migration_name: &str) -> Result<Option<PathBuf>, CliError> {
    for path in [output_dir.with_extension("rs"), output_dir.join("mod.rs")] {
        if !path.is_file() {
            continue;
        }
        if let Some(source) = add_migration(&std::fs::read_to_string(&path)?, migration_name) {
            std::fs::write(&path, source)?;
            return Ok(Some(path));
        }
    }
    Ok(None)
}

/// The scaffolded shape: top-level `mod` lines, `let mut m = ...;`, and a final `m` on its own line.
fn add_migration(source: &str, migration_name: &str) -> Option<String> {
    let mut lines: Vec<String> = source.split_inclusive('\n').map(str::to_owned).collect();
    let start = lines.iter().position(|line| line.trim_start().starts_with("let mut m = "))?;
    let mut tail = start + lines[start..].iter().position(|line| line.trim() == "m")?;
    let module =
        lines.iter().rposition(|line| line.starts_with("mod m") && line.trim_end().ends_with(';'))?;
    let indent: String = lines[tail].chars().take_while(|c| *c == ' ' || *c == '\t').collect();
    // Stay above the `startapp` marker and its explanation.
    while tail > start + 1 {
        let previous = lines[tail - 1].trim();
        if !(previous.starts_with("// startapp:") || previous.starts_with("// `caravel startapp`")) {
            break;
        }
        tail -= 1;
    }
    let newline = if lines[module].ends_with("\r\n") { "\r\n" } else { "\n" };
    lines.insert(tail, format!("{indent}m.push(Box::new({migration_name}::Migration));{newline}"));
    lines.insert(module + 1, format!("mod {migration_name};{newline}"));
    Some(lines.concat())
}

fn validate_name(name: &str) -> Result<(), CliError> {
    if name.is_empty()
        || name.len() > 64
        || !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        || !name.as_bytes()[0].is_ascii_lowercase()
    {
        return Err(CliError::Input("migration name must match [a-z][a-z0-9_]{0,63}".to_owned()));
    }
    Ok(())
}

fn build_plan(
    models: &[RegisteredModel],
    schemas: &BTreeMap<String, Option<TableSchema>>,
) -> Result<Plan, CliError> {
    let mut plan = Plan::new();
    let missing: BTreeSet<&str> = models
        .iter()
        .filter(|model| schemas.get(&model.table).is_some_and(Option::is_none))
        .map(|model| model.table.as_str())
        .collect();
    let ordered = order_missing_tables(models, &missing)?;
    let registered: BTreeSet<_> = models.iter().map(|model| model.table.as_str()).collect();

    for model in models.iter().filter(|model| missing.contains(model.table.as_str())) {
        for (field, foreign_key) in model
            .meta
            .fields
            .iter()
            .filter_map(|field| field.foreign_key.map(|foreign_key| (field, foreign_key)))
        {
            if !registered.contains(foreign_key.table)
                && schemas.get(foreign_key.table).is_some_and(Option::is_none)
            {
                plan.review.push(format!(
                    "{}.{} references missing unregistered table {}",
                    model.table, field.name, foreign_key.table
                ));
            }
        }
    }

    for model in &ordered {
        plan.up.push(create_table(model)?);
    }
    for model in &ordered {
        for fields in unique_indexes(model) {
            plan.up.push(create_index(&model.table, &fields));
        }
    }
    for model in ordered.iter().rev() {
        for fields in unique_indexes(model) {
            plan.down.push(drop_index(&model.table, &fields));
        }
        plan.down.push(drop_table(&model.table));
    }

    for model in models.iter().filter(|model| !missing.contains(model.table.as_str())) {
        let schema =
            schemas.get(&model.table).and_then(Option::as_ref).expect("non-missing table has a schema");
        diff_existing(model, schema, &mut plan)?;
    }
    Ok(plan)
}

fn order_missing_tables<'a>(
    models: &'a [RegisteredModel],
    missing: &BTreeSet<&str>,
) -> Result<Vec<&'a RegisteredModel>, CliError> {
    let mut pending: Vec<_> = models.iter().filter(|model| missing.contains(model.table.as_str())).collect();
    let mut emitted = BTreeSet::new();
    let mut ordered = Vec::new();
    while !pending.is_empty() {
        let Some(index) = pending.iter().position(|model| {
            model.meta.fields.iter().all(|field| {
                field.foreign_key.is_none_or(|fk| {
                    fk.table == model.table || !missing.contains(fk.table) || emitted.contains(fk.table)
                })
            })
        }) else {
            return Err(CliError::Input(
                "registered models contain a foreign-key cycle; write and review that migration manually"
                    .to_owned(),
            ));
        };
        let model = pending.remove(index);
        emitted.insert(model.table.as_str());
        ordered.push(model);
    }
    Ok(ordered)
}

fn diff_existing(model: &RegisteredModel, schema: &TableSchema, plan: &mut Plan) -> Result<(), CliError> {
    for field in model.meta.fields {
        match schema.columns.iter().find(|column| column.name == field.name) {
            None if field.nullable && !field.unique && field.foreign_key.is_none() && !field.primary_key => {
                plan.up.push(add_column(&model.table, field)?);
                plan.down.insert(0, drop_column(&model.table, field.name));
            }
            None => plan.review.push(format!(
                "{}.{} is missing; adding a required, key, unique, or related column needs a backfill/constraint review",
                model.table, field.name
            )),
            Some(column) => compare_column(model, field, column, plan),
        }
    }
    for column in &schema.columns {
        if model.meta.field(&column.name).is_none() {
            plan.review.push(format!(
                "{}.{} exists in the database but not in the model; dropping it can destroy data",
                model.table, column.name
            ));
        }
    }
    for field in model.meta.fields {
        if let Some(fk) = field.foreign_key
            && schema.columns.iter().any(|column| column.name == field.name)
            && !schema
                .constraints
                .foreign_keys
                .iter()
                .any(|(from, table, column)| from == field.name && table == fk.table && column == fk.column)
        {
            plan.review.push(format!(
                "{}.{} needs a foreign key to {}.{}",
                model.table, field.name, fk.table, fk.column
            ));
        }
    }
    for fields in unique_indexes(model) {
        if fields.iter().all(|field| schema.columns.iter().any(|column| column.name == *field))
            && !has_unique(&schema.constraints.unique_indexes, &fields)
        {
            plan.review.push(format!("{} needs a unique index on ({})", model.table, fields.join(", ")));
        }
    }
    Ok(())
}

fn compare_column(model: &RegisteredModel, field: &FieldMeta, column: &ColumnSchema, plan: &mut Plan) {
    if !type_matches(field, column) {
        plan.review.push(format!(
            "{}.{} type differs: model {:?}, database {}",
            model.table, field.name, field.kind, column.declared_type
        ));
    }
    if !field.primary_key && field.nullable == column.not_null {
        plan.review.push(format!("{}.{} nullability differs", model.table, field.name));
    }
    if field.primary_key != column.primary_key {
        plan.review.push(format!("{}.{} primary-key status differs", model.table, field.name));
    }
}

fn type_matches(field: &FieldMeta, column: &ColumnSchema) -> bool {
    let base = column.declared_type.split('(').next().unwrap_or("").trim();
    let declared_len = column
        .declared_type
        .split_once('(')
        .and_then(|(_, rest)| rest.trim_end_matches(')').split(',').next()?.trim().parse::<usize>().ok());
    match field.kind {
        FieldKind::Integer => base.contains("int"),
        FieldKind::String | FieldKind::File | FieldKind::Image => {
            (base.contains("char") || base.contains("text") || base.contains("string"))
                && declared_len == field.max_length
        }
        FieldKind::Text => base.contains("text"),
        FieldKind::Boolean => base.contains("bool") || base.contains("int"),
        FieldKind::Date => base == "date",
        FieldKind::Time => base == "time" || base.contains("time without time zone"),
        FieldKind::DateTime => base.contains("timestamp") || base.contains("datetime"),
        FieldKind::Decimal => {
            (base.contains("decimal") || base.contains("numeric"))
                && declared_numbers(&column.declared_type)
                    == Some((
                        field.max_digits.expect("decimal has precision"),
                        field.decimal_places.expect("decimal has scale"),
                    ))
        }
        FieldKind::Enum => base.contains("char") || base.contains("text") || base.contains("string"),
        FieldKind::Uuid => base.contains("uuid") || base.contains("blob"),
        FieldKind::Json => base.contains("json") || base.contains("text"),
        // `FieldKind` is `#[non_exhaustive]`: an unknown kind cannot be verified, so report it as
        // differing and let the review list force a manual look.
        _ => false,
    }
}

fn declared_numbers(declared_type: &str) -> Option<(u32, u32)> {
    let (_, values) = declared_type.split_once('(')?;
    let mut values = values.trim_end_matches(')').split(',').map(str::trim);
    Some((values.next()?.parse().ok()?, values.next()?.parse().ok()?))
}

fn unique_indexes(model: &RegisteredModel) -> Vec<Vec<&'static str>> {
    let mut indexes: Vec<Vec<_>> =
        model.meta.fields.iter().filter(|field| field.unique).map(|field| vec![field.name]).collect();
    indexes.extend(model.meta.unique_together.iter().map(|fields| fields.to_vec()));
    indexes
}

fn has_unique(indexes: &[Vec<String>], fields: &[&str]) -> bool {
    let mut expected = fields.to_vec();
    expected.sort_unstable();
    indexes.iter().any(|index| {
        let mut actual: Vec<_> = index.iter().map(String::as_str).collect();
        actual.sort_unstable();
        actual == expected
    })
}

fn create_table(model: &RegisteredModel) -> Result<String, CliError> {
    let mut out = format!(
        "        m.create_table(\n            Table::create()\n                .table(Alias::new({:?}))\n",
        model.table
    );
    for field in model.meta.fields {
        let column_def = column(field)?;
        let _ = writeln!(out, "                .col({column_def})");
    }
    for field in model.meta.fields {
        if let Some(fk) = field.foreign_key {
            let _ = writeln!(
                out,
                "                .foreign_key(\n                    ForeignKey::create()\n                        .from(Alias::new({:?}), Alias::new({:?}))\n                        .to(Alias::new({:?}), Alias::new({:?})),\n                )",
                model.table, field.name, fk.table, fk.column
            );
        }
    }
    out.push_str("                .to_owned(),\n        ).await?;\n");
    Ok(out)
}

fn add_column(table: &str, field: &FieldMeta) -> Result<String, CliError> {
    Ok(format!(
        "        m.alter_table(\n            Table::alter()\n                .table(Alias::new({table:?}))\n                .add_column({})\n                .to_owned(),\n        ).await?;\n",
        column(field)?
    ))
}

fn drop_column(table: &str, field: &str) -> String {
    format!(
        "        m.alter_table(\n            Table::alter()\n                .table(Alias::new({table:?}))\n                .drop_column(Alias::new({field:?}))\n                .to_owned(),\n        ).await?;\n"
    )
}

fn drop_table(table: &str) -> String {
    format!("        m.drop_table(Table::drop().table(Alias::new({table:?})).to_owned()).await?;\n")
}

fn create_index(table: &str, fields: &[&str]) -> String {
    let name = index_name(table, fields);
    let cols = fields
        .iter()
        .map(|field| format!("                .col(Alias::new({field:?}))\n"))
        .collect::<String>();
    format!(
        "        m.create_index(\n            Index::create()\n                .name({name:?})\n                .table(Alias::new({table:?}))\n{cols}                .unique()\n                .to_owned(),\n        ).await?;\n"
    )
}

fn drop_index(table: &str, fields: &[&str]) -> String {
    let name = index_name(table, fields);
    format!(
        "        m.drop_index(Index::drop().name({name:?}).table(Alias::new({table:?})).to_owned()).await?;\n"
    )
}

fn index_name(table: &str, fields: &[&str]) -> String {
    let raw = format!("uq_{table}_{}", fields.join("_"));
    let safe: String = raw
        .chars()
        .map(|character| if character.is_ascii_alphanumeric() || character == '_' { character } else { '_' })
        .collect();
    if safe.len() <= 63 {
        return safe;
    }
    let hash = raw
        .bytes()
        .fold(0xcbf29ce484222325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3));
    format!("{}_{hash:016x}", &safe[..46])
}

fn column(field: &FieldMeta) -> Result<String, CliError> {
    let mut out = format!("ColumnDef::new(Alias::new({:?}))", field.name);
    match field.kind {
        FieldKind::Integer => out.push_str(".integer()"),
        FieldKind::String | FieldKind::File | FieldKind::Image => {
            let _ = write!(out, ".string_len({})", field.max_length.expect("string has max_length"));
        }
        FieldKind::Text => out.push_str(".text()"),
        FieldKind::Boolean => out.push_str(".boolean()"),
        FieldKind::Date => out.push_str(".date()"),
        FieldKind::Time => out.push_str(".time()"),
        FieldKind::DateTime => out.push_str(".timestamp_with_time_zone()"),
        FieldKind::Decimal => {
            let _ = write!(
                out,
                ".decimal_len({}, {})",
                field.max_digits.expect("decimal has precision"),
                field.decimal_places.expect("decimal has scale")
            );
        }
        FieldKind::Enum => {
            let length = field.choices.iter().map(|choice| choice.value.len()).max().unwrap_or(1);
            let _ = write!(out, ".string_len({length})");
        }
        FieldKind::Uuid => out.push_str(".uuid()"),
        FieldKind::Json => out.push_str(".json_binary()"),
        // `FieldKind` is `#[non_exhaustive]`: never guess a column type for a kind this version of
        // the tool does not know; refuse loudly instead of emitting a wrong migration.
        _ => {
            return Err(CliError::Input(format!(
                "field {:?} has kind {:?}, which this version of `caravel makemigrations` does not know; upgrade the framework",
                field.name, field.kind
            )));
        }
    }
    if !field.nullable || field.primary_key {
        out.push_str(".not_null()");
    }
    if field.auto && field.kind == FieldKind::Integer {
        out.push_str(".auto_increment()");
    }
    if field.primary_key {
        out.push_str(".primary_key()");
    }
    Ok(out)
}

fn render(name: &str, plan: &Plan) -> String {
    let review = if plan.review.is_empty() {
        String::new()
    } else {
        let items = plan.review.iter().map(|item| format!("// - {item}\n")).collect::<String>();
        let proposed =
            comment_source("Proposed additive operations (disabled until review)", &plan.up.concat());
        let reverse =
            comment_source("Proposed reverse operations (disabled until review)", &plan.down.concat());
        format!(
            "// REVIEW REQUIRED. These operations are intentionally not generated as executable SQL:\n{items}\
{proposed}{reverse}const ALLOW_DESTRUCTIVE: bool = false;\n\n"
        )
    };
    let up = if plan.review.is_empty() {
        format!("{}        Ok(())", plan.up.concat())
    } else {
        "        let _ = m;\n        if !ALLOW_DESTRUCTIVE {\n            return Err(DbErr::Custom(\"review this migration and set ALLOW_DESTRUCTIVE only after replacing the review placeholder\".into()));\n        }\n        Err(DbErr::Custom(\"replace this placeholder with reviewed, portable migration operations\".into()))".to_owned()
    };
    let down = if plan.review.is_empty() {
        format!("{}        Ok(())", plan.down.concat())
    } else {
        "        let _ = m;\n        Err(DbErr::Custom(\"write the reviewed reverse migration before applying this file\".into()))".to_owned()
    };
    format!(
        "use sea_orm_migration::prelude::*;\n\n{review}pub struct Migration;\n\nimpl MigrationName for Migration {{\n    fn name(&self) -> &str {{\n        {name:?}\n    }}\n}}\n\n#[async_trait::async_trait]\nimpl MigrationTrait for Migration {{\n    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {{\n{up}\n    }}\n\n    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {{\n{down}\n    }}\n}}\n"
    )
}

fn comment_source(label: &str, source: &str) -> String {
    if source.is_empty() {
        return String::new();
    }
    let body = source.lines().map(|line| format!("// {line}\n")).collect::<String>();
    format!("//\n// {label}:\n{body}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_names_are_restricted() {
        assert!(validate_name("add_publish_date").is_ok());
        for bad in ["", "AddField", "1_field", "has-dash", "../escape"] {
            assert!(validate_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn migrations_are_added_to_the_scaffolded_migrator() {
        let scaffold = include_str!("templates/migrator.rs.tpl");
        let once = add_migration(scaffold, "m20261223_000000_a").expect("scaffold shape");
        let twice = add_migration(&once, "m20261224_000000_b").expect("still the scaffold shape");
        assert!(twice.contains("mod m0001_create_note;\nmod m20261223_000000_a;\nmod m20261224_000000_b;\n"));
        assert!(twice.contains(
            "        m.push(Box::new(m20261223_000000_a::Migration));\n        \
             m.push(Box::new(m20261224_000000_b::Migration));\n        // `caravel startapp`"
        ));
        // A project that replaced the marker comments keeps the order too.
        let unmarked: String =
            scaffold.split_inclusive('\n').filter(|line| !line.contains("startapp")).collect();
        let added = add_migration(&unmarked, "m20261223_000000_a").expect("no marker needed");
        assert!(added.contains("m.push(Box::new(m20261223_000000_a::Migration));\n        m\n"));
    }

    #[test]
    fn unfamiliar_migrators_are_left_alone() {
        for source in [
            "",
            "mod m0001;\nfn migrations() {\n    vec![Box::new(m0001::Migration)]\n}\n",
            "fn migrations() {\n    let mut m = base();\n    m\n}\n",
        ] {
            assert_eq!(add_migration(source, "m20261223_000000_a"), None, "{source}");
        }
    }

    #[test]
    fn long_index_names_are_stable_and_postgres_safe() {
        let name =
            index_name("a_very_long_table_name_that_would_exceed_postgresql_limits", &["first", "second"]);
        assert!(name.len() <= 63);
        assert_eq!(
            name,
            index_name("a_very_long_table_name_that_would_exceed_postgresql_limits", &["first", "second"])
        );
        assert!(index_name("événements", &["clé"]).is_ascii());
    }

    #[test]
    fn guarded_plan_cannot_run_without_source_review() {
        let plan = Plan {
            up: vec!["        m.create_table(proposed).await?;\n".into()],
            down: vec![],
            review: vec!["drop a column".into()],
        };
        let source = render("m20261211_120000_review", &plan);
        assert!(source.contains("const ALLOW_DESTRUCTIVE: bool = false"));
        assert!(source.contains("replace this placeholder"));
        assert!(source.contains("//         m.create_table(proposed).await?;"));
        assert!(!source.contains("\n        m.create_table(proposed).await?;"));
    }
}
