use crate::{AdapterError, FieldKind, ModelMeta};

pub const DEFAULT_PER_PAGE: u64 = 25;
pub const MAX_PER_PAGE: u64 = 100;
pub const MAX_FILTERS: usize = 32;
pub const MAX_FILTER_VALUES: usize = 50;
pub const MAX_QUERY_VALUE_CHARS: usize = 500;
pub const MAX_SEARCH_CHARS: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDirection {
    Asc,
    Desc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FilterOperator {
    Exact,
    Gte,
    Lte,
}

/// Filter on one allowlisted field. Exact filters accept multiple values and
/// use OR/`IN` semantics; range filters accept exactly one value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    pub field: String,
    pub operator: FilterOperator,
    pub values: Vec<String>,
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
    /// Search over `searchable` fields. Models with `full_text` configured use
    /// backend-native full-text search; other models use substring matching.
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
        if self.filters.len() > MAX_FILTERS {
            return Err(AdapterError::BadRequest(format!("at most {MAX_FILTERS} filters are allowed")));
        }
        for filter in &self.filters {
            match meta.field(&filter.field) {
                Some(f) if f.filterable => {
                    if filter.values.is_empty() || filter.values.len() > MAX_FILTER_VALUES {
                        return Err(AdapterError::BadRequest(format!(
                            "filter '{}' must contain between 1 and {MAX_FILTER_VALUES} values",
                            filter.field
                        )));
                    }
                    if filter.operator != FilterOperator::Exact && filter.values.len() != 1 {
                        return Err(AdapterError::BadRequest(format!(
                            "range filter '{}' accepts exactly one value",
                            filter.field
                        )));
                    }
                    if filter.operator != FilterOperator::Exact && !supports_range(f.kind) {
                        return Err(AdapterError::BadRequest(format!(
                            "filter '{}' does not support ranges",
                            filter.field
                        )));
                    }
                    for value in &filter.values {
                        if value.is_empty() || value.chars().count() > MAX_QUERY_VALUE_CHARS {
                            return Err(AdapterError::BadRequest(format!(
                                "filter '{}' has an empty or overlong value",
                                filter.field
                            )));
                        }
                        // PostgreSQL text cannot hold a NUL: asking for one would be a database error.
                        if value.contains('\0') {
                            return Err(AdapterError::BadRequest(format!(
                                "filter '{}' must not contain a NUL character",
                                filter.field
                            )));
                        }
                        filter.parse_value(value, f.kind).map_err(AdapterError::BadRequest)?;
                    }
                }
                _ => {
                    return Err(AdapterError::BadRequest(format!("cannot filter by '{}'", filter.field)));
                }
            }
        }
        if let Some(search) = &self.search {
            if !meta.fields.iter().any(|f| f.searchable) {
                return Err(AdapterError::BadRequest("this model has no searchable fields".into()));
            }
            if search.is_empty() || search.chars().count() > MAX_SEARCH_CHARS {
                return Err(AdapterError::BadRequest(format!(
                    "search must contain between 1 and {MAX_SEARCH_CHARS} characters"
                )));
            }
            if search.contains('\0') {
                return Err(AdapterError::BadRequest("search must not contain a NUL character".into()));
            }
        }
        Ok(())
    }
}

pub fn supports_range(kind: FieldKind) -> bool {
    matches!(
        kind,
        FieldKind::Integer | FieldKind::Date | FieldKind::Time | FieldKind::DateTime | FieldKind::Decimal
    )
}

impl Filter {
    /// Parse the raw string into a JSON value of the field's type.
    pub fn parse_value(&self, raw: &str, kind: FieldKind) -> Result<serde_json::Value, String> {
        use serde_json::Value;
        match kind {
            FieldKind::Integer => raw
                .parse::<i64>()
                .map(Value::from)
                .map_err(|_| format!("filter '{}' expects an integer", self.field)),
            FieldKind::Boolean => match raw {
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
            | FieldKind::Uuid => Ok(Value::String(raw.to_owned())),
            FieldKind::File | FieldKind::Image => {
                Err(format!("filter '{}' does not support files", self.field))
            }
            FieldKind::Json => Err(format!("filter '{}' does not support JSON values", self.field)),
        }
    }
}
