use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{Data, DeriveInput, Error, Fields, GenericArgument, LitInt, LitStr, PathArguments, Result, Type};

#[derive(Default)]
struct ModelAttrs {
    name: Option<LitStr>,
    slug: Option<LitStr>,
    verbose_name: Option<LitStr>,
    verbose_name_plural: Option<LitStr>,
    unique_together: Vec<LitStr>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Integer,
    String,
    Boolean,
}

struct Field {
    ident: syn::Ident,
    ty: Type,
    label: String,
    kind: Kind,
    text: bool,
    nullable: bool,
    max_length: Option<usize>,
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
    if pk.kind != Kind::Integer || !pk.auto || pk.nullable {
        return Err(Error::new_spanned(
            &pk.ident,
            "the primary key must be a non-optional auto-incrementing integer (i32 or i64)",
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
    let verbose = attrs.verbose_name.map_or_else(|| name.value(), |l| l.value());
    let verbose_plural = attrs.verbose_name_plural.map_or_else(|| format!("{verbose}s"), |l| l.value());

    let field_metas = fields.iter().map(field_meta);
    let json_entries = fields.iter().map(|f| {
        let (id, n) = (&f.ident, f.ident.to_string());
        quote! { map.insert(#n.to_owned(), ::caravel_orm::serde_json::json!(self.#id)); }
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
    let pk_variant = pascal(&pk.ident.to_string());
    let model_name = &name;
    let model_slug = &slug;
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
            };

            fn to_record(&self) -> ::caravel_orm::JsonMap {
                let mut map = ::caravel_orm::JsonMap::new();
                #(#json_entries)*
                map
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
    };
    let max = match f.max_length {
        Some(n) => quote!(::core::option::Option::Some(#n)),
        None => quote!(::core::option::Option::None),
    };
    let (nullable, pk, auto) = (f.nullable, f.primary_key, f.auto);
    let editable = !f.primary_key && !f.read_only;
    let blank = f.blank;
    let sortable = !f.no_sort && !(f.kind == Kind::String && f.text);
    let (filterable, searchable) = (f.filterable, f.searchable);
    let fk = if let Some(model) = &f.fk {
        let table = f.fk_table.as_ref().unwrap_or(model);
        let column = f.fk_column.as_ref().map_or_else(|| LitStr::new("id", model.span()), Clone::clone);
        quote!(::core::option::Option::Some(::caravel_orm::ForeignKeyMeta { model: #model, table: #table, column: #column }))
    } else {
        quote!(::core::option::Option::None)
    };
    let unique = f.unique;
    quote! {
        ::caravel_orm::FieldMeta {
            name: #name, label: #label,
            kind: ::caravel_orm::FieldKind::#kind,
            max_length: #max, nullable: #nullable, primary_key: #pk, auto: #auto,
            editable: #editable, blank: #blank, sortable: #sortable,
            filterable: #filterable, searchable: #searchable,
            foreign_key: #fk, unique: #unique,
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
            } else {
                return Err(m.error(
                    "unknown struct-level admin attribute; expected name, slug, verbose_name, verbose_name_plural, unique_together",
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
            } else {
                return Err(m.error(
                    "unknown admin attribute; expected max_length, label, text, blank, read_only, no_sort, filterable, searchable, fk, fk_table, fk_column, unique",
                ));
            }
            Ok(())
        })?;
    }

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
    } else if out.text || out.max_length.is_some() || out.blank || out.searchable {
        return Err(Error::new_spanned(
            &f.ty,
            "`text`, `max_length`, `blank` and `searchable` only apply to String fields",
        ));
    }
    if out.fk.is_some() {
        if out.kind != Kind::Integer || out.primary_key || out.read_only {
            return Err(Error::new_spanned(&f.ty, "fk requires an editable non-primary-key integer field"));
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

fn label_from(name: &str) -> String {
    let mut s = name.replace('_', " ");
    if let Some(c) = s.get_mut(0..1) {
        c.make_ascii_uppercase();
    }
    s
}

/// Map a Rust type to a field kind, unwrapping a single `Option`.
fn classify(ty: &Type) -> Result<(Kind, bool)> {
    let unsupported = || {
        Error::new_spanned(
            ty,
            "unsupported field type; AdminModel supports i32, i64, String, bool and Option<_> of those",
        )
    };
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
    if !matches!(seg.arguments, PathArguments::None) {
        return Err(unsupported());
    }
    match seg.ident.to_string().as_str() {
        "i32" | "i64" => Ok((Kind::Integer, false)),
        "String" => Ok((Kind::String, false)),
        "bool" => Ok((Kind::Boolean, false)),
        _ => Err(unsupported()),
    }
}
