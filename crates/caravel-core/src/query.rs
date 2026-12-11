use crate::{AdapterError, FieldKind, ModelMeta};

pub const DEFAULT_PER_PAGE: u64 = 25;
pub const MAX_PER_PAGE: u64 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDirection {
    Asc,
    Desc,
}

/// Equality filter on one allowlisted field. `value` is the raw client string;
/// it is parsed to the field's type by [`ListQuery::validate`] callers via
/// [`Filter::parse_value`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    pub field: String,
    pub value: String,
}

/// A parsed list request. Construct, then call [`ListQuery::validate`] before
/// handing it to a backend; adapters must call it themselves as well.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListQuery {
    /// 1-based.
    pub page: u64,
    pub per_page: u64,
    pub sort: Option<(String, SortDirection)>,
    pub filters: Vec<Filter>,
    /// Case-insensitive substring search over `searchable` fields.
    pub search: Option<String>,
}

impl Default for ListQuery {
    fn default() -> Self {
        Self { page: 1, per_page: DEFAULT_PER_PAGE, sort: None, filters: vec![], search: None }
    }
}

impl ListQuery {
    /// Check the query against the model's allowlists.
    pub fn validate(&self, meta: &ModelMeta) -> Result<(), AdapterError> {
        if self.page == 0 {
            return Err(AdapterError::BadRequest("page must be >= 1".into()));
        }
        if self.per_page == 0 || self.per_page > MAX_PER_PAGE {
            return Err(AdapterError::BadRequest(format!("per_page must be between 1 and {MAX_PER_PAGE}")));
        }
        if let Some((field, _)) = &self.sort {
            match meta.field(field) {
                Some(f) if f.sortable => {}
                _ => return Err(AdapterError::BadRequest(format!("cannot sort by '{field}'"))),
            }
        }
        for filter in &self.filters {
            match meta.field(&filter.field) {
                Some(f) if f.filterable => {
                    filter.parse_value(f.kind).map_err(AdapterError::BadRequest)?;
                }
                _ => {
                    return Err(AdapterError::BadRequest(format!("cannot filter by '{}'", filter.field)));
                }
            }
        }
        if self.search.is_some() && !meta.fields.iter().any(|f| f.searchable) {
            return Err(AdapterError::BadRequest("this model has no searchable fields".into()));
        }
        Ok(())
    }
}

impl Filter {
    /// Parse the raw string into a JSON value of the field's type.
    pub fn parse_value(&self, kind: FieldKind) -> Result<serde_json::Value, String> {
        use serde_json::Value;
        match kind {
            FieldKind::Integer => self
                .value
                .parse::<i64>()
                .map(Value::from)
                .map_err(|_| format!("filter '{}' expects an integer", self.field)),
            FieldKind::Boolean => match self.value.as_str() {
                "true" | "1" => Ok(Value::Bool(true)),
                "false" | "0" => Ok(Value::Bool(false)),
                _ => Err(format!("filter '{}' expects true or false", self.field)),
            },
            FieldKind::String
            | FieldKind::Text
            | FieldKind::Date
            | FieldKind::Time
            | FieldKind::DateTime
            | FieldKind::Decimal
            | FieldKind::Enum
            | FieldKind::Uuid => Ok(Value::String(self.value.clone())),
            FieldKind::Json => Err(format!("filter '{}' does not support JSON values", self.field)),
        }
    }
}
