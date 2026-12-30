use std::fmt::Write as _;
use std::io::Read as _;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use caravel_core::{AdapterError, FieldKind, JsonMap, PayloadMode, ValidationErrors, validate_payload};
use sea_orm::{
    ActiveModelBehavior, ActiveModelTrait, ColumnTrait, DatabaseConnection, DatabaseTransaction, DbErr,
    EntityName, EntityTrait, FromQueryResult, IntoActiveModel, PaginatorTrait, QueryFilter, TransactionTrait,
    Value,
};
use serde_json::Value as Json;

use super::advance_sequence;
use crate::adapter::{ActiveOf, write_error};
use crate::{AdminModel, validate_candidate};

/// Largest fixture [`Fixtures`] accepts. A bigger file is not reviewable; split it, or generate rows with a
/// [`Factory`](super::Factory).
pub const MAX_FIXTURE_BYTES: usize = 1024 * 1024;

/// Tables that hold accounts, sessions, grants, tokens and the audit log. [`Fixtures::register`] refuses any
/// model mapped to one of them, so that a data file can never introduce a credential.
pub const FRAMEWORK_TABLES: &[&str] = &[
    "admin_audit_log",
    "admin_group_permissions",
    "admin_groups",
    "admin_permissions",
    "admin_sessions",
    "admin_user_groups",
    "admin_users",
    "auth_login_challenges",
    "auth_password_resets",
    "auth_tokens",
    "auth_totp",
    "auth_totp_recovery_codes",
];

/// Why a fixture was not loaded. Whatever the reason, nothing of it is in the database.
///
/// `index` is the position of the entry in the file's array, from 0. Messages may contain database details: they are
/// meant for the developer who wrote the file, not for HTTP clients.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FixtureError {
    #[error("model {0:?} is already registered")]
    DuplicateModel(&'static str),
    #[error("model {model:?} uses the framework table {table:?}, which fixtures may not write")]
    FrameworkTable { model: &'static str, table: String },
    #[error("cannot read fixture {}: {source}", path.display())]
    Io { path: PathBuf, source: std::io::Error },
    #[error("fixture is larger than {MAX_FIXTURE_BYTES} bytes")]
    TooLarge,
    /// Not JSON at all (this includes nesting deeper than 128 levels).
    #[error("fixture is not valid JSON: {0}")]
    Json(serde_json::Error),
    #[error("fixture must be a JSON array of entries")]
    NotAnArray,
    /// The entry is not of the form `{"model": …, "pk": …, "fields": {…}}`.
    #[error("fixture entry {index}: {reason}")]
    Malformed { index: usize, reason: String },
    #[error("fixture entry {index}: unknown model {model:?} (not registered with this loader)")]
    UnknownModel { index: usize, model: String },
    /// Unknown field, wrong type, failed validation, missing reference or duplicate value.
    #[error("fixture entry {index} ({model}): {}", describe(errors))]
    Invalid { index: usize, model: &'static str, errors: ValidationErrors },
    /// The database refused the entry for another reason (for example a `CHECK` constraint).
    #[error("fixture entry {index} ({model}): {message}")]
    Refused { index: usize, model: &'static str, message: String },
    /// Failure outside a single entry: starting or committing the transaction. A constraint declared
    /// `INITIALLY DEFERRED` is only checked at commit and is therefore reported here.
    #[error("cannot load fixture: {0}")]
    Database(DbErr),
}

/// `field: message; field: message`, with control characters in client-chosen names escaped.
fn describe(errors: &ValidationErrors) -> String {
    let mut out = String::new();
    for field in errors.fields() {
        for message in errors.get(field).unwrap_or_default() {
            if !out.is_empty() {
                out.push_str("; ");
            }
            if field != ValidationErrors::NON_FIELD {
                let _ = write!(out, "{}: ", field.escape_debug());
            }
            out.push_str(message);
        }
    }
    out
}

/// Loads rows from a JSON file into explicitly registered models, for tests and local demo data.
///
/// ```no_run
/// # mod author {
/// #     use sea_orm::entity::prelude::*;
/// #     #[derive(Clone, Debug, PartialEq, DeriveEntityModel, caravel_orm::AdminModel)]
/// #     #[sea_orm(table_name = "authors")]
/// #     #[admin(name = "Author", slug = "authors")]
/// #     pub struct Model { #[sea_orm(primary_key)] pub id: i32, #[admin(max_length = 200)] pub title: String }
/// #     #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)] pub enum Relation {}
/// #     impl ActiveModelBehavior for ActiveModel {}
/// # }
/// # mod book {
/// #     use sea_orm::entity::prelude::*;
/// #     #[derive(Clone, Debug, PartialEq, DeriveEntityModel, caravel_orm::AdminModel)]
/// #     #[sea_orm(table_name = "books")]
/// #     #[admin(name = "Book", slug = "books")]
/// #     pub struct Model { #[sea_orm(primary_key)] pub id: i32, #[admin(max_length = 200)] pub title: String }
/// #     #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)] pub enum Relation {}
/// #     impl ActiveModelBehavior for ActiveModel {}
/// # }
/// # use caravel_orm::testing::Fixtures;
/// # async fn load(db: sea_orm::DatabaseConnection) -> Result<(), Box<dyn std::error::Error>> {
/// let fixtures = Fixtures::new().register::<author::Model>()?.register::<book::Model>()?;
/// fixtures.load_file(&db, "tests/fixtures/library.json").await?;
/// # Ok(()) }
/// ```
///
/// ```json
/// [
///   {"model": "authors", "pk": 1, "fields": {"name": "Ada"}},
///   {"model": "books", "pk": 1, "fields": {"title": "Notes", "author_id": 1}}
/// ]
/// ```
///
/// `model` is the model's slug. Entries are inserted in file order, in one transaction, so a referenced row comes
/// before the rows that point at it. `fields` accepts exactly what the admin accepts when a record is created, and is
/// validated the same way.
///
/// `pk` is required. It makes references between entries possible, and it is what makes a second load of the same file
/// fail (the ids exist) instead of silently duplicating rows: existing rows are never updated. Afterwards the
/// primary-key sequence on PostgreSQL is past the loaded ids.
///
/// Row policies, the audit log and cached list totals are not involved, as with [`Factory`](super::Factory).
#[derive(Default)]
pub struct Fixtures {
    models: Vec<Box<dyn Load>>,
}

impl Fixtures {
    /// A loader that accepts no model yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Allow entries for `M`. Fails if the slug is taken or the table is one of [`FRAMEWORK_TABLES`].
    pub fn register<M>(mut self) -> Result<Self, FixtureError>
    where
        M: AdminModel + FromQueryResult + IntoActiveModel<ActiveOf<M>>,
        ActiveOf<M>: ActiveModelTrait<Entity = M::Entity> + ActiveModelBehavior + Send,
    {
        let model = M::META.slug;
        if self.models.iter().any(|m| m.slug() == model) {
            return Err(FixtureError::DuplicateModel(model));
        }
        let entity = M::Entity::default();
        let table = entity.table_name();
        // SQLite resolves table names without regard to case.
        if FRAMEWORK_TABLES.iter().any(|t| t.eq_ignore_ascii_case(table)) {
            return Err(FixtureError::FrameworkTable { model, table: table.to_owned() });
        }
        self.models.push(Box::new(Loader::<M>(PhantomData)));
        Ok(self)
    }

    /// Load a file of at most [`MAX_FIXTURE_BYTES`]. Returns the number of rows inserted.
    pub async fn load_file(
        &self,
        db: &DatabaseConnection,
        path: impl AsRef<Path>,
    ) -> Result<usize, FixtureError> {
        let path = path.as_ref();
        let mut bytes = Vec::new();
        // Bounded by what is read, not by the reported size: that is 0 for a device or a pipe.
        std::fs::File::open(path)
            .and_then(|file| file.take(MAX_FIXTURE_BYTES as u64 + 1).read_to_end(&mut bytes))
            .map_err(|source| FixtureError::Io { path: path.to_owned(), source })?;
        self.load(db, &bytes).await
    }

    /// As [`Fixtures::load_file`], for a document that is already in memory (`include_str!`, `json!(…).to_string()`).
    pub async fn load_str(&self, db: &DatabaseConnection, json: &str) -> Result<usize, FixtureError> {
        self.load(db, json.as_bytes()).await
    }

    async fn load(&self, db: &DatabaseConnection, json: &[u8]) -> Result<usize, FixtureError> {
        if json.len() > MAX_FIXTURE_BYTES {
            return Err(FixtureError::TooLarge);
        }
        let Json::Array(items) = serde_json::from_slice(json).map_err(FixtureError::Json)? else {
            return Err(FixtureError::NotAnArray);
        };
        let entries = items
            .into_iter()
            .enumerate()
            .map(|(index, item)| self.entry(index, item))
            .collect::<Result<Vec<_>, _>>()?;

        let txn = db.begin().await.map_err(FixtureError::Database)?;
        match self.insert_all(&txn, &entries).await {
            Ok(()) => txn.commit().await.map_err(FixtureError::Database)?,
            Err(error) => {
                // The original error is the useful one. If this fails too, the connection is broken and the
                // server discards the transaction.
                let _ = txn.rollback().await;
                return Err(error);
            }
        }
        Ok(entries.len())
    }

    fn entry(&self, index: usize, item: Json) -> Result<Entry<'_>, FixtureError> {
        let malformed = |reason: &str| FixtureError::Malformed { index, reason: reason.to_owned() };
        let Json::Object(mut item) = item else {
            return Err(malformed("expected an object with \"model\", \"pk\" and \"fields\""));
        };
        let Some(Json::String(model)) = item.remove("model") else {
            return Err(malformed("\"model\" must be a model slug"));
        };
        let Some(model) = self.models.iter().find(|m| m.slug() == model) else {
            return Err(FixtureError::UnknownModel { index, model });
        };
        let Some(pk) = item.remove("pk") else {
            return Err(malformed("\"pk\" is required"));
        };
        let Some(Json::Object(fields)) = item.remove("fields") else {
            return Err(malformed("\"fields\" must be an object"));
        };
        match item.keys().next() {
            Some(key) => Err(malformed(&format!("unknown key {key:?}"))),
            None => Ok(Entry { model: model.as_ref(), pk, fields }),
        }
    }

    async fn insert_all(&self, txn: &DatabaseTransaction, entries: &[Entry<'_>]) -> Result<(), FixtureError> {
        for (index, entry) in entries.iter().enumerate() {
            let model = entry.model.slug();
            entry.model.insert(txn, &entry.pk, &entry.fields).await.map_err(|error| match error {
                AdapterError::Validation(errors) => FixtureError::Invalid { index, model, errors },
                AdapterError::Internal(message) => FixtureError::Refused { index, model, message },
                other => FixtureError::Refused { index, model, message: other.to_string() },
            })?;
        }
        for model in &self.models {
            if entries.iter().any(|e| e.model.slug() == model.slug()) {
                model.advance_sequence(txn).await.map_err(FixtureError::Database)?;
            }
        }
        Ok(())
    }
}

struct Entry<'a> {
    model: &'a dyn Load,
    pk: Json,
    fields: JsonMap,
}

/// [`Loader`] with the model type erased.
#[async_trait]
trait Load: Send + Sync {
    fn slug(&self) -> &'static str;
    async fn insert(
        &self,
        txn: &DatabaseTransaction,
        pk: &Json,
        fields: &JsonMap,
    ) -> Result<(), AdapterError>;
    async fn advance_sequence(&self, txn: &DatabaseTransaction) -> Result<(), DbErr>;
}

struct Loader<M>(PhantomData<fn() -> M>);

#[async_trait]
impl<M> Load for Loader<M>
where
    M: AdminModel + FromQueryResult + IntoActiveModel<ActiveOf<M>>,
    ActiveOf<M>: ActiveModelTrait<Entity = M::Entity> + ActiveModelBehavior + Send,
{
    fn slug(&self) -> &'static str {
        M::META.slug
    }

    async fn insert(
        &self,
        txn: &DatabaseTransaction,
        pk: &Json,
        fields: &JsonMap,
    ) -> Result<(), AdapterError> {
        let clean = validate_payload(&M::META, fields, PayloadMode::Full)?;
        let mut row = <ActiveOf<M> as ActiveModelTrait>::default();
        let key = set_primary_key::<M>(&mut row, pk).map_err(|message| invalid("pk", message))?;
        M::apply(&mut row, &clean)?;
        if M::Entity::find().filter(M::pk_column().eq(key)).count(txn).await.map_err(write_error)? > 0 {
            return Err(invalid("pk", "A record with this primary key already exists."));
        }
        validate_candidate::<M, _>(txn, &M::active_record(&row)).await?;
        row.insert(txn).await.map_err(write_error)?;
        Ok(())
    }

    async fn advance_sequence(&self, txn: &DatabaseTransaction) -> Result<(), DbErr> {
        advance_sequence::<M>(txn).await
    }
}

fn invalid(field: &str, message: &str) -> AdapterError {
    let mut errors = ValidationErrors::new();
    errors.add(field, message);
    AdapterError::Validation(errors)
}

/// Set the key on `row` and return it as a value to look it up with. Lookups by id bind `int8` everywhere in the
/// framework ([`AdminModel::parse_pk`]), while the inserted value must have the width of the column.
fn set_primary_key<M: AdminModel>(row: &mut ActiveOf<M>, pk: &Json) -> Result<Value, &'static str> {
    let column = M::pk_column();
    if M::META.primary_key().kind == FieldKind::Uuid {
        let key = pk.as_str().and_then(M::parse_pk).ok_or("Must be a valid UUID.")?;
        row.set(column, key.clone());
        return Ok(key);
    }
    let id = pk.as_i64().ok_or("Must be an integer.")?;
    if row.try_set(column, Value::BigInt(Some(id))).is_err() {
        let id = i32::try_from(id).map_err(|_| "Is out of range for this column.")?;
        row.try_set(column, Value::Int(Some(id))).map_err(|_| "Is not supported by this column.")?;
    }
    Ok(Value::BigInt(Some(id)))
}
