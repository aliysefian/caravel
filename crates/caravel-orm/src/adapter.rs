use std::marker::PhantomData;
use std::sync::Arc;

use async_trait::async_trait;
use caravel_core::{
    AdapterError, Export, FieldKind, Filter, FilterOperator, JsonMap, ListQuery, ModelAdapter, ModelMeta,
    Page, PayloadMode, Record, RowCaller, RowOp, RowPolicy, SortDirection, ValidationErrors, etag,
    validate_payload, validate_record,
};
use sea_orm::entity::prelude::{ChronoTime, Date, DateTimeUtc, Decimal, Uuid};
use sea_orm::sea_query::{Condition, Expr, ExprTrait, Func, LikeExpr};
use sea_orm::{
    ActiveModelBehavior, ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection,
    DatabaseTransaction, DbBackend, DbErr, EntityName, EntityTrait, FromQueryResult, IntoActiveModel, Order,
    PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, SqlErr, Value,
};

use crate::AdminModel;

type ActiveOf<M> = <<M as AdminModel>::Entity as EntityTrait>::ActiveModel;

/// Typed CRUD for one [`AdminModel`], exposed through the type-erased
/// [`ModelAdapter`] trait. All SQL is built with SeaQuery and bound as
/// parameters; client-supplied names are only ever resolved through
/// [`AdminModel::column_by_name`] after passing the metadata allowlists.
pub struct SeaAdapter<M> {
    db: DatabaseConnection,
    row_policy: Option<Arc<dyn RowPolicy>>,
    _model: PhantomData<fn() -> M>,
}

impl<M> SeaAdapter<M> {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db, row_policy: None, _model: PhantomData }
    }

    /// Attach a row-level policy (ADR-0020). Rows the policy hides are
    /// indistinguishable from missing ones (404, never 403); superuser callers
    /// bypass it. The same policy type can back a REST resource's `scope`.
    pub fn with_row_policy(mut self, policy: impl RowPolicy) -> Self {
        self.row_policy = Some(Arc::new(policy));
        self
    }

    /// The policy condition for this caller and operation, or `None` when
    /// unrestricted. Superusers bypass every policy, exactly as at model level.
    fn policy_condition(&self, caller: &RowCaller, op: RowOp) -> Option<Condition> {
        if caller.is_superuser {
            return None;
        }
        self.row_policy.as_ref().and_then(|policy| policy.condition(caller, op))
    }

    /// The SELECT shared by [`ModelAdapter::list`] and [`ModelAdapter::export`]:
    /// validated filters, search, the row-policy condition and the deterministic
    /// order (query sort, tie-broken on the primary key). No pagination is applied.
    fn build_select(
        &self,
        query: &ListQuery,
        policy: Option<Condition>,
    ) -> Result<sea_orm::query::Select<M::Entity>, AdapterError>
    where
        M: AdminModel,
    {
        query.validate(&M::META)?;
        let mut select = M::Entity::find();
        if let Some(policy) = policy {
            select = select.filter(policy);
        }

        for filter in &query.filters {
            // validate() guarantees the field exists and is filterable.
            let field = M::META.field(&filter.field).expect("validated");
            let col = M::column_by_name(&filter.field).expect("derive keeps these in sync");
            let values = filter
                .values
                .iter()
                .map(|raw| to_value(filter, raw, field.kind))
                .collect::<Result<Vec<_>, _>>()?;
            select = match filter.operator {
                FilterOperator::Exact if values.len() == 1 => select.filter(col.eq(values[0].clone())),
                FilterOperator::Exact => select.filter(col.is_in(values)),
                FilterOperator::Gte => select.filter(col.gte(values[0].clone())),
                FilterOperator::Lte => select.filter(col.lte(values[0].clone())),
                // `FilterOperator` is `#[non_exhaustive]`: a variant added in a future framework
                // release must fail closed, never silently drop the filter.
                _ => {
                    return Err(AdapterError::BadRequest(format!(
                        "unsupported filter operator for field '{}'",
                        filter.field
                    )));
                }
            };
        }

        if let Some(term) = query.search.as_deref().filter(|s| !s.is_empty()) {
            if let Some(index) = M::META.full_text {
                select = select.filter(full_text_condition::<M>(self.db.get_database_backend(), index, term));
            } else {
                // LOWER(col) LIKE lower(pattern): the same case-insensitive behaviour on SQLite and PostgreSQL
                // (plain LIKE is case-insensitive only on SQLite).
                let pattern = format!("%{}%", escape_like(&term.to_lowercase()));
                let mut any = Condition::any();
                for field in M::META.fields.iter().filter(|f| f.searchable) {
                    let col = M::column_by_name(field.name).expect("derive keeps these in sync");
                    any = any
                        .add(Func::lower(Expr::col(col)).like(LikeExpr::new(pattern.clone()).escape('\\')));
                }
                select = select.filter(any);
            }
        }

        let (sort_col, dir) = match &query.sort {
            Some((name, dir)) => (M::column_by_name(name).expect("validated"), *dir),
            None => (M::pk_column(), SortDirection::Desc),
        };
        let order = match dir {
            SortDirection::Asc => Order::Asc,
            SortDirection::Desc => Order::Desc,
        };
        // Tie-break on the primary key so pagination and exports are deterministic.
        Ok(select.order_by(sort_col, order.clone()).order_by(M::pk_column(), order))
    }
}

fn internal(e: DbErr) -> AdapterError {
    // Details go to the log only; clients get a generic message.
    tracing::error!(error = %e, "database error");
    AdapterError::Internal(e.to_string())
}

/// Turn constraint failures the *client* can cause into a 422 with a readable message instead
/// of a 500. Everything else stays an internal error (logged, never shown).
fn write_error(e: DbErr) -> AdapterError {
    if is_unique_violation(&e) {
        constraint("A record with the same unique value already exists.")
    } else if is_foreign_key_violation(&e) {
        constraint("A related record does not exist.")
    } else {
        internal(e)
    }
}

fn delete_error(e: DbErr) -> AdapterError {
    if is_foreign_key_violation(&e) {
        constraint("This record is still referenced by other records and cannot be deleted.")
    } else {
        internal(e)
    }
}

fn is_unique_violation(e: &DbErr) -> bool {
    matches!(e.sql_err(), Some(SqlErr::UniqueConstraintViolation(_)))
}

/// SeaORM classifies SQLite error codes 787/1555/2067, but SQLite reports `ON DELETE RESTRICT`
/// violations as extended code 1811 (`SQLITE_CONSTRAINT_TRIGGER`) with the ordinary message, which it
/// does not recognise; fall back to the message.
///
/// This is the framework's *single* foreign-key classifier (M6-02 audit): every surface that maps a
/// database error to a 409 must use it, so the two backends can never diverge by accident.
pub fn is_foreign_key_violation(e: &DbErr) -> bool {
    matches!(e.sql_err(), Some(SqlErr::ForeignKeyConstraintViolation(_)))
        || e.to_string().contains("FOREIGN KEY constraint failed")
}

fn constraint(message: &str) -> AdapterError {
    let mut errors = caravel_core::ValidationErrors::new();
    errors.add(caravel_core::ValidationErrors::NON_FIELD, message);
    AdapterError::Validation(errors)
}

fn to_value(filter: &Filter, raw: &str, kind: FieldKind) -> Result<Value, AdapterError> {
    use serde_json::Value as J;
    match filter.parse_value(raw, kind).map_err(AdapterError::BadRequest)? {
        // Fail closed (M6-02 audit): a JSON number that is not an integer binds as SQL NULL, which
        // would silently turn the filter into an always-false condition. `Filter::parse_value` only
        // produces numbers for integer kinds (via `str::parse::<i64>()`), so this arm is unreachable
        // through the request path today; reject explicitly rather than bind a silent NULL.
        J::Number(n) => n
            .as_i64()
            .map(|n| Value::BigInt(Some(n)))
            .ok_or_else(|| AdapterError::BadRequest(format!("invalid value for filter '{}'", filter.field))),
        J::Bool(b) => Ok(Value::Bool(Some(b))),
        J::String(s) => string_to_value(kind, &s)
            .ok_or_else(|| AdapterError::BadRequest(format!("invalid value for filter '{}'", filter.field))),
        J::Object(_) | J::Array(_) | J::Null => {
            Err(AdapterError::BadRequest("unsupported filter value".into()))
        }
    }
}

fn string_to_value(kind: FieldKind, raw: &str) -> Option<Value> {
    match kind {
        FieldKind::Date => raw.parse::<Date>().ok().map(|value| Value::ChronoDate(Some(value))),
        FieldKind::Time => raw.parse::<ChronoTime>().ok().map(|value| Value::ChronoTime(Some(value))),
        FieldKind::DateTime => {
            raw.parse::<DateTimeUtc>().ok().map(|value| Value::ChronoDateTimeUtc(Some(value)))
        }
        FieldKind::Decimal => raw.parse::<Decimal>().ok().map(|value| Value::Decimal(Some(value))),
        FieldKind::Uuid => raw.parse::<Uuid>().ok().map(|value| Value::Uuid(Some(value))),
        FieldKind::String | FieldKind::Text | FieldKind::Enum => Some(Value::String(Some(raw.to_owned()))),
        _ => None,
    }
}

fn json_to_value(v: &serde_json::Value, kind: FieldKind) -> Result<Value, AdapterError> {
    use serde_json::Value as J;
    if kind == FieldKind::Json {
        return Ok(Value::Json(Some(Box::new(v.clone()))));
    }
    match v {
        // Fail closed (M6-02 audit): like [`to_value`], a JSON number that is not an integer would
        // bind as SQL NULL and silently empty the result. Callers pass server-rendered records or
        // DTO-typed payloads, so this is unreachable today; reject explicitly rather than bind NULL.
        J::Number(n) => n
            .as_i64()
            .map(|n| Value::BigInt(Some(n)))
            .ok_or_else(|| AdapterError::BadRequest("invalid value: expected an integer".into())),
        J::Bool(b) => Ok(Value::Bool(Some(*b))),
        J::String(s) => Ok(string_to_value(kind, s).expect("model serialization matches field metadata")),
        J::Array(_) | J::Object(_) => unreachable!("only JSON fields serialize arrays or objects"),
        J::Null => unreachable!("null handled by caller"),
    }
}

/// Validate a complete active model using declarative rules, custom hooks and
/// database-backed uniqueness checks. The database constraint remains the
/// final authority for races; this preflight provides field-keyed 422 errors.
pub async fn validate_candidate<M, C>(db: &C, record: &JsonMap) -> Result<(), AdapterError>
where
    M: AdminModel + FromQueryResult,
    C: ConnectionTrait,
{
    let mut errors = ValidationErrors::new();
    if let Err(declarative) = validate_record(&M::META, record) {
        errors.extend(declarative);
    }
    M::run_validators(record, &mut errors);
    validate_unique::<M, C>(db, record, &mut errors).await?;
    errors.into_result().map_err(AdapterError::Validation)
}

async fn validate_unique<M, C>(
    db: &C,
    record: &JsonMap,
    errors: &mut ValidationErrors,
) -> Result<(), AdapterError>
where
    M: AdminModel + FromQueryResult,
    C: ConnectionTrait,
{
    let primary_key = M::META.primary_key();
    let exclude = record
        .get(primary_key.name)
        .filter(|value| !value.is_null())
        .map(|value| json_to_value(value, primary_key.kind))
        .transpose()?;

    for field in M::META.fields.iter().filter(|field| field.unique) {
        let Some(value) = record.get(field.name).filter(|value| !value.is_null()) else { continue };
        let column = M::column_by_name(field.name).expect("derive keeps metadata and columns in sync");
        let mut query = M::Entity::find().filter(column.eq(json_to_value(value, field.kind)?));
        if let Some(pk) = exclude.clone() {
            query = query.filter(M::pk_column().ne(pk));
        }
        if query.count(db).await.map_err(internal)? > 0 {
            errors.add(field.name, "A record with this value already exists.");
        }
    }

    for fields in M::META.unique_together {
        let values = fields
            .iter()
            .map(|name| M::META.field(name).and_then(|field| record.get(*name).map(|value| (field, value))))
            .collect::<Option<Vec<_>>>();
        let Some(values) = values.filter(|values| values.iter().all(|(_, value)| !value.is_null())) else {
            continue;
        };
        let mut condition = Condition::all();
        for (field, value) in values {
            let column = M::column_by_name(field.name).expect("derive keeps metadata and columns in sync");
            condition = condition.add(column.eq(json_to_value(value, field.kind)?));
        }
        let mut query = M::Entity::find().filter(condition);
        if let Some(pk) = exclude.clone() {
            query = query.filter(M::pk_column().ne(pk));
        }
        if query.count(db).await.map_err(internal)? > 0 {
            errors.add(
                ValidationErrors::NON_FIELD,
                format!("The fields {} must form a unique set.", fields.join(", ")),
            );
        }
    }
    Ok(())
}

/// "The row still looks exactly like this": every column equal to the values previously read (as the
/// record rendered by [`AdminModel::to_record`]). Used as an extra `WHERE` on the write itself, so the
/// compare-and-write is one atomic SQL statement, not check-then-act. Shared by the admin adapter and REST.
///
/// Returns `Err` only if the record carries a value the field metadata cannot represent (a non-integer
/// JSON number on an integer column); callers pass server-rendered records, so this is unreachable in
/// practice — the error exists so the value can never bind as a silent SQL NULL (M6-02 audit).
pub fn unchanged<M: AdminModel>(record: &JsonMap) -> Result<Condition, AdapterError> {
    let mut all = Condition::all();
    for f in M::META.fields {
        let col = M::column_by_name(f.name).expect("derive keeps these in sync");
        all = match record.get(f.name) {
            None | Some(serde_json::Value::Null) => all.add(col.is_null()),
            Some(v) => all.add(col.eq(json_to_value(v, f.kind)?)),
        };
    }
    Ok(all)
}

fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn quoted_identifier(name: &str) -> String {
    debug_assert!(name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
    format!("\"{name}\"")
}

fn full_text_condition<M: AdminModel>(
    backend: DbBackend,
    index: &str,
    term: &str,
) -> sea_orm::sea_query::SimpleExpr {
    match backend {
        DbBackend::Sqlite => {
            // Quote the whole term as one FTS phrase so client input cannot
            // inject MATCH operators or malformed FTS syntax.
            let phrase = format!("\"{}\"", term.replace('"', "\"\""));
            let pk = quoted_identifier(M::META.primary_key().name);
            let index = quoted_identifier(index);
            Expr::cust_with_values(
                format!("{pk} IN (SELECT rowid FROM {index} WHERE {index} MATCH ?)"),
                [phrase],
            )
        }
        DbBackend::Postgres => {
            let document = M::META
                .fields
                .iter()
                .filter(|field| field.searchable)
                .map(|field| format!("coalesce({}, '')", quoted_identifier(field.name)))
                .collect::<Vec<_>>()
                .join(" || ' ' || ");
            Expr::cust_with_values(
                format!("to_tsvector('simple', {document}) @@ phraseto_tsquery('simple', $1)"),
                [term.to_owned()],
            )
        }
        _ => unreachable!("Caravel currently supports SQLite and PostgreSQL"),
    }
}

impl<M> SeaAdapter<M>
where
    M: AdminModel + FromQueryResult,
    ActiveOf<M>: ActiveModelTrait<Entity = M::Entity> + ActiveModelBehavior + Send,
    M: IntoActiveModel<ActiveOf<M>>,
{
    /// Typed adapters accept any displayable id for ergonomic direct use. The
    /// type-erased admin interface uses the string form from the URL.
    pub async fn get(&self, caller: &RowCaller, id: impl ToString) -> Result<Record, AdapterError> {
        let policy = self.policy_condition(caller, RowOp::Read);
        self.find_on(&self.db, &id.to_string(), policy.as_ref()).await.map(|model| model.to_record())
    }

    pub async fn update(
        &self,
        caller: &RowCaller,
        id: impl ToString,
        payload: JsonMap,
        partial: bool,
        expected_etag: Option<&str>,
    ) -> Result<Record, AdapterError> {
        let policy = self.policy_condition(caller, RowOp::Write);
        self.update_on(&self.db, &id.to_string(), payload, partial, expected_etag, policy.as_ref()).await
    }

    pub async fn delete(
        &self,
        caller: &RowCaller,
        id: impl ToString,
        expected_etag: Option<&str>,
    ) -> Result<(), AdapterError> {
        let policy = self.policy_condition(caller, RowOp::Write);
        self.delete_on(&self.db, &id.to_string(), expected_etag, policy.as_ref()).await
    }

    fn pk(raw: &str) -> Result<Value, AdapterError> {
        M::parse_pk(raw).ok_or(AdapterError::NotFound)
    }

    async fn exists_on(
        &self,
        db: &impl ConnectionTrait,
        id: &str,
        policy: Option<&Condition>,
    ) -> Result<bool, AdapterError> {
        let mut select = M::Entity::find().filter(M::pk_column().eq(Self::pk(id)?));
        if let Some(policy) = policy {
            select = select.filter(policy.clone());
        }
        Ok(select.count(db).await.map_err(internal)? > 0)
    }

    async fn find_on(
        &self,
        db: &impl ConnectionTrait,
        id: &str,
        policy: Option<&Condition>,
    ) -> Result<M, AdapterError> {
        let mut select = M::Entity::find().filter(M::pk_column().eq(Self::pk(id)?));
        if let Some(policy) = policy {
            select = select.filter(policy.clone());
        }
        select.one(db).await.map_err(internal)?.ok_or(AdapterError::NotFound)
    }

    async fn create_on(
        &self,
        db: &impl ConnectionTrait,
        caller: &RowCaller,
        payload: JsonMap,
    ) -> Result<Record, AdapterError> {
        let mut clean = validate_payload(&M::META, &payload, PayloadMode::Full)?;
        caravel_core::apply_create_policy(self.row_policy.as_deref(), caller, &mut clean)?;
        let mut active = <ActiveOf<M> as ActiveModelTrait>::default();
        M::prepare_create(&mut active);
        M::apply(&mut active, &clean)?;
        let candidate = M::active_record(&active);
        validate_candidate::<M, _>(db, &candidate).await?;
        let model = active.insert(db).await.map_err(write_error)?;
        Ok(model.to_record())
    }

    async fn update_on(
        &self,
        db: &impl ConnectionTrait,
        id: &str,
        payload: JsonMap,
        partial: bool,
        expected_etag: Option<&str>,
        policy: Option<&Condition>,
    ) -> Result<Record, AdapterError> {
        let mode = if partial { PayloadMode::Partial } else { PayloadMode::Full };
        let clean = validate_payload(&M::META, &payload, mode)?;
        // A row the policy hides is NotFound here, before any etag check: its
        // existence is not revealed (a stale If-Match cannot probe past it).
        let existing = self.find_on(db, id, policy).await?;
        let before = existing.to_record();
        if expected_etag.is_some_and(|e| e != etag(&before)) {
            return Err(AdapterError::Conflict);
        }
        let mut active = existing.into_active_model();
        M::apply(&mut active, &clean)?;
        if !active.is_changed() {
            return Ok(before);
        }
        let candidate = M::active_record(&active);
        validate_candidate::<M, _>(db, &candidate).await?;
        let mut update = M::Entity::update(active).validate().map_err(internal)?;
        if let Some(policy) = policy {
            update = update.filter(policy.clone());
        }
        if expected_etag.is_some() {
            update = update.filter(unchanged::<M>(&before)?);
        }
        match update.exec(db).await {
            Ok(model) => Ok(model.to_record()),
            Err(DbErr::RecordNotUpdated) => {
                if self.exists_on(db, id, policy).await? {
                    Err(AdapterError::Conflict)
                } else {
                    Err(AdapterError::NotFound)
                }
            }
            Err(e) => Err(write_error(e)),
        }
    }

    async fn delete_on(
        &self,
        db: &impl ConnectionTrait,
        id: &str,
        expected_etag: Option<&str>,
        policy: Option<&Condition>,
    ) -> Result<(), AdapterError> {
        let mut del = M::Entity::delete_many().filter(M::pk_column().eq(Self::pk(id)?));
        if let Some(policy) = policy {
            del = del.filter(policy.clone());
        }
        if let Some(expected) = expected_etag {
            // Same rule as updates: a policy-hidden row is NotFound, not Conflict.
            let existing = self.find_on(db, id, policy).await?;
            let before = existing.to_record();
            if etag(&before) != expected {
                return Err(AdapterError::Conflict);
            }
            del = del.filter(unchanged::<M>(&before)?);
        }
        let res = del.exec(db).await.map_err(delete_error)?;
        if res.rows_affected > 0 {
            Ok(())
        } else if self.exists_on(db, id, policy).await? {
            Err(AdapterError::Conflict)
        } else {
            Err(AdapterError::NotFound)
        }
    }
}

#[async_trait]
impl<M> ModelAdapter for SeaAdapter<M>
where
    M: AdminModel + IntoActiveModel<ActiveOf<M>> + FromQueryResult,
    ActiveOf<M>: ActiveModelTrait<Entity = M::Entity> + ActiveModelBehavior + Send,
{
    fn meta(&self) -> &'static ModelMeta {
        &M::META
    }

    fn table_name(&self) -> String {
        M::Entity::default().table_name().to_owned()
    }

    async fn list(&self, caller: &RowCaller, query: &ListQuery) -> Result<Page, AdapterError> {
        let select = self.build_select(query, self.policy_condition(caller, RowOp::Read))?;
        let total = select.clone().count(&self.db).await.map_err(internal)?;
        let offset = (query.page - 1)
            .checked_mul(query.per_page)
            .filter(|o| *o <= i64::MAX as u64)
            .ok_or_else(|| AdapterError::BadRequest("page out of range".into()))?;
        let rows = select.limit(query.per_page).offset(offset).all(&self.db).await.map_err(internal)?;
        Ok(Page {
            results: rows.iter().map(M::to_record).collect(),
            total,
            page: query.page,
            per_page: query.per_page,
        })
    }

    async fn export(&self, caller: &RowCaller, query: &ListQuery, max: u64) -> Result<Export, AdapterError> {
        let select = self.build_select(query, self.policy_condition(caller, RowOp::Read))?;
        // Fetch one extra row to detect truncation without a second COUNT query.
        let rows = select.limit(max.saturating_add(1)).all(&self.db).await.map_err(internal)?;
        let truncated = rows.len() as u64 > max;
        let take = usize::try_from(max).unwrap_or(usize::MAX);
        let records = rows.into_iter().take(take).map(|m| M::to_record(&m)).collect();
        Ok(Export { records, truncated })
    }

    async fn get(&self, caller: &RowCaller, id: &str) -> Result<Record, AdapterError> {
        let policy = self.policy_condition(caller, RowOp::Read);
        Ok(self.find_on(&self.db, id, policy.as_ref()).await?.to_record())
    }

    async fn get_in(
        &self,
        caller: &RowCaller,
        txn: &DatabaseTransaction,
        id: &str,
    ) -> Result<Record, AdapterError> {
        let policy = self.policy_condition(caller, RowOp::Read);
        Ok(self.find_on(txn, id, policy.as_ref()).await?.to_record())
    }

    async fn lookup(&self, caller: &RowCaller, ids: &[String]) -> Result<Vec<Record>, AdapterError> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let values = ids
            .iter()
            .map(|id| {
                Self::pk(id).map_err(|error| match error {
                    AdapterError::NotFound => AdapterError::BadRequest("invalid record id".into()),
                    other => other,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut select = M::Entity::find().filter(M::pk_column().is_in(values));
        if let Some(policy) = self.policy_condition(caller, RowOp::Read) {
            select = select.filter(policy);
        }
        let rows = select.all(&self.db).await.map_err(internal)?;
        Ok(rows.iter().map(M::to_record).collect())
    }

    async fn create(&self, caller: &RowCaller, payload: JsonMap) -> Result<Record, AdapterError> {
        self.create_on(&self.db, caller, payload).await
    }

    async fn create_in(
        &self,
        caller: &RowCaller,
        txn: &DatabaseTransaction,
        payload: JsonMap,
    ) -> Result<Record, AdapterError> {
        self.create_on(txn, caller, payload).await
    }

    async fn update(
        &self,
        caller: &RowCaller,
        id: &str,
        payload: JsonMap,
        partial: bool,
        expected_etag: Option<&str>,
    ) -> Result<Record, AdapterError> {
        let policy = self.policy_condition(caller, RowOp::Write);
        self.update_on(&self.db, id, payload, partial, expected_etag, policy.as_ref()).await
    }

    async fn update_in(
        &self,
        caller: &RowCaller,
        txn: &DatabaseTransaction,
        id: &str,
        payload: JsonMap,
        partial: bool,
        expected_etag: Option<&str>,
    ) -> Result<Record, AdapterError> {
        let policy = self.policy_condition(caller, RowOp::Write);
        self.update_on(txn, id, payload, partial, expected_etag, policy.as_ref()).await
    }

    async fn delete(
        &self,
        caller: &RowCaller,
        id: &str,
        expected_etag: Option<&str>,
    ) -> Result<(), AdapterError> {
        let policy = self.policy_condition(caller, RowOp::Write);
        self.delete_on(&self.db, id, expected_etag, policy.as_ref()).await
    }

    async fn delete_in(
        &self,
        caller: &RowCaller,
        txn: &DatabaseTransaction,
        id: &str,
        expected_etag: Option<&str>,
    ) -> Result<(), AdapterError> {
        let policy = self.policy_condition(caller, RowOp::Write);
        self.delete_on(txn, id, expected_etag, policy.as_ref()).await
    }
}
