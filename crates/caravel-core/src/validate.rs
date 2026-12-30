use serde_json::Value;
use std::str::FromStr;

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

/// Validate the values present in a complete candidate record without applying
/// payload allowlist or required-field rules. ORM integrations use this after
/// merging a PATCH with the stored row so range and pattern rules see the final
/// value rather than only the submitted fragment.
pub fn validate_record(meta: &ModelMeta, record: &JsonMap) -> Result<(), ValidationErrors> {
    let mut errors = ValidationErrors::new();
    for field in meta.fields {
        if let Some(value) = record.get(field.name)
            && let Err(message) = validate_value(field, value)
        {
            errors.add(field.name, message);
        }
    }
    errors.into_result()
}

fn validate_value(field: &FieldMeta, value: &Value) -> Result<Value, String> {
    if value.is_null() {
        return if field.nullable { Ok(Value::Null) } else { Err("This field may not be null.".into()) };
    }
    let cleaned = match field.kind {
        FieldKind::Boolean => value.as_bool().map(Value::Bool).ok_or_else(|| "Must be true or false.".into()),
        FieldKind::Integer => value.as_i64().map(Value::from).ok_or_else(|| "Must be an integer.".into()),
        FieldKind::Date => {
            let raw = string_value(value, "Must be an ISO 8601 date (YYYY-MM-DD).")?;
            chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d")
                .map(|_| Value::String(raw.to_owned()))
                .map_err(|_| "Must be an ISO 8601 date (YYYY-MM-DD).".into())
        }
        FieldKind::Time => {
            let raw = string_value(value, "Must be an ISO 8601 time (HH:MM:SS).")?;
            chrono::NaiveTime::parse_from_str(raw, "%H:%M:%S%.f")
                .map(|time| Value::String(time.to_string()))
                .map_err(|_| "Must be an ISO 8601 time (HH:MM:SS).".into())
        }
        FieldKind::DateTime => {
            let raw = string_value(value, "Must be an ISO 8601 date-time.")?;
            chrono::DateTime::parse_from_rfc3339(raw)
                .map(|_| Value::String(raw.to_owned()))
                .map_err(|_| "Must be an ISO 8601 date-time with a timezone.".into())
        }
        FieldKind::Decimal => validate_decimal(field, value),
        FieldKind::Enum => {
            let raw = string_value(value, "Must be one of the available choices.")?;
            field
                .choices
                .iter()
                .any(|choice| choice.value == raw)
                .then(|| Value::String(raw.to_owned()))
                .ok_or_else(|| "Must be one of the available choices.".into())
        }
        FieldKind::Uuid => {
            let raw = string_value(value, "Must be a valid UUID.")?;
            uuid::Uuid::parse_str(raw)
                .map(|uuid| Value::String(uuid.hyphenated().to_string()))
                .map_err(|_| "Must be a valid UUID.".into())
        }
        FieldKind::Json => Ok(value.clone()),
        // The upload endpoints write file fields; clients cannot, because they are not editable.
        FieldKind::String | FieldKind::Text | FieldKind::File | FieldKind::Image => {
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
    }?;
    validate_constraints(field, &cleaned)?;
    Ok(cleaned)
}

fn validate_constraints(field: &FieldMeta, value: &Value) -> Result<(), String> {
    if let Some(pattern) = field.pattern {
        let text = value.as_str().expect("pattern only applies to string fields");
        let regex = regex::Regex::new(pattern).expect("derive validates regex patterns");
        if !regex.is_match(text) {
            return Err("Enter a value in the required format.".into());
        }
    }
    match field.kind {
        FieldKind::Integer => {
            check_bounds(value.as_i64().expect("validated integer"), field, |raw| raw.parse::<i64>())
        }
        FieldKind::Decimal => check_bounds(
            rust_decimal::Decimal::from_str(value.as_str().expect("validated decimal"))
                .expect("normalized decimal"),
            field,
            rust_decimal::Decimal::from_str,
        ),
        FieldKind::Date => check_bounds(
            chrono::NaiveDate::parse_from_str(value.as_str().expect("validated date"), "%Y-%m-%d")
                .expect("validated date"),
            field,
            |raw| chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d"),
        ),
        FieldKind::Time => check_bounds(
            chrono::NaiveTime::parse_from_str(value.as_str().expect("validated time"), "%H:%M:%S%.f")
                .expect("validated time"),
            field,
            |raw| chrono::NaiveTime::parse_from_str(raw, "%H:%M:%S%.f"),
        ),
        FieldKind::DateTime => check_bounds(
            chrono::DateTime::parse_from_rfc3339(value.as_str().expect("validated date-time"))
                .expect("validated date-time"),
            field,
            chrono::DateTime::parse_from_rfc3339,
        ),
        FieldKind::String
        | FieldKind::Text
        | FieldKind::Boolean
        | FieldKind::Enum
        | FieldKind::Uuid
        | FieldKind::Json
        | FieldKind::File
        | FieldKind::Image => Ok(()),
    }
}

fn check_bounds<T, E>(value: T, field: &FieldMeta, parse: impl Fn(&str) -> Result<T, E>) -> Result<(), String>
where
    T: PartialOrd,
{
    if let Some(raw) = field.min_value {
        let minimum = parse(raw).ok().expect("derive validates minimum values");
        if value < minimum {
            return Err(format!("Ensure this value is greater than or equal to {raw}."));
        }
    }
    if let Some(raw) = field.max_value {
        let maximum = parse(raw).ok().expect("derive validates maximum values");
        if value > maximum {
            return Err(format!("Ensure this value is less than or equal to {raw}."));
        }
    }
    Ok(())
}

fn string_value<'a>(value: &'a Value, message: &str) -> Result<&'a str, String> {
    value.as_str().ok_or_else(|| message.to_owned())
}

fn validate_decimal(field: &FieldMeta, value: &Value) -> Result<Value, String> {
    let raw = string_value(value, "Must be a decimal encoded as a string.")?;
    let decimal = rust_decimal::Decimal::from_str(raw).map_err(|_| "Must be a valid decimal.".to_owned())?;
    let normalized = decimal.to_string();
    let unsigned = normalized.strip_prefix('-').unwrap_or(&normalized);
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    let whole_digits = whole.trim_start_matches('0').len() as u32;
    let fraction_digits = fraction.len() as u32;
    let max_digits = field.max_digits.expect("decimal metadata includes max_digits");
    let decimal_places = field.decimal_places.expect("decimal metadata includes decimal_places");
    let total_digits = (whole_digits + fraction_digits).max(1);
    if fraction_digits > decimal_places || total_digits > max_digits {
        return Err(format!(
            "Ensure this value has at most {max_digits} digits in total and {decimal_places} decimal places."
        ));
    }
    Ok(Value::String(normalized))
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
            max_digits: None,
            decimal_places: None,
            min_value: None,
            max_value: None,
            pattern: None,
            choices: &[],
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
            max_bytes: None,
            accept: &[],
        },
        FieldMeta {
            name: "title",
            label: "Title",
            kind: FieldKind::String,
            max_length: Some(5),
            max_digits: None,
            decimal_places: None,
            min_value: None,
            max_value: None,
            pattern: None,
            choices: &[],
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
            max_bytes: None,
            accept: &[],
        },
        FieldMeta {
            name: "note",
            label: "Note",
            kind: FieldKind::Text,
            max_length: None,
            max_digits: None,
            decimal_places: None,
            min_value: None,
            max_value: None,
            pattern: None,
            choices: &[],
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
            max_bytes: None,
            accept: &[],
        },
        FieldMeta {
            name: "live",
            label: "Live",
            kind: FieldKind::Boolean,
            max_length: None,
            max_digits: None,
            decimal_places: None,
            min_value: None,
            max_value: None,
            pattern: None,
            choices: &[],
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
            max_bytes: None,
            accept: &[],
        },
    ];
    const META: ModelMeta = ModelMeta {
        name: "T",
        slug: "ts",
        verbose_name: "T",
        verbose_name_plural: "Ts",
        fields: FIELDS,
        unique_together: &[],
        full_text: None,
        nested: &[],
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

    fn extended_field(kind: FieldKind) -> FieldMeta {
        FieldMeta {
            name: "value",
            label: "Value",
            kind,
            max_length: None,
            max_digits: (kind == FieldKind::Decimal).then_some(5),
            decimal_places: (kind == FieldKind::Decimal).then_some(2),
            min_value: None,
            max_value: None,
            pattern: None,
            choices: if kind == FieldKind::Enum {
                &[crate::ChoiceMeta { value: "open", label: "Open" }]
            } else {
                &[]
            },
            nullable: false,
            primary_key: false,
            auto: false,
            editable: true,
            blank: false,
            sortable: true,
            filterable: false,
            searchable: false,
            foreign_key: None,
            unique: false,
            max_bytes: None,
            accept: &[],
        }
    }

    #[test]
    fn validates_and_normalizes_extended_field_values() {
        for (kind, input, expected) in [
            (FieldKind::Date, json!("2026-12-11"), json!("2026-12-11")),
            (FieldKind::Time, json!("08:30:00.500"), json!("08:30:00.500")),
            (FieldKind::DateTime, json!("2026-12-11T08:30:00+03:30"), json!("2026-12-11T08:30:00+03:30")),
            (FieldKind::Decimal, json!("001.20"), json!("1.20")),
            (FieldKind::Enum, json!("open"), json!("open")),
            (
                FieldKind::Uuid,
                json!("550E8400-E29B-41D4-A716-446655440000"),
                json!("550e8400-e29b-41d4-a716-446655440000"),
            ),
        ] {
            assert_eq!(validate_value(&extended_field(kind), &input).unwrap(), expected);
        }
    }

    #[test]
    fn rejects_hostile_extended_field_values() {
        for (kind, input) in [
            (FieldKind::Date, json!("2026-02-31")),
            (FieldKind::Time, json!("25:00:00")),
            (FieldKind::DateTime, json!("2026-12-11 08:30:00")),
            (FieldKind::Decimal, json!("9999.99")),
            (FieldKind::Decimal, json!(1.25)),
            (FieldKind::Enum, json!("' OR 1=1 --")),
            (FieldKind::Uuid, json!("not-a-uuid")),
        ] {
            assert!(validate_value(&extended_field(kind), &input).is_err(), "{kind:?}: {input}");
        }
    }

    #[test]
    fn validates_ranges_and_patterns() {
        let mut integer = extended_field(FieldKind::Integer);
        integer.min_value = Some("-2");
        integer.max_value = Some("4");
        assert!(validate_value(&integer, &json!(-2)).is_ok());
        assert!(validate_value(&integer, &json!(4)).is_ok());
        assert!(validate_value(&integer, &json!(-3)).unwrap_err().contains("greater than"));
        assert!(validate_value(&integer, &json!(5)).unwrap_err().contains("less than"));

        let mut decimal = extended_field(FieldKind::Decimal);
        decimal.min_value = Some("1.25");
        decimal.max_value = Some("9.5");
        assert_eq!(validate_value(&decimal, &json!("01.25")).unwrap(), json!("1.25"));
        assert!(validate_value(&decimal, &json!("9.51")).is_err());

        let mut date = extended_field(FieldKind::Date);
        date.min_value = Some("2026-01-01");
        date.max_value = Some("2026-12-31");
        assert!(validate_value(&date, &json!("2026-06-01")).is_ok());
        assert!(validate_value(&date, &json!("2025-12-31")).is_err());

        let mut text = extended_field(FieldKind::String);
        text.max_length = Some(20);
        text.pattern = Some("^[a-z][a-z0-9_]+$");
        assert!(validate_value(&text, &json!("valid_2")).is_ok());
        assert_eq!(
            validate_value(&text, &json!("'; DROP TABLE x; --")).unwrap_err(),
            "Enter a value in the required format."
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
                filters: vec![Filter {
                    field: "title".into(),
                    operator: crate::FilterOperator::Exact,
                    values: vec!["x".into()],
                }],
                ..Default::default()
            },
            ListQuery {
                filters: vec![Filter {
                    field: "live".into(),
                    operator: crate::FilterOperator::Exact,
                    values: vec!["maybe".into()],
                }],
                ..Default::default()
            },
            ListQuery { page: 0, ..Default::default() },
            ListQuery { per_page: 101, ..Default::default() },
        ] {
            assert!(matches!(bad.validate(&META), Err(AdapterError::BadRequest(_))), "{bad:?}");
        }
    }
}
