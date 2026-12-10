use serde_json::Value;

use crate::{FieldKind, FieldMeta, JsonMap, ModelMeta, ValidationErrors};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayloadMode {
    /// Create or full replacement: every required editable field must be present.
    Full,
    /// Partial update: only supplied fields are checked.
    Partial,
}

/// Validate a client payload against model metadata and return the cleaned
/// map, containing only editable fields.
///
/// Rejects: unknown keys, read-only/auto fields (mass assignment), wrong types,
/// over-long strings, NUL bytes, blank required strings, missing required
/// fields (in [`PayloadMode::Full`]) and `null` for non-nullable fields.
pub fn validate_payload(
    meta: &ModelMeta,
    payload: &JsonMap,
    mode: PayloadMode,
) -> Result<JsonMap, ValidationErrors> {
    let mut errors = ValidationErrors::new();
    let mut clean = JsonMap::new();

    for key in payload.keys() {
        match meta.field(key) {
            Some(f) if f.editable => {}
            Some(_) => errors.add(key, "This field is read-only."),
            None => errors.add(key, "Unknown field."),
        }
    }

    for field in meta.fields.iter().filter(|f| f.editable) {
        match payload.get(field.name) {
            None => {
                if mode == PayloadMode::Full && field.required() {
                    errors.add(field.name, "This field is required.");
                }
            }
            Some(value) => match validate_value(field, value) {
                Ok(v) => {
                    clean.insert(field.name.to_owned(), v);
                }
                Err(msg) => errors.add(field.name, msg),
            },
        }
    }

    errors.into_result().map(|()| clean)
}

fn validate_value(field: &FieldMeta, value: &Value) -> Result<Value, String> {
    if value.is_null() {
        return if field.nullable { Ok(Value::Null) } else { Err("This field may not be null.".into()) };
    }
    match field.kind {
        FieldKind::Boolean => value.as_bool().map(Value::Bool).ok_or_else(|| "Must be true or false.".into()),
        FieldKind::Integer => value.as_i64().map(Value::from).ok_or_else(|| "Must be an integer.".into()),
        FieldKind::String | FieldKind::Text => {
            let s = value.as_str().ok_or("Must be a string.")?;
            if s.contains('\0') {
                return Err("Null characters are not allowed.".into());
            }
            if !field.blank && !field.nullable && s.trim().is_empty() {
                return Err("This field may not be blank.".into());
            }
            if let Some(max) = field.max_length {
                let len = s.chars().count();
                if len > max {
                    return Err(format!(
                        "Ensure this field has no more than {max} characters (it has {len})."
                    ));
                }
            }
            Ok(Value::String(s.to_owned()))
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const FIELDS: &[FieldMeta] = &[
        FieldMeta {
            name: "id",
            label: "Id",
            kind: FieldKind::Integer,
            max_length: None,
            nullable: false,
            primary_key: true,
            auto: true,
            editable: false,
            blank: false,
            sortable: true,
            filterable: false,
            searchable: false,
            foreign_key: None,
            unique: false,
        },
        FieldMeta {
            name: "title",
            label: "Title",
            kind: FieldKind::String,
            max_length: Some(5),
            nullable: false,
            primary_key: false,
            auto: false,
            editable: true,
            blank: false,
            sortable: true,
            filterable: false,
            searchable: true,
            foreign_key: None,
            unique: false,
        },
        FieldMeta {
            name: "note",
            label: "Note",
            kind: FieldKind::Text,
            max_length: None,
            nullable: true,
            primary_key: false,
            auto: false,
            editable: true,
            blank: true,
            sortable: false,
            filterable: false,
            searchable: false,
            foreign_key: None,
            unique: false,
        },
        FieldMeta {
            name: "live",
            label: "Live",
            kind: FieldKind::Boolean,
            max_length: None,
            nullable: false,
            primary_key: false,
            auto: false,
            editable: true,
            blank: false,
            sortable: true,
            filterable: true,
            searchable: false,
            foreign_key: None,
            unique: false,
        },
    ];
    const META: ModelMeta = ModelMeta {
        name: "T",
        slug: "ts",
        verbose_name: "T",
        verbose_name_plural: "Ts",
        fields: FIELDS,
        unique_together: &[],
    };

    fn obj(v: serde_json::Value) -> JsonMap {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn accepts_valid_full_payload() {
        let out =
            validate_payload(&META, &obj(json!({"title":"abc","live":true})), PayloadMode::Full).unwrap();
        assert_eq!(out, obj(json!({"title":"abc","live":true})));
    }

    #[test]
    fn rejects_missing_required_in_full_but_not_partial() {
        let e = validate_payload(&META, &obj(json!({"title":"abc"})), PayloadMode::Full).unwrap_err();
        assert!(e.get("live").is_some());
        assert!(validate_payload(&META, &obj(json!({"title":"abc"})), PayloadMode::Partial).is_ok());
    }

    #[test]
    fn rejects_mass_assignment_and_unknown_fields() {
        let e = validate_payload(
            &META,
            &obj(json!({"title":"a","live":true,"id":99,"evil":1})),
            PayloadMode::Full,
        )
        .unwrap_err();
        assert!(e.get("id").is_some());
        assert!(e.get("evil").is_some());
    }

    #[test]
    fn rejects_bad_types_length_blank_null_and_nul() {
        for (payload, field) in [
            (json!({"title":"toolong","live":true}), "title"),
            (json!({"title":"   ","live":true}), "title"),
            (json!({"title":"a\u{0}b","live":true}), "title"),
            (json!({"title":null,"live":true}), "title"),
            (json!({"title":5,"live":true}), "title"),
            (json!({"title":"a","live":"yes"}), "live"),
        ] {
            let e = validate_payload(&META, &obj(payload), PayloadMode::Full).unwrap_err();
            assert!(e.get(field).is_some(), "{field}");
        }
    }

    #[test]
    fn length_counts_chars_not_bytes() {
        assert!(
            validate_payload(&META, &obj(json!({"title":"ééééé","live":true})), PayloadMode::Full).is_ok()
        );
    }

    #[test]
    fn nullable_accepts_null_and_blank() {
        assert!(
            validate_payload(&META, &obj(json!({"title":"a","live":true,"note":null})), PayloadMode::Full)
                .is_ok()
        );
        assert!(
            validate_payload(&META, &obj(json!({"title":"a","live":true,"note":""})), PayloadMode::Full)
                .is_ok()
        );
    }

    #[test]
    fn list_query_allowlists() {
        use crate::{AdapterError, Filter, ListQuery, SortDirection};
        let ok = ListQuery { sort: Some(("title".into(), SortDirection::Asc)), ..Default::default() };
        assert!(ok.validate(&META).is_ok());
        for bad in [
            ListQuery { sort: Some(("note".into(), SortDirection::Asc)), ..Default::default() },
            ListQuery { sort: Some(("id; DROP TABLE x".into(), SortDirection::Asc)), ..Default::default() },
            ListQuery {
                filters: vec![Filter { field: "title".into(), value: "x".into() }],
                ..Default::default()
            },
            ListQuery {
                filters: vec![Filter { field: "live".into(), value: "maybe".into() }],
                ..Default::default()
            },
            ListQuery { page: 0, ..Default::default() },
            ListQuery { per_page: 101, ..Default::default() },
        ] {
            assert!(matches!(bad.validate(&META), Err(AdapterError::BadRequest(_))), "{bad:?}");
        }
    }
}
