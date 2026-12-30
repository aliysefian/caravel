use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{
    Data, DeriveInput, Error, Expr, ExprLit, ExprUnary, Fields, GenericArgument, Lit, LitInt, LitStr,
    PathArguments, Result, Type, UnOp,
};

#[derive(Default)]
struct ModelAttrs {
    name: Option<LitStr>,
    slug: Option<LitStr>,
    verbose_name: Option<LitStr>,
    verbose_name_plural: Option<LitStr>,
    unique_together: Vec<LitStr>,
    clean: Option<LitStr>,
    full_text: Option<LitStr>,
    nested: Vec<LitStr>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Integer,
    String,
    Boolean,
    Date,
    Time,
    DateTime,
    Decimal,
    Enum,
    Uuid,
    Json,
    File,
    Image,
}

struct Field {
    ident: syn::Ident,
    ty: Type,
    label: String,
    kind: Kind,
    text: bool,
    nullable: bool,
    max_length: Option<usize>,
    max_digits: Option<u32>,
    decimal_places: Option<u32>,
    min_value: Option<LitStr>,
    max_value: Option<LitStr>,
    pattern: Option<LitStr>,
    validator: Option<LitStr>,
    choices: Vec<(LitStr, LitStr)>,
    primary_key: bool,
    auto: bool,
    read_only: bool,
    blank: bool,
    no_sort: bool,
    filterable: bool,
    searchable: bool,
    fk: Option<LitStr>,
    fk_table: Option<LitStr>,
    fk_column: Option<LitStr>,
    unique: bool,
    max_bytes: Option<LitInt>,
    accept: Option<LitStr>,
}

pub fn expand(input: DeriveInput) -> Result<TokenStream> {
    let ident = &input.ident;
    if !input.generics.params.is_empty() {
        return Err(Error::new_spanned(&input.generics, "AdminModel does not support generics"));
    }
    let attrs = parse_model_attrs(&input)?;
    let fields = match &input.data {
        Data::Struct(s) => match &s.fields {
            Fields::Named(n) => n.named.iter().map(parse_field).collect::<Result<Vec<_>>>()?,
            _ => return Err(Error::new_spanned(ident, "AdminModel requires a struct with named fields")),
        },
        _ => return Err(Error::new_spanned(ident, "AdminModel can only be derived for structs")),
    };

    let pks: Vec<_> = fields.iter().filter(|f| f.primary_key).collect();
    let pk = match pks.as_slice() {
        [pk] => *pk,
        [] => {
            return Err(Error::new_spanned(
                ident,
                "AdminModel requires exactly one `#[sea_orm(primary_key)]` field (none found)",
            ));
        }
        _ => {
            return Err(Error::new_spanned(ident, "AdminModel does not support composite primary keys"));
        }
    };
    if pk.nullable || !matches!((pk.kind, pk.auto), (Kind::Integer, true) | (Kind::Uuid, false)) {
        return Err(Error::new_spanned(
            &pk.ident,
            "the primary key must be a non-optional auto-incrementing integer or a non-auto UUID",
        ));
    }

    let unique_together = attrs
        .unique_together
        .iter()
        .map(|lit| {
            let names: Vec<_> = lit.value().split(',').map(str::trim).map(str::to_owned).collect();
            if names.len() < 2
                || names.iter().any(|n| !fields.iter().any(|f| f.ident == n.as_str()))
                || names.iter().collect::<std::collections::BTreeSet<_>>().len() != names.len()
            {
                return Err(Error::new_spanned(
                    lit,
                    "unique_together needs two or more distinct model fields",
                ));
            }
            let names: Vec<_> = names.iter().map(|n| LitStr::new(n, lit.span())).collect();
            Ok(quote! { &[#(#names),*] })
        })
        .collect::<Result<Vec<_>>>()?;

    let name = attrs.name.ok_or_else(|| {
        Error::new(Span::call_site(), "missing `#[admin(name = \"...\", slug = \"...\")]` on the struct")
    })?;
    let slug = attrs.slug.ok_or_else(|| {
        Error::new(Span::call_site(), "missing `slug` in `#[admin(name = \"...\", slug = \"...\")]`")
    })?;
    if !slug.value().chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        || slug.value().is_empty()
    {
        return Err(Error::new_spanned(&slug, "slug must be non-empty lowercase ASCII [a-z0-9_-]"));
    }
    // Both are part of the storage keys, whose column is limited.
    if slug.value().len() > 60 && fields.iter().any(Field::is_file) {
        return Err(Error::new_spanned(
            &slug,
            "the slug of a model with file fields has at most 60 characters",
        ));
    }
    let mut seen_nested = std::collections::BTreeSet::new();
    for lit in &attrs.nested {
        if lit.value().is_empty()
            || !lit
                .value()
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        {
            return Err(Error::new_spanned(
                lit,
                "nested must name a model slug: non-empty lowercase ASCII [a-z0-9_-]",
            ));
        }
        if !seen_nested.insert(lit.value()) {
            return Err(Error::new_spanned(lit, "this nested relation is already declared on this model"));
        }
    }
    let verbose = attrs.verbose_name.map_or_else(|| name.value(), |l| l.value());
    let verbose_plural = attrs.verbose_name_plural.map_or_else(|| format!("{verbose}s"), |l| l.value());
    let full_text = if let Some(name) = attrs.full_text {
        let value = name.value();
        let mut chars = value.chars();
        if !matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
            || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err(Error::new_spanned(
                &name,
                "full_text must be a SQL identifier [A-Za-z_][A-Za-z0-9_]*",
            ));
        }
        if !fields.iter().any(|field| field.searchable) {
            return Err(Error::new_spanned(
                &name,
                "full_text requires at least one #[admin(searchable)] field",
            ));
        }
        quote! { ::core::option::Option::Some(#name) }
    } else {
        quote! { ::core::option::Option::None }
    };

    let field_metas = fields.iter().map(field_meta);
    let json_entries = fields.iter().map(|f| {
        let (id, n) = (&f.ident, f.ident.to_string());
        if f.kind == Kind::Decimal {
            if f.nullable {
                quote! {
                    map.insert(
                        #n.to_owned(),
                        ::caravel_orm::serde_json::json!(
                            self.#id.as_ref().map(|value| value.normalize().to_string())
                        ),
                    );
                }
            } else {
                quote! {
                    map.insert(
                        #n.to_owned(),
                        ::caravel_orm::serde_json::json!(self.#id.normalize().to_string()),
                    );
                }
            }
        } else {
            quote! { map.insert(#n.to_owned(), ::caravel_orm::serde_json::json!(self.#id)); }
        }
    });
    let column_arms = fields.iter().map(|f| {
        let n = f.ident.to_string();
        let variant = pascal(&n);
        quote! { #n => ::core::option::Option::Some(Column::#variant), }
    });
    let apply_stmts = fields.iter().filter(|f| !f.primary_key && !f.read_only).map(|f| {
        let (id, n, ty) = (&f.ident, f.ident.to_string(), &f.ty);
        quote! {
            if let ::core::option::Option::Some(v) = values.get(#n) {
                match ::caravel_orm::serde_json::from_value::<#ty>(v.clone()) {
                    ::core::result::Result::Ok(x) => {
                        active.#id = ::caravel_orm::sea_orm::ActiveValue::Set(x);
                    }
                    ::core::result::Result::Err(_) => errors.add(#n, "Invalid value."),
                }
            }
        }
    });
    let active_entries = fields.iter().map(|f| {
        let (id, name) = (&f.ident, f.ident.to_string());
        let value = if f.kind == Kind::Decimal {
            if f.nullable {
                quote!(::caravel_orm::serde_json::json!(
                    value.as_ref().map(|value| value.normalize().to_string())
                ))
            } else {
                quote!(::caravel_orm::serde_json::json!(value.normalize().to_string()))
            }
        } else {
            quote!(::caravel_orm::serde_json::json!(value))
        };
        quote! {
            match &active.#id {
                ::caravel_orm::sea_orm::ActiveValue::Set(value)
                | ::caravel_orm::sea_orm::ActiveValue::Unchanged(value) => {
                    map.insert(#name.to_owned(), #value);
                }
                ::caravel_orm::sea_orm::ActiveValue::NotSet => {}
            }
        }
    });
    let field_validators = fields
        .iter()
        .filter_map(|field| field.validator.as_ref().map(|validator| (field, validator)))
        .map(|(field, validator)| {
            let name = field.ident.to_string();
            let ty = &field.ty;
            let path: syn::Path = validator.parse()?;
            Ok(quote! {
                if let ::core::option::Option::Some(raw) = values.get(#name)
                    && let ::core::result::Result::Ok(value) =
                        ::caravel_orm::serde_json::from_value::<#ty>(raw.clone())
                    && let ::core::result::Result::Err(message) = #path(&value)
                {
                    errors.add(#name, message);
                }
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let clean_hook = if let Some(clean) = attrs.clean {
        let path: syn::Path = clean.parse()?;
        quote!(#path(values, errors);)
    } else {
        quote!()
    };
    let pk_variant = pascal(&pk.ident.to_string());
    let parse_pk = match pk.kind {
        Kind::Integer => quote! {
            raw.parse::<i64>().ok().map(|value| ::caravel_orm::sea_orm::Value::BigInt(Some(value)))
        },
        Kind::Uuid => quote! {
            raw.parse::<::caravel_orm::sea_orm::prelude::Uuid>()
                .ok()
                .map(|value| ::caravel_orm::sea_orm::Value::Uuid(Some(value)))
        },
        _ => unreachable!("primary-key kind checked above"),
    };
    let prepare_create = if pk.kind == Kind::Uuid {
        quote! {
            ::caravel_orm::sea_orm::ActiveModelTrait::set(
                active,
                Column::#pk_variant,
                ::caravel_orm::sea_orm::Value::Uuid(::core::option::Option::Some(
                    ::caravel_orm::sea_orm::prelude::Uuid::new_v4(),
                )),
            );
        }
    } else {
        quote! {}
    };
    let model_name = &name;
    let model_slug = &slug;
    let nested_lits = &attrs.nested;
    let verbose_lit = LitStr::new(&verbose, Span::call_site());
    let plural_lit = LitStr::new(&verbose_plural, Span::call_site());

    Ok(quote! {
        impl ::caravel_orm::AdminModel for #ident {
            type Entity = Entity;

            const META: ::caravel_orm::ModelMeta = ::caravel_orm::ModelMeta {
                name: #model_name,
                slug: #model_slug,
                verbose_name: #verbose_lit,
                verbose_name_plural: #plural_lit,
                fields: &[ #(#field_metas),* ],
                unique_together: &[ #(#unique_together),* ],
                full_text: #full_text,
                nested: &[ #(#nested_lits),* ],
            };

            fn to_record(&self) -> ::caravel_orm::JsonMap {
                let mut map = ::caravel_orm::JsonMap::new();
                #(#json_entries)*
                map
            }

            fn active_record(active: &ActiveModel) -> ::caravel_orm::JsonMap {
                let mut map = ::caravel_orm::JsonMap::new();
                #(#active_entries)*
                map
            }

            fn run_validators(
                values: &::caravel_orm::JsonMap,
                errors: &mut ::caravel_orm::ValidationErrors,
            ) {
                #(#field_validators)*
                #clean_hook
            }

            fn column_by_name(name: &str) -> ::core::option::Option<Column> {
                match name {
                    #(#column_arms)*
                    _ => ::core::option::Option::None,
                }
            }

            fn pk_column() -> Column {
                Column::#pk_variant
            }

            fn parse_pk(raw: &str) -> ::core::option::Option<::caravel_orm::sea_orm::Value> {
                #parse_pk
            }

            fn prepare_create<A>(active: &mut A)
            where
                A: ::caravel_orm::sea_orm::ActiveModelTrait<Entity = Self::Entity>,
            {
                #prepare_create
            }

            fn apply(
                active: &mut ActiveModel,
                values: &::caravel_orm::JsonMap,
            ) -> ::core::result::Result<(), ::caravel_orm::ValidationErrors> {
                let mut errors = ::caravel_orm::ValidationErrors::new();
                #(#apply_stmts)*
                errors.into_result()
            }
        }
    })
}

fn pascal(s: &str) -> syn::Ident {
    let mut out = String::new();
    for part in s.split('_').filter(|p| !p.is_empty()) {
        let mut c = part.chars();
        if let Some(first) = c.next() {
            out.extend(first.to_uppercase());
            out.push_str(c.as_str());
        }
    }
    format_ident!("{}", out)
}

fn field_meta(f: &Field) -> TokenStream {
    let name = f.ident.to_string();
    let label = &f.label;
    let kind = match (f.kind, f.text) {
        (Kind::Integer, _) => quote!(Integer),
        (Kind::Boolean, _) => quote!(Boolean),
        (Kind::String, true) => quote!(Text),
        (Kind::String, false) => quote!(String),
        (Kind::Date, _) => quote!(Date),
        (Kind::Time, _) => quote!(Time),
        (Kind::DateTime, _) => quote!(DateTime),
        (Kind::Decimal, _) => quote!(Decimal),
        (Kind::Enum, _) => quote!(Enum),
        (Kind::Uuid, _) => quote!(Uuid),
        (Kind::Json, _) => quote!(Json),
        (Kind::File, _) => quote!(File),
        (Kind::Image, _) => quote!(Image),
    };
    let max = match f.max_length {
        Some(n) => quote!(::core::option::Option::Some(#n)),
        None => quote!(::core::option::Option::None),
    };
    let (nullable, pk) = (f.nullable, f.primary_key);
    let auto = f.auto || (f.primary_key && f.kind == Kind::Uuid);
    let max_digits = f
        .max_digits
        .map_or_else(|| quote!(::core::option::Option::None), |n| quote!(::core::option::Option::Some(#n)));
    let decimal_places = f
        .decimal_places
        .map_or_else(|| quote!(::core::option::Option::None), |n| quote!(::core::option::Option::Some(#n)));
    let min_value = f.min_value.as_ref().map_or_else(
        || quote!(::core::option::Option::None),
        |value| quote!(::core::option::Option::Some(#value)),
    );
    let max_value = f.max_value.as_ref().map_or_else(
        || quote!(::core::option::Option::None),
        |value| quote!(::core::option::Option::Some(#value)),
    );
    let pattern = f.pattern.as_ref().map_or_else(
        || quote!(::core::option::Option::None),
        |value| quote!(::core::option::Option::Some(#value)),
    );
    let choices = f
        .choices
        .iter()
        .map(|(value, label)| quote!(::caravel_orm::ChoiceMeta { value: #value, label: #label }));
    // Files are written by the upload endpoints only, never as text in a request body.
    let editable = !f.primary_key && !f.read_only && !f.is_file();
    let blank = f.blank;
    let sortable = !f.no_sort && !(f.kind == Kind::String && f.text) && f.kind != Kind::Json && !f.is_file();
    let (filterable, searchable) = (f.filterable, f.searchable);
    let fk = if let Some(model) = &f.fk {
        let table = f.fk_table.as_ref().unwrap_or(model);
        let column = f.fk_column.as_ref().map_or_else(|| LitStr::new("id", model.span()), Clone::clone);
        quote!(::core::option::Option::Some(::caravel_orm::ForeignKeyMeta { model: #model, table: #table, column: #column }))
    } else {
        quote!(::core::option::Option::None)
    };
    let unique = f.unique;
    let max_bytes = match &f.max_bytes {
        Some(n) => quote!(::core::option::Option::Some(#n)),
        None if f.is_file() => quote!(::core::option::Option::Some(#DEFAULT_FILE_BYTES)),
        None => quote!(::core::option::Option::None),
    };
    let accept = f.extensions();
    quote! {
        ::caravel_orm::FieldMeta {
            name: #name, label: #label,
            kind: ::caravel_orm::FieldKind::#kind,
            max_length: #max, max_digits: #max_digits, decimal_places: #decimal_places,
            min_value: #min_value, max_value: #max_value, pattern: #pattern,
            choices: &[#(#choices),*], nullable: #nullable, primary_key: #pk, auto: #auto,
            editable: #editable, blank: #blank, sortable: #sortable,
            filterable: #filterable, searchable: #searchable,
            foreign_key: #fk, unique: #unique,
            max_bytes: #max_bytes, accept: &[#(#accept),*],
        }
    }
}

fn parse_model_attrs(input: &DeriveInput) -> Result<ModelAttrs> {
    let mut out = ModelAttrs::default();
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("admin")) {
        attr.parse_nested_meta(|m| {
            let slot = if m.path.is_ident("name") {
                &mut out.name
            } else if m.path.is_ident("slug") {
                &mut out.slug
            } else if m.path.is_ident("verbose_name") {
                &mut out.verbose_name
            } else if m.path.is_ident("verbose_name_plural") {
                &mut out.verbose_name_plural
            } else if m.path.is_ident("unique_together") {
                out.unique_together.push(m.value()?.parse()?);
                return Ok(());
            } else if m.path.is_ident("clean") {
                &mut out.clean
            } else if m.path.is_ident("full_text") {
                &mut out.full_text
            } else if m.path.is_ident("nested") {
                out.nested.push(m.value()?.parse()?);
                return Ok(());
            } else {
                return Err(m.error(
                    "unknown struct-level admin attribute; expected name, slug, verbose_name, verbose_name_plural, unique_together, clean, full_text, nested",
                ));
            };
            *slot = Some(m.value()?.parse()?);
            Ok(())
        })?;
    }
    Ok(out)
}

fn parse_field(f: &syn::Field) -> Result<Field> {
    let ident = f.ident.clone().expect("named field");
    let (kind, nullable) = classify(&f.ty)?;
    let mut out = Field {
        label: label_from(&ident.to_string()),
        ident,
        ty: f.ty.clone(),
        kind,
        text: false,
        nullable,
        max_length: None,
        max_digits: None,
        decimal_places: None,
        min_value: None,
        max_value: None,
        pattern: None,
        validator: None,
        choices: vec![],
        primary_key: false,
        auto: false,
        read_only: false,
        blank: false,
        no_sort: false,
        filterable: false,
        searchable: false,
        fk: None,
        fk_table: None,
        fk_column: None,
        unique: false,
        max_bytes: None,
        accept: None,
    };

    // SeaORM's own attribute tells us about the primary key; everything else in
    // it is SeaORM's business and is skipped without interpretation.
    for attr in f.attrs.iter().filter(|a| a.path().is_ident("sea_orm")) {
        let mut auto_increment = None;
        attr.parse_nested_meta(|m| {
            if m.path.is_ident("primary_key") {
                out.primary_key = true;
            } else if m.path.is_ident("auto_increment") {
                let b: syn::LitBool = m.value()?.parse()?;
                auto_increment = Some(b.value);
            } else if m.input.peek(syn::Token![=]) {
                let _: syn::Expr = m.value()?.parse()?;
            }
            Ok(())
        })?;
        if out.primary_key {
            out.auto = auto_increment.unwrap_or(true);
        }
    }

    for attr in f.attrs.iter().filter(|a| a.path().is_ident("admin")) {
        attr.parse_nested_meta(|m| {
            let p = &m.path;
            if p.is_ident("max_length") {
                let n: LitInt = m.value()?.parse()?;
                let v: usize = n.base10_parse()?;
                if v == 0 {
                    return Err(Error::new_spanned(n, "max_length must be greater than 0"));
                }
                out.max_length = Some(v);
            } else if p.is_ident("max_digits") {
                let n: LitInt = m.value()?.parse()?;
                let v: u32 = n.base10_parse()?;
                if v == 0 {
                    return Err(Error::new_spanned(n, "max_digits must be greater than 0"));
                }
                out.max_digits = Some(v);
            } else if p.is_ident("decimal_places") {
                let n: LitInt = m.value()?.parse()?;
                out.decimal_places = Some(n.base10_parse()?);
            } else if p.is_ident("choices") {
                let spec: LitStr = m.value()?.parse()?;
                out.choices = parse_choices(&spec)?;
            } else if p.is_ident("min") {
                out.min_value = Some(parse_bound(m.value()?.parse()?)?);
            } else if p.is_ident("max") {
                out.max_value = Some(parse_bound(m.value()?.parse()?)?);
            } else if p.is_ident("pattern") {
                let pattern: LitStr = m.value()?.parse()?;
                regex::Regex::new(&pattern.value())
                    .map_err(|error| Error::new_spanned(&pattern, format!("invalid regex pattern: {error}")))?;
                out.pattern = Some(pattern);
            } else if p.is_ident("validator") {
                let validator: LitStr = m.value()?.parse()?;
                let _: syn::Path = validator.parse()?;
                out.validator = Some(validator);
            } else if p.is_ident("label") {
                out.label = m.value()?.parse::<LitStr>()?.value();
            } else if p.is_ident("text") {
                out.text = true;
            } else if p.is_ident("blank") {
                out.blank = true;
            } else if p.is_ident("read_only") {
                out.read_only = true;
            } else if p.is_ident("no_sort") {
                out.no_sort = true;
            } else if p.is_ident("filterable") {
                out.filterable = true;
            } else if p.is_ident("searchable") {
                out.searchable = true;
            } else if p.is_ident("fk") {
                out.fk = Some(m.value()?.parse()?);
            } else if p.is_ident("fk_table") {
                out.fk_table = Some(m.value()?.parse()?);
            } else if p.is_ident("fk_column") {
                out.fk_column = Some(m.value()?.parse()?);
            } else if p.is_ident("unique") {
                out.unique = true;
            } else if p.is_ident("file") || p.is_ident("image") {
                if out.is_file() {
                    return Err(m.error("a field is either a `file` or an `image`"));
                }
                if out.kind != Kind::String || !out.nullable {
                    return Err(Error::new_spanned(
                        &f.ty,
                        "file and image fields must be `Option<String>`: the record exists before its file does",
                    ));
                }
                out.kind = if p.is_ident("file") { Kind::File } else { Kind::Image };
            } else if p.is_ident("max_bytes") {
                let n: LitInt = m.value()?.parse()?;
                if !(1..=MAX_FILE_BYTES).contains(&n.base10_parse::<usize>()?) {
                    return Err(Error::new_spanned(n, "max_bytes must be between 1 and 33554432 (32 MiB)"));
                }
                out.max_bytes = Some(n);
            } else if p.is_ident("accept") {
                out.accept = Some(m.value()?.parse()?);
            } else {
                return Err(m.error(
                    "unknown admin attribute; expected max_length, max_digits, decimal_places, min, max, pattern, choices, validator, label, text, blank, read_only, no_sort, filterable, searchable, fk, fk_table, fk_column, unique, file, image, max_bytes, accept",
                ));
            }
            Ok(())
        })?;
    }

    check_file(&mut out, f)?;
    if out.kind == Kind::String {
        match (out.text, out.max_length) {
            (false, None) => {
                return Err(Error::new_spanned(
                    &f.ty,
                    "String fields must declare `#[admin(max_length = N)]` or `#[admin(text)]`",
                ));
            }
            (true, Some(_)) => {
                return Err(Error::new_spanned(&f.ty, "`text` and `max_length` are mutually exclusive"));
            }
            _ => {}
        }
    } else if !out.is_file() && (out.text || out.max_length.is_some() || out.blank || out.searchable) {
        return Err(Error::new_spanned(
            &f.ty,
            "`text`, `max_length`, `blank` and `searchable` only apply to String fields",
        ));
    }
    if out.kind == Kind::Decimal {
        match (out.max_digits, out.decimal_places) {
            (Some(max), Some(places)) if places <= max => {}
            (Some(_), Some(_)) => {
                return Err(Error::new_spanned(&f.ty, "decimal_places must not exceed max_digits"));
            }
            _ => {
                return Err(Error::new_spanned(
                    &f.ty,
                    "Decimal fields require `max_digits` and `decimal_places`",
                ));
            }
        }
    } else if out.max_digits.is_some() || out.decimal_places.is_some() {
        return Err(Error::new_spanned(&f.ty, "max_digits and decimal_places only apply to Decimal fields"));
    }
    if out.kind == Kind::Enum {
        if out.choices.is_empty() {
            return Err(Error::new_spanned(
                &f.ty,
                "enum fields require `#[admin(choices = \"value:Label,...\")]`",
            ));
        }
    } else if !out.choices.is_empty() {
        return Err(Error::new_spanned(&f.ty, "choices only apply to enum fields"));
    }
    if out.kind == Kind::Json && out.filterable {
        return Err(Error::new_spanned(
            &f.ty,
            "JSON fields cannot be filterable; define an explicit REST QuerySpec if the backend supports it",
        ));
    }
    if (out.min_value.is_some() || out.max_value.is_some())
        && !matches!(out.kind, Kind::Integer | Kind::Date | Kind::Time | Kind::DateTime | Kind::Decimal)
    {
        return Err(Error::new_spanned(
            &f.ty,
            "min and max only apply to integer, decimal, date, time and date-time fields",
        ));
    }
    validate_bounds(out.kind, out.min_value.as_ref(), out.max_value.as_ref())?;
    if out.pattern.is_some() && out.kind != Kind::String {
        return Err(Error::new_spanned(&f.ty, "pattern only applies to String fields"));
    }
    if out.validator.is_some() && (out.primary_key || out.read_only) {
        return Err(Error::new_spanned(&f.ty, "validator requires an editable non-primary-key field"));
    }
    if out.fk.is_some() {
        if !matches!(out.kind, Kind::Integer | Kind::Uuid) || out.primary_key || out.read_only {
            return Err(Error::new_spanned(
                &f.ty,
                "fk requires an editable non-primary-key integer or UUID field",
            ));
        }
        for value in [&out.fk, &out.fk_table, &out.fk_column].into_iter().flatten() {
            if value.value().is_empty()
                || !value.value().bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
            {
                return Err(Error::new_spanned(
                    value,
                    "fk identifiers must be non-empty ASCII [a-zA-Z0-9_-]",
                ));
            }
        }
    } else if out.fk_table.is_some() || out.fk_column.is_some() {
        return Err(Error::new_spanned(&f.ty, "fk_table and fk_column require fk"));
    }
    if out.unique && out.primary_key {
        return Err(Error::new_spanned(&f.ty, "primary keys are already unique"));
    }
    Ok(out)
}

/// The column of a file field holds a storage key of at most this length.
const FILE_KEY_CHARS: usize = 200;
const DEFAULT_FILE_BYTES: usize = 5 * 1024 * 1024;
/// `caravel_http::media::MAX_FILE_BYTES`: this crate depends on no runtime crate.
const MAX_FILE_BYTES: usize = 32 * 1024 * 1024;
/// The formats `caravel_http::media` recognises by their content.
const IMAGE_EXTENSIONS: [&str; 4] = ["gif", "jpg", "png", "webp"];

impl Field {
    fn is_file(&self) -> bool {
        matches!(self.kind, Kind::File | Kind::Image)
    }

    /// `accept`, normalised. Checked by [`check_file`].
    fn extensions(&self) -> Vec<String> {
        match &self.accept {
            Some(list) => list.value().split(',').map(|e| e.trim().replace("jpeg", "jpg")).collect(),
            None if self.kind == Kind::Image => IMAGE_EXTENSIONS.map(str::to_owned).to_vec(),
            None => vec![],
        }
    }
}

fn check_file(out: &mut Field, f: &syn::Field) -> Result<()> {
    if !out.is_file() {
        if out.max_bytes.is_some() || out.accept.is_some() {
            return Err(Error::new_spanned(
                &f.ty,
                "max_bytes and accept only apply to file and image fields",
            ));
        }
        return Ok(());
    }
    if out.text
        || out.blank
        || out.read_only
        || out.filterable
        || out.searchable
        || out.unique
        || out.max_length.is_some()
        || out.pattern.is_some()
        || out.validator.is_some()
        || out.fk.is_some()
    {
        return Err(Error::new_spanned(
            &f.ty,
            "file and image fields only take `label`, `max_bytes` and `accept`",
        ));
    }
    if out.ident.to_string().len() > 60 {
        return Err(Error::new_spanned(&out.ident, "the names of file fields have at most 60 characters"));
    }
    out.max_length = Some(FILE_KEY_CHARS);
    let Some(accept) = &out.accept else {
        return match out.kind {
            Kind::Image => Ok(()),
            _ => Err(Error::new_spanned(
                &f.ty,
                "file fields require `accept = \"pdf, txt, ...\"`: the extensions that may be uploaded",
            )),
        };
    };
    let list = out.extensions();
    let valid = |e: &String| {
        (1..=10).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    };
    let distinct = list.iter().collect::<std::collections::BTreeSet<_>>().len() == list.len();
    if !distinct || !list.iter().all(valid) {
        return Err(Error::new_spanned(
            accept,
            "accept must be a comma-separated list of distinct lowercase extensions without dots, like \"pdf, txt\"",
        ));
    }
    if out.kind == Kind::Image && !list.iter().all(|e| IMAGE_EXTENSIONS.contains(&e.as_str())) {
        return Err(Error::new_spanned(accept, "image fields accept gif, jpg, png and webp"));
    }
    Ok(())
}

fn parse_bound(expr: Expr) -> Result<LitStr> {
    let span = syn::spanned::Spanned::span(&expr);
    let value = match expr {
        Expr::Lit(ExprLit { lit: Lit::Str(value), .. }) => value.value(),
        Expr::Lit(ExprLit { lit: Lit::Int(value), .. }) => value.base10_digits().to_owned(),
        Expr::Lit(ExprLit { lit: Lit::Float(value), .. }) => value.base10_digits().to_owned(),
        Expr::Unary(ExprUnary { op: UnOp::Neg(_), expr, .. }) => match *expr {
            Expr::Lit(ExprLit { lit: Lit::Int(value), .. }) => format!("-{}", value.base10_digits()),
            Expr::Lit(ExprLit { lit: Lit::Float(value), .. }) => format!("-{}", value.base10_digits()),
            _ => return Err(Error::new(span, "range bounds must be string or numeric literals")),
        },
        _ => return Err(Error::new(span, "range bounds must be string or numeric literals")),
    };
    Ok(LitStr::new(&value, span))
}

fn validate_bounds(kind: Kind, min: Option<&LitStr>, max: Option<&LitStr>) -> Result<()> {
    macro_rules! parsed {
        ($ty:ty) => {{
            let lower = min
                .map(|v| {
                    v.value()
                        .parse::<$ty>()
                        .map_err(|_| Error::new_spanned(v, "invalid minimum for this field type"))
                })
                .transpose()?;
            let upper = max
                .map(|v| {
                    v.value()
                        .parse::<$ty>()
                        .map_err(|_| Error::new_spanned(v, "invalid maximum for this field type"))
                })
                .transpose()?;
            (lower, upper)
        }};
    }
    let ordered = match kind {
        Kind::Integer => {
            let (min, max) = parsed!(i64);
            min.zip(max).is_none_or(|(min, max)| min <= max)
        }
        Kind::Decimal => {
            let (min, max) = parsed!(rust_decimal::Decimal);
            min.zip(max).is_none_or(|(min, max)| min <= max)
        }
        Kind::Date => {
            let (min, max) = parsed!(chrono::NaiveDate);
            min.zip(max).is_none_or(|(min, max)| min <= max)
        }
        Kind::Time => {
            let (min, max) = parsed!(chrono::NaiveTime);
            min.zip(max).is_none_or(|(min, max)| min <= max)
        }
        Kind::DateTime => {
            let lower = min
                .map(|v| {
                    chrono::DateTime::parse_from_rfc3339(&v.value())
                        .map_err(|_| Error::new_spanned(v, "invalid minimum for this field type"))
                })
                .transpose()?;
            let upper = max
                .map(|v| {
                    chrono::DateTime::parse_from_rfc3339(&v.value())
                        .map_err(|_| Error::new_spanned(v, "invalid maximum for this field type"))
                })
                .transpose()?;
            lower.zip(upper).is_none_or(|(min, max)| min <= max)
        }
        Kind::String | Kind::Boolean | Kind::Enum | Kind::Uuid | Kind::Json | Kind::File | Kind::Image => {
            true
        }
    };
    if ordered {
        Ok(())
    } else {
        Err(Error::new_spanned(max.expect("both bounds exist"), "max must be greater than or equal to min"))
    }
}

fn label_from(name: &str) -> String {
    let mut s = name.replace('_', " ");
    if let Some(c) = s.get_mut(0..1) {
        c.make_ascii_uppercase();
    }
    s
}

fn parse_choices(spec: &LitStr) -> Result<Vec<(LitStr, LitStr)>> {
    let mut choices: Vec<(LitStr, LitStr)> = Vec::new();
    for item in spec.value().split(',') {
        let (value, label) = item.split_once(':').map_or_else(
            || (item.trim(), label_from(item.trim())),
            |(value, label)| (value.trim(), label.trim().to_owned()),
        );
        if value.is_empty() || label.is_empty() || choices.iter().any(|(v, _)| v.value() == value) {
            return Err(Error::new_spanned(
                spec,
                "choices must contain unique non-empty `value:Label` entries",
            ));
        }
        choices.push((LitStr::new(value, spec.span()), LitStr::new(&label, spec.span())));
    }
    Ok(choices)
}

/// Map a Rust type to a field kind, unwrapping a single `Option`.
fn classify(ty: &Type) -> Result<(Kind, bool)> {
    let unsupported =
        || Error::new_spanned(ty, "unsupported field type; see the AdminModel field type documentation");
    let Type::Path(p) = ty else { return Err(unsupported()) };
    let seg = p.path.segments.last().ok_or_else(unsupported)?;
    if seg.ident == "Option" {
        let PathArguments::AngleBracketed(args) = &seg.arguments else { return Err(unsupported()) };
        let Some(GenericArgument::Type(inner)) = args.args.first() else { return Err(unsupported()) };
        let (kind, nested) = classify(inner)?;
        if nested {
            return Err(unsupported());
        }
        return Ok((kind, true));
    }
    let name = seg.ident.to_string();
    if name == "DateTime" && matches!(seg.arguments, PathArguments::AngleBracketed(_)) {
        return Ok((Kind::DateTime, false));
    }
    if !matches!(seg.arguments, PathArguments::None) {
        return Err(unsupported());
    }
    match name.as_str() {
        "i32" | "i64" => Ok((Kind::Integer, false)),
        "String" => Ok((Kind::String, false)),
        "bool" => Ok((Kind::Boolean, false)),
        "Date" | "NaiveDate" | "ChronoDate" => Ok((Kind::Date, false)),
        "Time" | "NaiveTime" | "ChronoTime" => Ok((Kind::Time, false)),
        "DateTimeUtc" | "ChronoDateTimeUtc" => Ok((Kind::DateTime, false)),
        "Decimal" => Ok((Kind::Decimal, false)),
        "Uuid" => Ok((Kind::Uuid, false)),
        "Json" | "Value" => Ok((Kind::Json, false)),
        "f32" | "f64" | "u8" | "u16" | "u32" | "u64" | "u128" | "i8" | "i16" | "i128" | "usize" | "isize"
        | "char" => Err(unsupported()),
        _ => Ok((Kind::Enum, false)),
    }
}
