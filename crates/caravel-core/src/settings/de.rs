//! The serde side of the settings loader: one deserializer over the file and the environment together.
//!
//! Being type-driven is what makes variables predictable (`"5"` becomes a number only where the struct
//! wants a number). serde stops at the first error, so [`Resolver::run`] deserializes repeatedly: a setting
//! that failed is recorded and fed a stand-in value on the next pass, until a pass gets to the end. Values
//! built from stand-ins are thrown away.
//!
//! No error here carries a value. serde hands over the offending value in several of its error
//! constructors, and custom messages often quote it, so [`DeError`] drops all of those.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::fmt;
use std::path::Path;

use serde::de::{self, DeserializeOwned, DeserializeSeed, Deserializer, Expected, Visitor};
use toml::Spanned;
use toml::de::{DeTable, DeValue};

use super::{MAX_ENV_DEPTH, MAX_PROBLEMS, SettingSource, SettingsProblem, clean};

/// The variables of the application, split at `__`.
#[derive(Default)]
pub(super) struct EnvNode {
    leaf: Option<EnvLeaf>,
    children: BTreeMap<String, EnvNode>,
}

struct EnvLeaf {
    name: String,
    /// `None`: not UTF-8.
    value: Option<String>,
}

impl EnvNode {
    /// `false` when `rest` (the name without the prefix) cannot be the name of a setting.
    pub(super) fn insert(&mut self, name: &str, rest: &str, value: OsString) -> bool {
        let part_ok = |p: &str| {
            !p.is_empty() && p.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        };
        if rest.split("__").count() > MAX_ENV_DEPTH || !rest.split("__").all(part_ok) {
            return false;
        }
        let mut node = self;
        for part in rest.split("__") {
            node = node.children.entry(part.to_owned()).or_default();
        }
        node.leaf = Some(EnvLeaf { name: name.to_owned(), value: value.into_string().ok() });
        true
    }

    fn variables<'a>(&'a self, out: &mut Vec<&'a str>) {
        out.extend(self.leaf.as_ref().map(|l| l.name.as_str()));
        for child in self.children.values() {
            child.variables(out);
        }
    }
}

/// The variable spelling of a field name.
fn env_name(field: &str) -> String {
    field.to_uppercase().replace('-', "_")
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Seg {
    Key(String),
    Index(usize),
}

type SettingPath = Vec<Seg>;

fn child(path: &[Seg], seg: Seg) -> SettingPath {
    let mut path = path.to_vec();
    path.push(seg);
    path
}

fn show(path: &[Seg]) -> String {
    let mut out = String::new();
    for seg in path {
        match seg {
            Seg::Key(key) => {
                if !out.is_empty() {
                    out.push('.');
                }
                out.push_str(&clean(key));
            }
            Seg::Index(i) => out.push_str(&format!("[{i}]")),
        }
    }
    out
}

/// Where a value is, before it is turned into a [`SettingSource`].
#[derive(Clone, Copy)]
enum Origin<'a> {
    Env(&'a str),
    Offset(usize),
    Unset,
}

#[derive(Clone, Copy)]
enum Src<'a> {
    Table {
        file: Option<&'a DeTable<'a>>,
        env: Option<&'a EnvNode>,
        /// The file has something else where the environment has a section.
        not_a_table: bool,
        origin: Origin<'a>,
    },
    File(&'a Spanned<DeValue<'a>>),
    Env(&'a EnvLeaf),
    /// A key, or one item of a list in a variable.
    Text(&'a str, Origin<'a>),
    /// A variable set both as a value and as a section.
    Clash(&'a EnvLeaf),
    /// Takes the place of a setting that has already been reported.
    StandIn(StandIn),
}

#[derive(Clone, Copy, Default)]
struct StandIn {
    /// Index into the values to try.
    attempt: usize,
    /// Stand in for a whole section too. Otherwise a section is taken as an empty one, so that each of
    /// its required settings is reported.
    whole: bool,
}

impl<'a> Src<'a> {
    fn new(file: Option<&'a Spanned<DeValue<'a>>>, env: Option<&'a EnvNode>) -> Option<Self> {
        let table = |v: &'a Spanned<DeValue<'a>>| match v.get_ref() {
            DeValue::Table(t) => Some(t),
            _ => None,
        };
        match (env, file) {
            (Some(EnvNode { leaf: Some(leaf), children }), _) => {
                Some(if children.is_empty() { Self::Env(leaf) } else { Self::Clash(leaf) })
            }
            (Some(node), file) => {
                let mut names = vec![];
                node.variables(&mut names);
                let not_a_table = file.is_some_and(|f| table(f).is_none());
                let origin = match file {
                    Some(f) => Origin::Offset(f.span().start),
                    None => names.first().map_or(Origin::Unset, |n| Origin::Env(n)),
                };
                Some(Self::Table { file: file.and_then(table), env: Some(node), not_a_table, origin })
            }
            (None, Some(f)) => Some(match table(f) {
                Some(t) => Self::Table {
                    file: Some(t),
                    env: None,
                    not_a_table: false,
                    origin: Origin::Offset(f.span().start),
                },
                None => Self::File(f),
            }),
            (None, None) => None,
        }
    }

    fn origin(&self) -> Origin<'a> {
        match self {
            Self::Table { origin, .. } | Self::Text(_, origin) => *origin,
            Self::File(v) => Origin::Offset(v.span().start),
            Self::Env(leaf) | Self::Clash(leaf) => Origin::Env(&leaf.name),
            Self::StandIn { .. } => Origin::Unset,
        }
    }
}

enum Kind {
    /// The enclosing struct requires this field.
    MissingField(&'static str),
    DuplicateField(&'static str),
    UnknownField,
    Expected(String),
    /// A type's own conversion said no; its message is dropped because it may quote the value.
    Rejected,
    Message(String),
}

struct Failure {
    kind: Kind,
    path: Option<SettingPath>,
}

/// Boxed to keep the `Result`s of the many small functions here small.
pub(super) struct DeError(Box<Failure>);

impl DeError {
    fn new(kind: Kind) -> Self {
        Self(Box::new(Failure { kind, path: None }))
    }

    fn message(text: impl Into<String>) -> Self {
        Self::new(Kind::Message(text.into()))
    }

    /// Attribute an error that has no setting yet to `path`.
    fn at(mut self, path: &[Seg]) -> Self {
        self.0.path.get_or_insert_with(|| path.to_vec());
        self
    }
}

impl fmt::Debug for DeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DeError")
    }
}

impl fmt::Display for DeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid setting")
    }
}

impl std::error::Error for DeError {}

impl de::Error for DeError {
    fn custom<T: fmt::Display>(_: T) -> Self {
        Self::new(Kind::Rejected)
    }

    fn invalid_type(_: de::Unexpected<'_>, expected: &dyn Expected) -> Self {
        Self::new(Kind::Expected(expected.to_string()))
    }

    fn invalid_value(_: de::Unexpected<'_>, expected: &dyn Expected) -> Self {
        Self::new(Kind::Expected(expected.to_string()))
    }

    fn invalid_length(_: usize, expected: &dyn Expected) -> Self {
        Self::new(Kind::Expected(expected.to_string()))
    }

    fn unknown_variant(_: &str, expected: &'static [&'static str]) -> Self {
        Self::new(Kind::Expected(one_of(expected)))
    }

    fn unknown_field(_: &str, _: &'static [&'static str]) -> Self {
        Self::new(Kind::UnknownField)
    }

    fn missing_field(field: &'static str) -> Self {
        Self::new(Kind::MissingField(field))
    }

    fn duplicate_field(field: &'static str) -> Self {
        Self::new(Kind::DuplicateField(field))
    }
}

fn one_of(names: &[&str]) -> String {
    let names: Vec<_> = names.iter().map(|n| format!("`{n}`")).collect();
    match names.as_slice() {
        [] => "no value at all".into(),
        [one] => one.clone(),
        _ => format!("one of {}", names.join(", ")),
    }
}

/// serde's wording for a type, in words an operator knows.
fn describe(expecting: &str) -> String {
    let int = |min: &dyn fmt::Display, max: &dyn fmt::Display| format!("an integer from {min} to {max}");
    match expecting {
        "u8" => int(&u8::MIN, &u8::MAX),
        "u16" => int(&u16::MIN, &u16::MAX),
        "u32" => int(&u32::MIN, &u32::MAX),
        "u64" | "usize" => int(&u64::MIN, &u64::MAX),
        "i8" => int(&i8::MIN, &i8::MAX),
        "i16" => int(&i16::MIN, &i16::MAX),
        "i32" => int(&i32::MIN, &i32::MAX),
        "i64" | "isize" => int(&i64::MIN, &i64::MAX),
        "u128" | "i128" => "an integer".into(),
        "f32" | "f64" => "a finite number".into(),
        "a boolean" => "true or false".into(),
        "a character" => "a single character".into(),
        "a sequence" => "a list".into(),
        "a map" => "a section (a table of settings)".into(),
        s if s.starts_with("struct ") => "a section (a table of settings)".into(),
        s if s.starts_with("path") => "a path".into(),
        s => s.to_owned(),
    }
}

/// What a pass asked for at a path, and what it found there.
struct Seen<'a> {
    origin: Origin<'a>,
    expecting: String,
}

struct Found {
    path: SettingPath,
    missing: bool,
    /// Hides what is reported below it, because that comes from the stand-in.
    broken: bool,
    problem: SettingsProblem,
}

pub(super) struct Resolver<'a> {
    prefix: &'a str,
    file: &'a Path,
    text: &'a str,
    root: Src<'a>,
    /// Settings that failed, and which stand-in to use for them.
    attempts: RefCell<HashMap<SettingPath, StandIn>>,
    /// Settings for which no stand-in works, and containers in which nothing else is left to check.
    /// Visited last, so that everything else is checked first.
    exhausted: RefCell<HashSet<SettingPath>>,
    unknown: RefCell<HashSet<(SettingPath, String)>>,
    /// Settings whose name was refused (`deny_unknown_fields`, typed map keys), left out of the next pass.
    skipped: RefCell<HashSet<SettingPath>>,
    seen: RefCell<HashMap<SettingPath, Seen<'a>>>,
    found: RefCell<Vec<Found>>,
    incomplete: Cell<bool>,
}

impl<'a> Resolver<'a> {
    pub(super) fn new(
        prefix: &'a str,
        file: &'a Path,
        text: &'a str,
        table: Option<&'a DeTable<'a>>,
        env: &'a EnvNode,
    ) -> Self {
        let root = Src::Table { file: table, env: Some(env), not_a_table: false, origin: Origin::Unset };
        Self {
            prefix,
            file,
            text,
            root,
            attempts: RefCell::default(),
            exhausted: RefCell::default(),
            unknown: RefCell::default(),
            skipped: RefCell::default(),
            seen: RefCell::default(),
            found: RefCell::default(),
            incomplete: Cell::new(false),
        }
    }

    /// The value (only when it was built from real settings alone), the problems, and whether some
    /// settings could not be checked.
    pub(super) fn run<T: DeserializeOwned>(&self) -> (Option<T>, Vec<SettingsProblem>, bool) {
        let value = loop {
            let de = De { cx: self, path: vec![], src: self.root, known: &[] };
            match T::deserialize(de) {
                Ok(value) => break self.attempts.borrow().is_empty().then_some(value),
                Err(error) => {
                    if !self.handle(*error.0) {
                        break None;
                    }
                }
            }
            if self.found.borrow().len() >= MAX_PROBLEMS {
                self.incomplete.set(true);
                break None;
            }
        };
        let found = self.found.take();
        let below = |p: &[Seg], q: &[Seg]| p.len() > q.len() && p.starts_with(q);
        let problems = found
            .iter()
            .filter(|p| {
                !found.iter().any(|q| {
                    (q.broken && below(&p.path, &q.path))
                        // A missing section is better described by what is missing in it.
                        || (p.missing && q.missing && below(&q.path, &p.path))
                })
            })
            .map(|p| p.problem.clone())
            .collect();
        (value, problems, self.incomplete.get())
    }

    /// Record a failure and arrange for the next pass to get further. `false`: there is no point.
    fn handle(&self, failure: Failure) -> bool {
        let mut path = failure.path.unwrap_or_default();
        if matches!(failure.kind, Kind::UnknownField) && self.skipped.borrow().contains(&path) {
            return true;
        }
        let first = !self.attempts.borrow().contains_key(&path);
        if first {
            // A section rejected as a whole while it contains stand-ins may be fine with real values.
            // Everything in it has been checked by then.
            let has_stand_ins =
                self.attempts.borrow().keys().any(|p| p.len() > path.len() && p.starts_with(&path));
            if has_stand_ins && !matches!(failure.kind, Kind::MissingField(_)) {
                self.incomplete.set(true);
            } else {
                self.record(&path, &failure.kind);
            }
            if path.is_empty() {
                self.incomplete.set(true);
                return false;
            }
            self.attempts.borrow_mut().insert(path, StandIn { attempt: 0, whole: has_stand_ins });
            return true;
        }
        if let Some(stand_in) = self.attempts.borrow_mut().get_mut(&path) {
            if !stand_in.whole {
                stand_in.whole = true;
                return true;
            }
            if stand_in.attempt + 1 < STAND_IN_TEXT.len() {
                stand_in.attempt += 1;
                return true;
            }
        }
        self.incomplete.set(true);
        let mut exhausted = self.exhausted.borrow_mut();
        while !path.is_empty() {
            if exhausted.insert(path.clone()) {
                return true;
            }
            path.pop();
        }
        false
    }

    fn record(&self, path: &[Seg], kind: &Kind) {
        let seen = self.seen.borrow();
        let seen = seen.get(path);
        let mut source = seen.map_or(SettingSource::Unset, |s| self.source(s.origin));
        let expecting = seen.map_or("a value", |s| s.expecting.as_str());
        let missing = matches!(kind, Kind::MissingField(_));
        let message = match kind {
            Kind::MissingField(_) => {
                source = SettingSource::Unset;
                self.how_to_set(path)
            }
            Kind::DuplicateField(_) => {
                "set more than once, under different names for the same setting".to_owned()
            }
            Kind::UnknownField => "contains an unknown setting".to_owned(),
            Kind::Expected(expected) => {
                let list = expected == "a sequence" && matches!(source, SettingSource::Env(_));
                format!("expected {}{}", describe(expected), if list { ", separated by commas" } else { "" })
            }
            Kind::Rejected if expecting.starts_with("struct ") => {
                "the settings of this section are not valid together".to_owned()
            }
            Kind::Rejected => {
                format!("not in the form this setting requires (expected {})", describe(expecting))
            }
            Kind::Message(text) => text.clone(),
        };
        let setting = Some(show(path)).filter(|s| !s.is_empty());
        self.found.borrow_mut().push(Found {
            path: path.to_vec(),
            missing,
            broken: !missing,
            problem: SettingsProblem { setting, source, message },
        });
    }

    fn how_to_set(&self, path: &[Seg]) -> String {
        let mut variable = self.prefix.to_owned();
        for (i, seg) in path.iter().enumerate() {
            let name = match seg {
                Seg::Key(key) => env_name(key),
                Seg::Index(_) => String::new(),
            };
            let ok = !name.is_empty()
                && !name.contains("__")
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !ok {
                return "required but not set".into();
            }
            variable.push_str(if i == 0 { "_" } else { "__" });
            variable.push_str(&name);
        }
        format!("required but not set; set {variable}, or this key in the settings file")
    }

    fn unknown(&self, path: &[Seg], source: SettingSource, known: &[&str]) {
        if !self.unknown.borrow_mut().insert((path.to_vec(), source.to_string())) {
            return;
        }
        if self.found.borrow().len() > MAX_PROBLEMS {
            return self.incomplete.set(true);
        }
        let message = if known.is_empty() {
            "unknown setting".to_owned()
        } else {
            format!("unknown setting; expected {}", one_of(known))
        };
        self.found.borrow_mut().push(Found {
            path: path.to_vec(),
            missing: false,
            broken: false,
            problem: SettingsProblem { setting: Some(show(path)), source, message },
        });
    }

    fn source(&self, origin: Origin<'_>) -> SettingSource {
        match origin {
            Origin::Env(name) => SettingSource::Env(clean(name)),
            Origin::Offset(at) => {
                let before = self.text.as_bytes().get(..at).unwrap_or_default();
                let line = before.iter().filter(|b| **b == b'\n').count() + 1;
                SettingSource::File { path: self.file.to_owned(), line: Some(line) }
            }
            Origin::Unset => SettingSource::Unset,
        }
    }

    /// Where the setting displayed as `setting` came from in the last pass.
    pub(super) fn source_of(&self, setting: &str) -> SettingSource {
        let seen = self.seen.borrow();
        let hit = seen.iter().find(|(path, _)| show(path) == setting);
        hit.map_or(SettingSource::Unset, |(_, s)| self.source(s.origin))
    }
}

/// Stand-ins for text, tried in turn until the type accepts one. Only ever used to get past a setting
/// that is already an error, in order to check the ones after it.
const STAND_IN_TEXT: [&str; 11] = [
    "x",
    "",
    "1",
    "true",
    "127.0.0.1",
    "127.0.0.1:1",
    "::1",
    "http://localhost/",
    "2000-01-01",
    "2000-01-01T00:00:00Z",
    "00000000-0000-0000-0000-000000000000",
];

struct De<'r, 'a> {
    cx: &'r Resolver<'a>,
    path: SettingPath,
    src: Src<'a>,
    /// The fields of the struct this value is in.
    known: &'static [&'static str],
}

enum Number {
    Signed(i128),
    Unsigned(u128),
}

impl<'r, 'a> De<'r, 'a> {
    /// The value at `path`, or its stand-in if it has failed before.
    fn child(&self, seg: Seg, src: Src<'a>, known: &'static [&'static str]) -> Self {
        let path = child(&self.path, seg);
        let src = match self.cx.attempts.borrow().get(&path) {
            Some(&stand_in) => Src::StandIn(stand_in),
            None => src,
        };
        De { cx: self.cx, path, src, known }
    }

    /// Part of a stand-in: errors in it belong to the setting it stands in for.
    fn nested_stand_in(&self, attempt: usize) -> Self {
        De {
            cx: self.cx,
            path: self.path.clone(),
            src: Src::StandIn(StandIn { attempt, whole: true }),
            known: &[],
        }
    }

    /// Every request goes through here: note what is wanted, and refuse unusable variables.
    fn open(&self, visitor: &dyn Expected) -> Result<(), DeError> {
        self.open_as(visitor.to_string())
    }

    fn open_as(&self, expecting: String) -> Result<(), DeError> {
        let error = match self.src {
            Src::StandIn(_) => return Ok(()),
            Src::Env(EnvLeaf { value: None, .. }) => {
                Some("the value of this variable is not valid UTF-8".to_owned())
            }
            Src::Clash(leaf) => Some(format!(
                "set both as a whole and through {}__… variables; use one of the two",
                clean(&leaf.name)
            )),
            _ => None,
        };
        self.cx.seen.borrow_mut().insert(self.path.clone(), Seen { origin: self.src.origin(), expecting });
        error.map_or(Ok(()), |text| Err(DeError::message(text).at(&self.path)))
    }

    fn report_unknown(&self) {
        let mut variables = vec![];
        match self.src {
            Src::Table { env: Some(env), .. } => env.variables(&mut variables),
            Src::Env(leaf) | Src::Clash(leaf) => variables.push(&leaf.name),
            _ => {}
        }
        for name in variables {
            self.cx.unknown(&self.path, SettingSource::Env(clean(name)), self.known);
        }
        if let origin @ Origin::Offset(_) = self.src.origin() {
            self.cx.unknown(&self.path, self.cx.source(origin), self.known);
        }
    }

    fn expected<T>(&self, visitor: &dyn Expected) -> Result<T, DeError> {
        Err(DeError::new(Kind::Expected(visitor.to_string())).at(&self.path))
    }

    /// Text from a variable, a key or a list item.
    fn text(&self) -> Option<&'a str> {
        match self.src {
            Src::Env(leaf) => leaf.value.as_deref(),
            Src::Text(text, _) => Some(text),
            _ => None,
        }
    }

    fn number(&self) -> Option<Number> {
        let (text, radix) = match (self.text(), self.src) {
            (Some(text), _) => (text.trim(), 10),
            (None, Src::File(v)) => match v.get_ref() {
                DeValue::Integer(i) => (i.as_str(), i.radix()),
                _ => return None,
            },
            (None, Src::StandIn(StandIn { attempt, .. })) => {
                return Some(Number::Signed([1, 0, 2, 100, 1024, -1][attempt % 6]));
            }
            _ => return None,
        };
        (i128::from_str_radix(text, radix).map(Number::Signed))
            .or_else(|_| u128::from_str_radix(text, radix).map(Number::Unsigned))
            .ok()
    }

    fn integer<'de, V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DeError> {
        self.open(&visitor)?;
        match self.number() {
            Some(number) => visit_number(number, visitor).map_err(|e: DeError| e.at(&self.path)),
            None => self.expected(&visitor),
        }
    }

    fn float<'de, V: Visitor<'de>>(self, visitor: V, single: bool) -> Result<V::Value, DeError> {
        self.open(&visitor)?;
        let float = match self.src {
            Src::File(v) => match v.get_ref() {
                DeValue::Float(f) => f.as_str().parse::<f64>().ok(),
                DeValue::Integer(_) => return self.integer(visitor),
                _ => None,
            },
            Src::StandIn(_) => return self.integer(visitor),
            _ => self.text().and_then(|t| t.trim().parse::<f64>().ok()),
        };
        // `nan` and `inf` parse, but panic or misbehave later wherever a number is expected.
        let usable = float.filter(|f| f.is_finite() && (!single || (*f as f32).is_finite()));
        match usable {
            Some(f) => visitor.visit_f64(f).map_err(|e: DeError| e.at(&self.path)),
            None => self.expected(&visitor),
        }
    }

    fn string<'de, V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DeError> {
        self.open(&visitor)?;
        let result = match (self.text(), self.src) {
            (Some(text), _) => visitor.visit_str(text),
            (None, Src::StandIn(StandIn { attempt, .. })) => visitor.visit_str(STAND_IN_TEXT[attempt]),
            (None, Src::File(v)) => match v.get_ref() {
                DeValue::String(s) => visitor.visit_str(s),
                DeValue::Datetime(d) => visitor.visit_string(d.to_string()),
                _ => return self.expected(&visitor),
            },
            _ => return self.expected(&visitor),
        };
        result.map_err(|e: DeError| e.at(&self.path))
    }

    fn sequence<'de, V: Visitor<'de>>(self, visitor: V, len: usize) -> Result<V::Value, DeError> {
        self.open(&visitor)?;
        let item = |(i, src)| self.child(Seg::Index(i), src, &[]);
        let items: Vec<De<'r, 'a>> = match self.src {
            Src::StandIn(StandIn { attempt, .. }) => {
                (0..len).map(|_| self.nested_stand_in(attempt)).collect()
            }
            Src::File(v) => match v.get_ref() {
                DeValue::Array(a) => {
                    a.iter().filter_map(|v| Src::new(Some(v), None)).enumerate().map(item).collect()
                }
                _ => return self.expected(&visitor),
            },
            Src::Env(_) => {
                let text = self.text().unwrap_or_default();
                if text.trim().is_empty() {
                    vec![]
                } else {
                    let parts: Vec<_> = text.split(',').map(str::trim).collect();
                    if parts.contains(&"") {
                        let text = "expected a list separated by commas, without empty items";
                        return Err(DeError::message(text).at(&self.path));
                    }
                    parts.into_iter().map(|p| Src::Text(p, self.src.origin())).enumerate().map(item).collect()
                }
            }
            _ => return self.expected(&visitor),
        };
        let expecting = (&visitor as &dyn Expected).to_string();
        let mut access = Items(items.into_iter());
        let value = visitor.visit_seq(&mut access).map_err(|e: DeError| e.at(&self.path))?;
        if access.0.next().is_some() {
            return Err(DeError::new(Kind::Expected(expecting)).at(&self.path));
        }
        Ok(value)
    }

    /// `fields` is `None` for a map with free keys.
    fn table<'de, V: Visitor<'de>>(
        self,
        visitor: V,
        fields: Option<&'static [&'static str]>,
    ) -> Result<V::Value, DeError> {
        let expecting = (&visitor as &dyn Expected).to_string();
        // These collect the section into an untyped buffer first, which loses the conversion of
        // variables and, worse, would accept a misspelled key without a word.
        if fields.is_none()
            && (expecting.starts_with("struct ")
                || expecting.starts_with("internally tagged enum ")
                || expecting == "any value")
        {
            let text = "this section's type uses `#[serde(flatten)]`, `#[serde(tag)]` or `#[serde(untagged)]`, \
                        which settings do not support because unknown keys would go unnoticed";
            return Err(DeError::message(text).at(&self.path));
        }
        self.open_as(expecting)?;
        let (file, env) = match self.src {
            Src::Table { not_a_table: false, file, env, .. } => (file, env),
            // The settings in a missing or broken section are reported one by one.
            Src::StandIn(StandIn { whole: false, .. }) => (None, None),
            Src::StandIn(StandIn { attempt, .. }) => {
                let fields = fields.unwrap_or_default();
                let entries =
                    fields.iter().map(|f| ((*f).to_owned(), self.nested_stand_in(attempt))).collect();
                return visitor.visit_map(Entries::new(entries)).map_err(|e: DeError| e.at(&self.path));
            }
            _ => return self.expected(&visitor),
        };

        let mut entries: Vec<(String, De<'r, 'a>)> = vec![];
        let known = fields.unwrap_or_default();
        let mut add = |key: &str, src| {
            entries.push((key.to_owned(), self.child(Seg::Key(key.to_owned()), src, known)));
        };
        let in_file = |key: &str| file.is_some_and(|t| t.contains_key(key));
        let mut variables: BTreeMap<String, &'a EnvNode> = BTreeMap::new();
        for (name, node) in env.into_iter().flat_map(|e| &e.children) {
            let same: Vec<&str> = match fields {
                Some(fields) => fields.iter().copied().filter(|f| env_name(f) == *name).collect(),
                None => file
                    .into_iter()
                    .flat_map(|t| t.keys())
                    .map(|k| k.get_ref().as_ref())
                    .filter(|k| env_name(k) == *name)
                    .collect(),
            };
            let key = same.iter().find(|k| in_file(k)).or(same.first());
            variables.insert(key.map_or_else(|| name.to_lowercase(), |k| (*k).to_owned()), node);
        }
        for (key, value) in file.into_iter().flatten() {
            let key = key.get_ref().as_ref();
            if let Some(src) = Src::new(Some(value), variables.remove(key)) {
                add(key, src);
            }
        }
        for (key, node) in variables {
            if let Some(src) = Src::new(None, Some(node)) {
                add(&key, src);
            }
        }
        // Required settings already reported as missing get a stand-in, to find the next missing one.
        for field in known {
            let path = child(&self.path, Seg::Key((*field).to_owned()));
            if self.cx.attempts.borrow().contains_key(&path) && !entries.iter().any(|(_, de)| de.path == path)
            {
                let stand_in = Src::StandIn(StandIn::default());
                entries
                    .push(((*field).to_owned(), self.child(Seg::Key((*field).to_owned()), stand_in, known)));
            }
        }
        entries.retain(|(_, de)| !self.cx.skipped.borrow().contains(&de.path));
        entries.sort_by_key(|(_, de)| self.cx.exhausted.borrow().contains(&de.path));

        visitor.visit_map(Entries::new(entries)).map_err(|mut e: DeError| {
            if let (None, Kind::MissingField(field) | Kind::DuplicateField(field)) = (&e.0.path, &e.0.kind) {
                e.0.path = Some(child(&self.path, Seg::Key((*field).to_owned())));
            }
            e.at(&self.path)
        })
    }
}

fn visit_number<'de, V: Visitor<'de>>(number: Number, visitor: V) -> Result<V::Value, DeError> {
    match number {
        Number::Unsigned(n) => visitor.visit_u128(n),
        Number::Signed(n) => {
            if let Ok(n) = i64::try_from(n) {
                visitor.visit_i64(n)
            } else if let Ok(n) = u64::try_from(n) {
                visitor.visit_u64(n)
            } else {
                visitor.visit_i128(n)
            }
        }
    }
}

macro_rules! forward {
    ($de:ident, $visitor:ident => $body:expr; $($method:ident)*) => {
        $(fn $method<V: Visitor<'de>>(self, $visitor: V) -> Result<V::Value, DeError> {
            let $de = self;
            $body
        })*
    };
}

impl<'de> Deserializer<'de> for De<'_, '_> {
    type Error = DeError;

    forward!(de, v => de.integer(v); deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64 deserialize_i128
        deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64 deserialize_u128);
    forward!(de, v => de.float(v, true); deserialize_f32);
    forward!(de, v => de.float(v, false); deserialize_f64);
    forward!(de, v => de.string(v); deserialize_str deserialize_string deserialize_char deserialize_identifier
        deserialize_bytes deserialize_byte_buf);
    forward!(de, v => de.sequence(v, 0); deserialize_seq);
    forward!(de, v => de.table(v, None); deserialize_map);
    forward!(de, v => de.deserialize_any(v); deserialize_unit);

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DeError> {
        match self.src {
            Src::Table { .. } => self.table(visitor, None),
            Src::File(v) => match v.get_ref() {
                DeValue::Boolean(_) => self.deserialize_bool(visitor),
                DeValue::Integer(_) => self.integer(visitor),
                DeValue::Float(_) => self.float(visitor, false),
                DeValue::Array(_) => self.sequence(visitor, 0),
                _ => self.string(visitor),
            },
            _ => self.string(visitor),
        }
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DeError> {
        self.open(&visitor)?;
        let value = match (self.text().map(|t| t.trim().to_ascii_lowercase()).as_deref(), self.src) {
            (Some("true" | "1"), _) => true,
            (Some("false" | "0"), _) | (None, Src::StandIn(_)) => false,
            (None, Src::File(v)) if v.get_ref().is_bool() => v.get_ref().as_bool() == Some(true),
            _ => return self.expected(&visitor),
        };
        visitor.visit_bool(value).map_err(|e: DeError| e.at(&self.path))
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DeError> {
        match self.src {
            Src::StandIn(_) => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value, DeError> {
        self.deserialize_any(visitor)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value, DeError> {
        let path = self.path.clone();
        visitor.visit_newtype_struct(self).map_err(|e: DeError| e.at(&path))
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value, DeError> {
        self.sequence(visitor, len)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        len: usize,
        visitor: V,
    ) -> Result<V::Value, DeError> {
        self.sequence(visitor, len)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, DeError> {
        self.table(visitor, Some(fields))
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, DeError> {
        let expected = one_of(variants);
        self.open_as(expected.clone())?;
        let wrong = |text: String| Err(DeError::new(Kind::Expected(text)).at(&self.path));
        let access = match self.src {
            Src::StandIn(StandIn { attempt, .. }) if !variants.is_empty() => {
                let content = self.nested_stand_in(attempt);
                Variant { name: variants[attempt % variants.len()].to_owned(), content: Some(content) }
            }
            Src::Table { file, env, .. } => {
                let from_env: Vec<_> = env.into_iter().flat_map(|e| &e.children).collect();
                let one = format!("a section with exactly one variant ({expected})");
                let (name, file, env) = match from_env.as_slice() {
                    [(name, node)] => {
                        let known = variants.iter().find(|v| env_name(v) == **name);
                        let name = known.map_or_else(|| name.to_lowercase(), |v| (*v).to_owned());
                        let file = file.and_then(|t| t.get(name.as_str()));
                        (name, file, Some(*node))
                    }
                    [] => match file.map(|t| t.iter().collect::<Vec<_>>()).as_deref() {
                        Some([(key, value)]) => (key.get_ref().to_string(), Some(*value), None),
                        _ => return wrong(one),
                    },
                    _ => return wrong(one),
                };
                let content =
                    Src::new(file, env).map(|src| self.child(Seg::Key(name.clone()), src, variants));
                Variant { name, content }
            }
            Src::File(v) => match v.get_ref() {
                DeValue::String(name) => Variant { name: name.to_string(), content: None },
                _ => return wrong(expected),
            },
            _ => match self.text() {
                Some(name) => Variant { name: name.to_owned(), content: None },
                None => return wrong(expected),
            },
        };
        visitor.visit_enum(access).map_err(|e: DeError| e.at(&self.path))
    }

    /// serde asks for this exactly when a struct does not know the key.
    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DeError> {
        let last = match self.path.last() {
            Some(Seg::Key(key)) => key.as_str(),
            _ => "",
        };
        if !self.known.contains(&last) {
            self.report_unknown();
        }
        visitor.visit_unit()
    }
}

/// Variant of an enum, and what is written under its name.
struct Variant<'r, 'a> {
    name: String,
    content: Option<De<'r, 'a>>,
}

impl<'de, 'r, 'a> de::EnumAccess<'de> for Variant<'r, 'a> {
    type Error = DeError;
    type Variant = Content<'r, 'a>;

    fn variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<(S::Value, Content<'r, 'a>), DeError> {
        Ok((seed.deserialize(Key(self.name))?, Content(self.content)))
    }
}

struct Content<'r, 'a>(Option<De<'r, 'a>>);

impl<'r, 'a> Content<'r, 'a> {
    fn required(self) -> Result<De<'r, 'a>, DeError> {
        self.0.ok_or_else(|| DeError::message("this variant needs settings of its own, in a section"))
    }
}

impl<'de> de::VariantAccess<'de> for Content<'_, '_> {
    type Error = DeError;

    fn unit_variant(self) -> Result<(), DeError> {
        match self.0 {
            None => Ok(()),
            Some(De { src: Src::StandIn(_), .. }) => Ok(()),
            Some(De { src: Src::Table { file, env: None, .. }, .. }) if file.is_none_or(|t| t.is_empty()) => {
                Ok(())
            }
            Some(de) => {
                de.open_as("nothing".into())?;
                Err(DeError::message("this variant has no settings of its own").at(&de.path))
            }
        }
    }

    fn newtype_variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<S::Value, DeError> {
        let de = self.required()?;
        let path = de.path.clone();
        seed.deserialize(de).map_err(|e| e.at(&path))
    }

    fn tuple_variant<V: Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value, DeError> {
        self.required()?.sequence(visitor, len)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, DeError> {
        self.required()?.table(visitor, Some(fields))
    }
}

struct Items<I>(I);

impl<'de, 'r, 'a: 'r, I: Iterator<Item = De<'r, 'a>>> de::SeqAccess<'de> for &mut Items<I> {
    type Error = DeError;

    fn next_element_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<Option<S::Value>, DeError> {
        let Some(de) = self.0.next() else { return Ok(None) };
        let path = de.path.clone();
        seed.deserialize(de).map(Some).map_err(|e| e.at(&path))
    }
}

struct Entries<'r, 'a> {
    rest: std::vec::IntoIter<(String, De<'r, 'a>)>,
    value: Option<De<'r, 'a>>,
}

impl<'r, 'a> Entries<'r, 'a> {
    fn new(entries: Vec<(String, De<'r, 'a>)>) -> Self {
        Self { rest: entries.into_iter(), value: None }
    }
}

impl<'de> de::MapAccess<'de> for Entries<'_, '_> {
    type Error = DeError;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, DeError> {
        let Some((key, de)) = self.rest.next() else { return Ok(None) };
        match seed.deserialize(Key(key)) {
            Ok(key) => {
                self.value = Some(de);
                Ok(Some(key))
            }
            Err(e) => {
                if matches!(e.0.kind, Kind::UnknownField) {
                    de.report_unknown();
                }
                let seen = Seen { origin: de.src.origin(), expecting: "another name".into() };
                de.cx.seen.borrow_mut().insert(de.path.clone(), seen);
                de.cx.skipped.borrow_mut().insert(de.path.clone());
                Err(e.at(&de.path))
            }
        }
    }

    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value, DeError> {
        let Some(de) = self.value.take() else { return Err(DeError::message("a key without a value")) };
        let path = de.path.clone();
        seed.deserialize(de).map_err(|e| e.at(&path))
    }
}

/// The name of a setting or variant. Keys can be typed too (`HashMap<u16, _>`), so they convert.
struct Key(String);

macro_rules! key_numbers {
    ($($method:ident)*) => {
        $(fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DeError> {
            match self.0.parse() {
                Ok(n) => visit_number(Number::Signed(n), visitor),
                Err(_) => visitor.visit_string(self.0),
            }
        })*
    };
}

impl<'de> Deserializer<'de> for Key {
    type Error = DeError;

    key_numbers!(deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64 deserialize_i128
        deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64 deserialize_u128);

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DeError> {
        visitor.visit_string(self.0)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value, DeError> {
        visitor.visit_newtype_struct(self)
    }

    /// Unit variants as keys (`HashMap<Region, _>`).
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, DeError> {
        visitor.visit_enum(Variant { name: self.0, content: None })
    }

    serde::forward_to_deserialize_any! {
        bool f32 f64 char str string bytes byte_buf option unit unit_struct seq tuple tuple_struct map
        struct identifier ignored_any
    }
}
