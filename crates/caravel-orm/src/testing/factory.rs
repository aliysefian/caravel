use std::sync::atomic::{AtomicU64, Ordering};

use caravel_core::{AdapterError, FieldKind, ValidationErrors};
use sea_orm::entity::prelude::Uuid;
use sea_orm::{
    ActiveModelBehavior, ActiveModelTrait, ConnectionTrait, FromQueryResult, IntoActiveModel, Value,
};

use super::advance_sequence;
use crate::adapter::{ActiveOf, write_error};
use crate::{AdminModel, validate_candidate};

type Define<M> = Box<dyn Fn(u64) -> ActiveOf<M> + Send + Sync>;

/// Creates rows of one model from a set of defaults, with per-call changes.
///
/// ```
/// # mod post {
/// #     use sea_orm::entity::prelude::*;
/// #     #[derive(Clone, Debug, PartialEq, DeriveEntityModel, caravel_orm::AdminModel)]
/// #     #[sea_orm(table_name = "posts")]
/// #     #[admin(name = "Post", slug = "posts")]
/// #     pub struct Model { #[sea_orm(primary_key)] pub id: i32, #[admin(max_length = 200)] pub title: String, #[admin(text)] pub content: String, pub published: bool }
/// #     #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)] pub enum Relation {}
/// #     impl ActiveModelBehavior for ActiveModel {}
/// # }
/// # use caravel_orm::testing::{Factory, TestDatabase};
/// # use sea_orm::{ActiveValue::Set, ConnectionTrait};
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let t = TestDatabase::new().await; let db = t.db.clone();
/// # let id = if t.is_postgres() { "SERIAL" } else { "INTEGER" };
/// # let columns = "title VARCHAR(200) NOT NULL, content TEXT NOT NULL, published BOOLEAN NOT NULL";
/// # db.execute_unprepared(&format!("CREATE TABLE posts (id {id} PRIMARY KEY, {columns})")).await?;
/// let posts = Factory::<post::Model>::new(|n| post::ActiveModel {
///     title: Set(format!("Post {n}")),
///     content: Set("content".into()),
///     published: Set(false),
///     ..Default::default()
/// });
/// let draft = posts.create(&db).await?;
/// let live = posts.create_with(&db, |p| p.published = Set(true)).await?;
/// assert_eq!((draft.title.as_str(), live.published), ("Post 1", true));
/// # Ok(()) }
/// ```
///
/// The defaults are an ordinary SeaORM `ActiveModel`, so everything a row contains is written down in the test
/// suite; related rows are never created implicitly. `n` counts the rows this factory has built, from 1. It
/// belongs to the factory value, so a test that owns its factory sees the same values on every run; share one factory
/// per model and database, because two would hand out the same numbers.
///
/// `create*` methods apply the validation the admin applies: required fields, the declared field rules, custom
/// validators and uniqueness. A row that validation would refuse needs [`Factory::create_unvalidated`]. Two things
/// differ from a request: read-only fields may be set, and row policies do not run (there is no caller).
///
/// Rows are written directly to the database, so no audit entry is recorded and an adapter that has already cached a
/// list total does not notice them: create rows before the first list request of a test.
pub struct Factory<M: AdminModel> {
    built: AtomicU64,
    define: Define<M>,
}

impl<M> Factory<M>
where
    M: AdminModel + FromQueryResult + IntoActiveModel<ActiveOf<M>>,
    ActiveOf<M>: ActiveModelTrait<Entity = M::Entity> + ActiveModelBehavior + Send,
{
    /// `define` returns the default row for a sequence number. Use the number wherever a column must be unique.
    pub fn new(define: impl Fn(u64) -> ActiveOf<M> + Send + Sync + 'static) -> Self {
        Self { built: AtomicU64::new(0), define: Box::new(define) }
    }

    /// The next row without storing it: the defaults, then `change`.
    ///
    /// A UUID primary key that both leave unset becomes the sequence number (`00000000-0000-0000-0000-000000000001`)
    /// instead of a random value, so that failures are reproducible.
    pub fn build(&self, change: impl FnOnce(&mut ActiveOf<M>)) -> ActiveOf<M> {
        let n = self.built.fetch_add(1, Ordering::Relaxed) + 1;
        let mut row = (self.define)(n);
        change(&mut row);
        if M::META.primary_key().kind == FieldKind::Uuid && row.is_not_set(M::pk_column()) {
            row.set(M::pk_column(), Value::Uuid(Some(Uuid::from_u128(n.into()))));
        }
        row
    }

    /// Validate and store the next default row.
    pub async fn create(&self, db: &impl ConnectionTrait) -> Result<M, AdapterError> {
        self.create_with(db, |_| {}).await
    }

    /// Validate and store the next row after applying `change` to the defaults.
    pub async fn create_with(
        &self,
        db: &impl ConnectionTrait,
        change: impl FnOnce(&mut ActiveOf<M>),
    ) -> Result<M, AdapterError> {
        let row = self.build(change);
        validate::<M>(db, &row).await?;
        insert::<M>(db, row).await
    }

    /// Validate and store `count` rows in order. `change` also receives the position, from 0.
    ///
    /// Stops at the first error and keeps the rows stored before it; pass a transaction for all or nothing.
    pub async fn create_many(
        &self,
        db: &impl ConnectionTrait,
        count: usize,
        mut change: impl FnMut(usize, &mut ActiveOf<M>),
    ) -> Result<Vec<M>, AdapterError> {
        let mut created = Vec::with_capacity(count);
        for i in 0..count {
            created.push(self.create_with(db, |row| change(i, row)).await?);
        }
        Ok(created)
    }

    /// Store the next row **without validation**, for tests about data that validation would refuse (rows from before
    /// a rule existed, or written by another program). Only the constraints of the database apply.
    pub async fn create_unvalidated(
        &self,
        db: &impl ConnectionTrait,
        change: impl FnOnce(&mut ActiveOf<M>),
    ) -> Result<M, AdapterError> {
        insert::<M>(db, self.build(change)).await
    }
}

async fn validate<M>(db: &impl ConnectionTrait, row: &ActiveOf<M>) -> Result<(), AdapterError>
where
    M: AdminModel + FromQueryResult,
{
    let record = M::active_record(row);
    // `validate_candidate` checks the values that are present; a request is also refused for the missing ones.
    let mut missing = ValidationErrors::new();
    for field in M::META.fields.iter().filter(|f| f.required() && !record.contains_key(f.name)) {
        missing.add(field.name, "This field is required.");
    }
    missing.into_result()?;
    validate_candidate::<M, _>(db, &record).await
}

async fn insert<M>(db: &impl ConnectionTrait, row: ActiveOf<M>) -> Result<M, AdapterError>
where
    M: AdminModel + IntoActiveModel<ActiveOf<M>>,
    ActiveOf<M>: ActiveModelTrait<Entity = M::Entity> + ActiveModelBehavior + Send,
{
    let explicit_id = !row.is_not_set(M::pk_column());
    let model = row.insert(db).await.map_err(write_error)?;
    if explicit_id {
        advance_sequence::<M>(db).await.map_err(write_error)?;
    }
    Ok(model)
}
