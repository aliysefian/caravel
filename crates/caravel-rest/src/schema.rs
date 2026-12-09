//! OpenAPI schema plumbing: collecting component schemas, deriving writable fields from a DTO's schema.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use utoipa::ToSchema;
use utoipa::openapi::RefOr;
use utoipa::openapi::schema::Schema;

pub type SchemaEntry = (String, RefOr<Schema>);

/// Component schemas gathered for one endpoint.
#[derive(Default)]
pub struct Schemas(Vec<SchemaEntry>);

impl Schemas {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register `T` (and everything it references); return a `$ref` to it.
    pub fn add<T: ToSchema>(&mut self) -> Value {
        T::schemas(&mut self.0);
        self.0.push((T::name().into_owned(), T::schema()));
        json!({ "$ref": format!("#/components/schemas/{}", T::name()) })
    }

    /// Register a hand-built schema under `name`.
    pub fn add_json(&mut self, name: &str, schema: Value) -> Value {
        let parsed: RefOr<Schema> = serde_json::from_value(schema).expect("framework-built schema is valid");
        self.0.push((name.to_owned(), parsed));
        json!({ "$ref": format!("#/components/schemas/{name}") })
    }

    pub fn into_vec(self) -> Vec<SchemaEntry> {
        self.0
    }
}

/// Names of the properties a client may send for DTO `T`: every property of its schema that is not
/// `readOnly`. `None` when the schema is not a plain object (flatten, `oneOf`, ...).
pub fn writable_fields<T: ToSchema>() -> Option<BTreeSet<String>> {
    let schema = serde_json::to_value(T::schema()).ok()?;
    if schema.get("type").and_then(Value::as_str) != Some("object") {
        return None;
    }
    if schema.get("allOf").is_some() || schema.get("oneOf").is_some() || schema.get("anyOf").is_some() {
        return None;
    }
    let props = schema.get("properties")?.as_object()?;
    Some(
        props
            .iter()
            .filter(|(_, p)| p.get("readOnly").and_then(Value::as_bool) != Some(true))
            .map(|(k, _)| k.clone())
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize, ToSchema)]
    #[allow(dead_code)]
    struct Dto {
        title: String,
        #[schema(read_only)]
        id: i32,
        note: Option<String>,
    }

    #[test]
    fn writable_excludes_read_only() {
        let w = writable_fields::<Dto>().expect("plain object");
        assert_eq!(w.into_iter().collect::<Vec<_>>(), vec!["note", "title"]);
    }

    #[test]
    fn ref_points_into_components() {
        let mut s = Schemas::new();
        assert_eq!(s.add::<Dto>()["$ref"], "#/components/schemas/Dto");
        assert!(s.into_vec().iter().any(|(n, _)| n == "Dto"));
    }
}
