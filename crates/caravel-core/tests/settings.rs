//! The settings loader. The environment is always injected: tests never touch the process environment.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

use caravel_core::settings::{MAX_SETTINGS_FILE_BYTES, Secret, SettingSource, SettingsError, SettingsLoader};
use serde::Deserialize;
use serde::de::DeserializeOwned;

/// Planted wherever something is wrong; must never come back in any output.
const PLANTED: &str = "hunter2-planted";

type Vars<'a> = &'a [(&'a str, &'a str)];

fn loader(vars: Vars<'_>) -> SettingsLoader {
    SettingsLoader::new("APP").environment(vars.iter().map(|(k, v)| (*k, *v)))
}

fn from_env<T: DeserializeOwned>(vars: Vars<'_>) -> Result<T, SettingsError> {
    loader(vars).load()
}

struct TempFile {
    dir: tempfile::TempDir,
}

impl TempFile {
    fn new(content: impl AsRef<[u8]>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("app.toml"), content).unwrap();
        Self { dir }
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join("app.toml")
    }
}

fn from_file<T: DeserializeOwned>(content: &str, vars: Vars<'_>) -> Result<T, SettingsError> {
    let file = TempFile::new(content);
    loader(vars).file(file.path()).load()
}

/// `setting: message` of every problem, for compact assertions; also checks that nothing leaked.
fn problems<T>(result: Result<T, SettingsError>) -> Vec<(String, String)> {
    let Err(error) = result else { panic!("expected the settings to be refused") };
    assert_no_leak(&error);
    error.problems().iter().map(|p| (p.setting().unwrap_or("-").to_owned(), p.message().to_owned())).collect()
}

fn settings_of<T>(result: Result<T, SettingsError>) -> Vec<String> {
    problems(result).into_iter().map(|(setting, _)| setting).collect()
}

#[track_caller]
fn assert_no_leak(error: &SettingsError) {
    for text in [format!("{error}"), format!("{error:?}"), format!("{error:#?}")] {
        assert!(!text.contains("hunter2") && !text.contains("planted"), "leaked: {text}");
    }
}

#[derive(Debug, Deserialize, PartialEq)]
struct App {
    #[serde(default = "default_title")]
    title: String,
    #[serde(default)]
    debug: bool,
    database: Database,
}

#[derive(Debug, Deserialize, PartialEq)]
struct Database {
    url: String,
    #[serde(default = "default_pool")]
    pool_size: u32,
    timeout: Option<f64>,
}

fn default_title() -> String {
    "untitled".into()
}

fn default_pool() -> u32 {
    10
}

// ---- precedence, nesting, defaults ----

#[test]
fn environment_over_file_over_defaults() {
    let file = "title = 'file'\n[database]\nurl = 'file-url'\npool_size = 3\n";
    let app: App = from_file(file, &[("APP_DATABASE__URL", "env-url"), ("OTHER_TITLE", "x")]).unwrap();
    assert_eq!(app.title, "file");
    assert!(!app.debug, "serde default");
    assert_eq!(app.database.url, "env-url", "the variable wins inside a section the file also has");
    assert_eq!(app.database.pool_size, 3, "the rest of the section still comes from the file");
    assert_eq!(app.database.timeout, None);

    let app: App = from_env(&[("APP_DATABASE__URL", "u")]).unwrap();
    assert_eq!((app.title.as_str(), app.database.pool_size), ("untitled", 10));
}

#[test]
fn field_names_map_to_variables_and_single_underscores_stay_in_the_name() {
    #[derive(Deserialize)]
    #[serde(rename_all = "kebab-case")]
    struct Kebab {
        max_open_files: u8,
        nested: Camel,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Camel {
        some_name: u8,
        #[serde(alias = "old_name")]
        name: u8,
    }
    let k: Kebab = from_env(&[
        ("APP_MAX_OPEN_FILES", "1"),
        ("APP_NESTED__SOMENAME", "2"),
        ("APP_NESTED__OLD_NAME", "3"),
    ])
    .unwrap();
    assert_eq!((k.max_open_files, k.nested.some_name, k.nested.name), (1, 2, 3));

    let twice = from_file::<Camel>("someName = 1\nname = 1\n", &[("APP_OLD_NAME", "3")]);
    assert_eq!(settings_of(twice), ["name"], "two names for one field are refused, not resolved silently");
}

#[test]
fn maps_with_free_keys_merge() {
    #[derive(Deserialize)]
    struct S {
        limits: BTreeMap<String, u16>,
        ports: HashMap<u16, String>,
    }
    let s: S = from_file(
        "[limits]\nread = 1\nWrite = 2\n[ports]\n80 = 'http'\n",
        &[("APP_LIMITS__WRITE", "20"), ("APP_LIMITS__DELETE", "3")],
    )
    .unwrap();
    let expected = [("Write", 20), ("delete", 3), ("read", 1)];
    assert_eq!(s.limits, expected.map(|(k, v)| (k.to_owned(), v)).into());
    assert_eq!(s.ports[&80], "http");
    let bad = from_file::<S>("[limits]\n[ports]\nabc = 'hunter2-planted'\n", &[]);
    assert_eq!(settings_of(bad), ["ports.abc"]);
}

// ---- conversions of variables ----

#[derive(Debug, Deserialize)]
struct One<T> {
    v: T,
}

#[track_caller]
fn accepts<T: DeserializeOwned + PartialEq + std::fmt::Debug>(text: &str, expected: T) {
    assert_eq!(from_env::<One<T>>(&[("APP_V", text)]).unwrap().v, expected, "{text:?}");
}

#[track_caller]
fn refuses<T: DeserializeOwned + std::fmt::Debug>(text: &str, message: &str) {
    let found = problems(from_env::<One<T>>(&[("APP_V", text)]));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "v");
    assert!(found[0].1.contains(message), "{text:?}: {found:?}");
}

#[test]
fn booleans() {
    for (text, expected) in [("true", true), ("TRUE", true), ("1", true), (" false ", false), ("0", false)] {
        accepts(text, expected);
    }
    for text in ["", "yes", "on", "2", "hunter2-planted"] {
        refuses::<bool>(text, "expected true or false");
    }
}

#[test]
fn integers() {
    accepts(" 42 ", 42u8);
    accepts("-1", -1i64);
    accepts(&u64::MAX.to_string(), u64::MAX);
    accepts(&u128::MAX.to_string(), u128::MAX);
    accepts(&i128::MIN.to_string(), i128::MIN);
    accepts("7", std::num::NonZeroU16::new(7).unwrap());
    refuses::<u16>("65536", "expected an integer from 0 to 65535");
    refuses::<u16>("-1", "expected an integer from 0 to 65535");
    for text in
        ["", "1.0", "0x10", "1_000", "1e3", "hunter2-planted", "99999999999999999999999999999999999999999"]
    {
        refuses::<i32>(text, "expected an integer from -2147483648 to 2147483647");
    }
    refuses::<std::num::NonZeroU16>("0", "nonzero");
}

#[test]
fn floats_must_be_finite() {
    accepts("1.5", 1.5f64);
    accepts("2", 2.0f64);
    accepts("1e3", 1000.0f32);
    for text in ["nan", "inf", "-infinity", "1e999", "", "hunter2-planted"] {
        refuses::<f64>(text, "expected a finite number");
    }
    refuses::<f32>("1e300", "expected a finite number");
    for value in ["nan", "inf", "1e999"] {
        assert_eq!(settings_of(from_file::<One<f64>>(&format!("v = {value}\n"), &[])), ["v"], "{value}");
    }
}

#[test]
fn text_is_taken_verbatim() {
    accepts(" 5 ", " 5 ".to_owned());
    accepts("", String::new());
    accepts("", Some(String::new()));
    accepts("true", "true".to_owned());
    accepts("/srv/app", PathBuf::from("/srv/app"));
    accepts("ü", 'ü');
    refuses::<char>("hunter2-planted", "single character");
}

#[test]
fn parsed_text_types_say_what_they_expect_without_the_value() {
    accepts("127.0.0.1:80", "127.0.0.1:80".parse::<SocketAddr>().unwrap());
    refuses::<IpAddr>(PLANTED, "expected IP address");
}

#[test]
fn lists_are_separated_by_commas() {
    accepts("a, b ,c", vec!["a".to_owned(), "b".to_owned(), "c".to_owned()]);
    accepts("1,2", vec![1u8, 2]);
    accepts("1,2", (1u8, 2u8));
    accepts("", Vec::<String>::new());
    refuses::<Vec<String>>("a,,hunter2-planted", "without empty items");
    refuses::<(u8, u8)>("1,2,3", "tuple of size 2");
    assert_eq!(
        settings_of(from_env::<One<Vec<u8>>>(&[("APP_V", "1,hunter2-planted,300")])),
        ["v[1]", "v[2]"]
    );
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Store {
    Memory,
    Disk(PathBuf),
    RemoteBlob { bucket: String, region: Option<String> },
}

#[test]
fn enums_by_name_or_as_a_section() {
    accepts("memory", Store::Memory);
    let disk = from_env::<One<Store>>(&[("APP_V__DISK", "/data")]).unwrap().v;
    assert_eq!(disk, Store::Disk("/data".into()));
    let object =
        from_file::<One<Store>>("[v.remote_blob]\nbucket = 'b'\n", &[("APP_V__REMOTE_BLOB__REGION", "eu")]);
    let expected = Store::RemoteBlob { bucket: "b".into(), region: Some("eu".into()) };
    assert_eq!(object.unwrap().v, expected);
    let replaced = from_file::<One<Store>>("v = 'memory'\n", &[("APP_V__DISK", "/data")]).unwrap().v;
    assert_eq!(replaced, Store::Disk("/data".into()), "the environment may choose another variant");

    refuses::<Store>("Memory", "expected one of `memory`, `disk`, `remote_blob`");
    refuses::<Store>(PLANTED, "expected one of `memory`, `disk`, `remote_blob`");
    refuses::<Store>("disk", "needs settings of its own");
    let two = from_env::<One<Store>>(&[("APP_V__DISK", "/d"), ("APP_V__MEMORY", PLANTED)]);
    assert!(problems(two)[0].1.contains("exactly one variant"));
    let missing = from_env::<One<Store>>(&[("APP_V__REMOTE_BLOB__REGION", "eu")]);
    assert_eq!(settings_of(missing), ["v.remote_blob.bucket"]);
    let unknown = from_env::<One<Store>>(&[("APP_V__REMOTE_BLOB__BUCKT", PLANTED)]);
    assert_eq!(settings_of(unknown), ["v.remote_blob.bucket", "v.remote_blob.buckt"]);
}

#[test]
fn file_values_keep_their_toml_type() {
    let ok: One<(u8, i64, f64, String, Vec<u8>)> =
        from_file("v = [0x10, -1_000, 2, 2020-01-02, [1, 2]]\n", &[]).unwrap();
    assert_eq!(ok.v, (16, -1000, 2.0, "2020-01-02".into(), vec![1, 2]));
    assert_eq!(settings_of(from_file::<One<u8>>("v = '5'\n", &[])), ["v"], "a quoted number is text");
    assert_eq!(settings_of(from_file::<One<String>>("v = 5\n", &[])), ["v"]);
    assert_eq!(settings_of(from_file::<One<u8>>("v = 5.0\n", &[])), ["v"]);
    assert_eq!(settings_of(from_file::<One<bool>>("v = 1\n", &[])), ["v"]);
}

// ---- problems are reported together ----

#[test]
fn every_problem_is_reported_at_once_with_its_source() {
    let file = TempFile::new(
        "titel = 'hunter2-planted'\ndebug = 'hunter2-planted'\n\n[database]\npool_size = -1\nurll = 'hunter2-planted'\n",
    );
    let result =
        loader(&[("APP_DATABASE__TIMEOUT", PLANTED), ("APP_NOPE", PLANTED), ("APP_database__url", PLANTED)])
            .file(file.path())
            .load::<App>();
    let error = result.unwrap_err();
    assert_no_leak(&error);
    let found: Vec<_> =
        error.problems().iter().map(|p| (p.setting().unwrap_or("-"), p.source().clone())).collect();
    let line = |n| SettingSource::File { path: file.path(), line: Some(n) };
    let var = |n: &str| SettingSource::Env(n.into());
    let expected = [
        ("-", var("APP_database__url")),
        ("database.pool_size", line(5)),
        ("database.timeout", var("APP_DATABASE__TIMEOUT")),
        ("database.url", SettingSource::Unset),
        ("database.urll", line(6)),
        ("debug", line(2)),
        ("nope", var("APP_NOPE")),
        ("titel", line(1)),
    ];
    assert_eq!(found, expected, "{error}");
    assert!(!error.is_incomplete());
    let text = error.to_string();
    assert!(text.starts_with("invalid settings (8 problems)\n"), "{text}");
    assert!(text.contains("unknown setting; expected one of `title`, `debug`, `database`"), "{text}");
    assert!(text.contains("set APP_DATABASE__URL, or this key in the settings file"), "{text}");
    assert!(text.contains("(environment variable APP_DATABASE__TIMEOUT)"), "{text}");
    assert!(text.contains("app.toml line 5)"), "{text}");
}

#[test]
fn all_missing_settings_are_reported_whatever_their_type() {
    #[derive(Debug, Deserialize)]
    #[allow(dead_code)]
    struct Many {
        name: String,
        key: Secret,
        port: std::num::NonZeroU16,
        addr: SocketAddr,
        store: Store,
        hosts: Vec<String>,
        pair: (u8, IpAddr),
        ratio: f32,
        optional: Option<u8>,
        section: Database,
        all_defaults: AllDefaults,
        last: bool,
    }
    #[derive(Debug, Deserialize)]
    #[allow(dead_code)]
    struct AllDefaults {
        #[serde(default)]
        a: u8,
    }
    let error = from_env::<Many>(&[]).unwrap_err();
    let mut found: Vec<_> = error.problems().iter().map(|p| p.setting().unwrap()).collect();
    found.sort();
    let mut expected = vec![
        "name",
        "key",
        "port",
        "addr",
        "store",
        "hosts",
        "pair",
        "ratio",
        "section.url",
        "all_defaults",
        "last",
    ];
    expected.sort();
    assert_eq!(found, expected, "a missing section is described by what is missing in it: {error}");
    assert!(!error.is_incomplete());
}

#[test]
fn a_type_no_stand_in_fits_is_checked_last_and_said_so() {
    #[derive(Debug, Deserialize)]
    #[serde(try_from = "String")]
    struct Picky;
    impl TryFrom<String> for Picky {
        type Error = String;
        fn try_from(value: String) -> Result<Self, String> {
            if value == "magic" { Ok(Self) } else { Err(format!("bad value {value}")) }
        }
    }
    #[derive(Debug, Deserialize)]
    #[allow(dead_code)]
    struct S {
        a: Picky,
        b: u8,
        c: u8,
        inner: Inner,
        z: Option<u8>,
    }
    #[derive(Debug, Deserialize)]
    #[allow(dead_code)]
    struct Inner {
        p: Picky,
        q: u8,
    }
    assert!(from_env::<One<Picky>>(&[("APP_V", "magic")]).is_ok());
    let error = from_env::<S>(&[
        ("APP_A", PLANTED),
        ("APP_B", "x"),
        ("APP_C", "1"),
        ("APP_INNER__P", PLANTED),
        ("APP_INNER__Q", "x"),
        ("APP_Z", "x"),
    ])
    .unwrap_err();
    assert_no_leak(&error);
    let found: Vec<_> = error.problems().iter().map(|p| p.setting().unwrap()).collect();
    assert_eq!(found, ["a", "b", "inner.p", "inner.q", "z"]);
    assert!(error.is_incomplete());
    assert!(
        error.problems()[0].message().contains("not in the form this setting requires (expected a string)")
    );
}

#[test]
fn a_section_of_the_wrong_type_is_one_problem() {
    let found = problems(from_file::<App>("database = 'hunter2-planted'\n", &[]));
    assert_eq!(found, [("database".to_owned(), "expected a section (a table of settings)".to_owned())]);
    let found = settings_of(from_env::<App>(&[("APP_DATABASE", PLANTED)]));
    assert_eq!(found, ["database"]);
    // A variable below it does not hide that the file is wrong.
    let found = settings_of(from_file::<App>("database = 'x'\n", &[("APP_DATABASE__URL", "u")]));
    assert_eq!(found, ["database"]);
}

#[test]
fn a_variable_cannot_be_both_a_value_and_a_section() {
    let found = problems(from_env::<App>(&[("APP_DATABASE", PLANTED), ("APP_DATABASE__URL", PLANTED)]));
    assert_eq!(found.len(), 1);
    assert!(found[0].1.contains("set both as a whole and through APP_DATABASE__"), "{found:?}");
}

#[test]
fn errors_in_later_list_items_are_reported() {
    #[derive(Debug, Deserialize)]
    #[allow(dead_code)]
    struct Site {
        host: String,
        port: u16,
    }
    let file = "[[v]]\nhost = 'a'\nport = 'hunter2-planted'\n[[v]]\nport = 1\nhots = 'hunter2-planted'\n";
    assert_eq!(settings_of(from_file::<One<Vec<Site>>>(file, &[])), ["v[0].port", "v[1].host", "v[1].hots"]);
}

#[test]
fn the_number_of_problems_is_bounded() {
    let file = format!("v = [{}]\n", "'x',".repeat(5000));
    let error = from_file::<One<Vec<u8>>>(&file, &[]).unwrap_err();
    assert_eq!(error.problems().len(), 100);
    assert!(error.is_incomplete());
    let file: String = (0..5000).map(|i| format!("k{i} = 1\n")).collect();
    let error = from_file::<App>(&file, &[]).unwrap_err();
    assert_eq!(error.problems().len(), 100);
}

// ---- unknown settings ----

#[test]
fn unknown_variables_are_errors_unless_ignored() {
    let vars: Vars<'_> = &[("APP_DATABASE__URL", "u"), ("APP_BIN", PLANTED), ("APPLE_X", "x"), ("APP", "x")];
    assert_eq!(settings_of(from_env::<App>(vars)), ["bin"]);
    assert!(loader(vars).ignore_var("APP_BIN").load::<App>().is_ok());
    for name in ["APP_", "APP___X", "APP_DATABASE__", "APP_Title", "APP_TI-TLE", "APP_A B"] {
        let result = from_env::<App>(&[("APP_DATABASE__URL", "u"), (name, PLANTED)]);
        let error = result.unwrap_err();
        assert_no_leak(&error);
        assert_eq!(error.problems()[0].source(), &SettingSource::Env(name.into()));
    }
    let deep = format!("APP_{}", vec!["A"; 5000].join("__"));
    assert_eq!(settings_of(from_env::<App>(&[("APP_DATABASE__URL", "u"), (&deep, PLANTED)])), ["-"]);
}

#[test]
fn unknown_settings_in_a_struct_that_denies_them_itself() {
    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Strict {
        a: u8,
        b: u8,
    }
    let file = "x = 'hunter2-planted'\ny = 1\nb = 'hunter2-planted'\n";
    assert_eq!(settings_of(from_file::<Strict>(file, &[("APP_Z", PLANTED)])), ["a", "b", "x", "y", "z"]);
}

#[test]
fn an_unknown_section_lists_each_variable() {
    let vars = [("APP_DATABASE__URL", "u"), ("APP_CACHE__A", PLANTED), ("APP_CACHE__B__C", PLANTED)];
    let error = from_env::<App>(&vars).unwrap_err();
    assert_no_leak(&error);
    let sources: Vec<_> = error.problems().iter().map(|p| p.source().to_string()).collect();
    assert_eq!(sources, ["environment variable APP_CACHE__A", "environment variable APP_CACHE__B__C"]);
}

/// These would silently accept typos, so they are refused instead.
#[test]
fn buffering_serde_attributes_are_refused() {
    #[derive(Debug, Deserialize)]
    #[allow(dead_code)]
    struct Flat {
        #[serde(flatten)]
        database: Database,
    }
    #[derive(Debug, Deserialize)]
    #[serde(tag = "kind")]
    #[allow(dead_code)]
    enum Tagged {
        A { x: u8 },
    }
    #[derive(Debug, Deserialize)]
    #[serde(untagged)]
    #[allow(dead_code)]
    enum Untagged {
        A { x: u8 },
        B(String),
    }
    let error = from_env::<Flat>(&[("APP_URL", "u")]).unwrap_err();
    assert!(error.to_string().contains("flatten"), "{error}");
    for result in [
        from_file::<One<Tagged>>("v = { kind = 'A', x = 1, y = 2 }\n", &[]).map(drop),
        from_file::<One<Untagged>>("v = { x = 1, y = 2 }\n", &[]).map(drop),
        from_file::<One<Flat>>("[v]\nurl = 'u'\nurll = 'u'\n", &[]).map(drop),
    ] {
        assert!(problems(result)[0].1.contains("do not support"));
    }
    assert!(from_env::<One<Untagged>>(&[("APP_V", "text")]).is_ok(), "harmless for plain values");
}

// ---- the file ----

#[test]
fn malformed_toml_gives_the_position_but_not_the_line() {
    for (content, line) in [
        ("title = 'x'\npassword = hunter2-planted\n", 2),
        ("hunter2-planted\n", 1),
        ("title = 'x'\n\npassword = 'hunter2-planted\n", 3),
        ("password = \"hunter2-planted\\q\"\n", 1),
        ("a = 1\na = 'hunter2-planted'\n", 2),
        ("[database\nurl = 'hunter2-planted'\n", 1),
    ] {
        let file = TempFile::new(content);
        let error = loader(&[]).file(file.path()).load::<App>().unwrap_err();
        assert_no_leak(&error);
        assert_eq!(error.problems().len(), 1, "missing settings are not claimed: {error}");
        let source = SettingSource::File { path: file.path(), line: Some(line) };
        assert_eq!(error.problems()[0].source(), &source, "{content}: {error}");
        assert!(error.is_incomplete());
    }
}

#[test]
fn a_broken_file_does_not_hide_broken_variables() {
    let file = TempFile::new("= hunter2-planted");
    let error = loader(&[("APP_DEBUG", PLANTED), ("APP_NOPE", PLANTED)]).file(file.path()).load::<App>();
    assert_eq!(settings_of(error), ["-", "debug", "nope"]);
}

#[test]
fn which_file_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name);
    for name in ["default", "env", "explicit"] {
        std::fs::write(at(name), format!("v = '{name}'\n")).unwrap();
    }
    let env = |path: &Path| [("APP_SETTINGS_FILE", path.as_os_str().to_owned())];
    let new = || SettingsLoader::new("APP").environment(Vec::<(OsString, OsString)>::new());
    let v = |l: SettingsLoader| l.load::<One<String>>().map(|o| o.v);

    assert_eq!(v(new().optional_file(at("default"))).unwrap(), "default");
    assert_eq!(v(new().optional_file(at("default")).environment(env(&at("env")))).unwrap(), "env");
    let all = new().optional_file(at("default")).environment(env(&at("env"))).file(at("explicit"));
    assert_eq!(v(all).unwrap(), "explicit");

    // An absent optional file is fine: only the setting itself is missing then.
    assert_eq!(settings_of(v(new().optional_file(at("absent")))), ["v"]);
    for named in [
        new().file(at("absent")),
        new().environment(env(&at("absent"))),
        new().environment(env(Path::new(""))),
    ] {
        let found = problems(v(named.optional_file(at("default"))));
        assert_eq!(found, [("-".to_owned(), "the settings file does not exist".to_owned())]);
    }
}

#[test]
fn files_that_cannot_be_read() {
    let dir = tempfile::tempdir().unwrap();
    let message = |path: &Path| {
        // Being optional only excuses absence.
        let optional = problems(loader(&[]).optional_file(path).load::<App>());
        assert_eq!(problems(loader(&[]).file(path).load::<App>()), optional);
        assert_eq!(optional.len(), 1);
        optional[0].1.clone()
    };
    assert_eq!(message(dir.path()), "the settings file is a directory");

    let big = dir.path().join("big");
    std::fs::write(&big, vec![b'#'; MAX_SETTINGS_FILE_BYTES as usize + 1]).unwrap();
    assert_eq!(message(&big), "the settings file is larger than 256 KiB");
    let full =
        [b"[database]\nurl = 'u'\n#".to_vec(), vec![b'#'; MAX_SETTINGS_FILE_BYTES as usize - 22]].concat();
    assert_eq!(full.len() as u64, MAX_SETTINGS_FILE_BYTES);
    std::fs::write(&big, full).unwrap();
    assert!(loader(&[]).file(&big).load::<App>().is_ok(), "the limit itself is allowed");

    let binary = dir.path().join("binary");
    std::fs::write(&binary, b"title = 'hunter2-planted\xff'").unwrap();
    assert_eq!(message(&binary), "the settings file is not valid UTF-8");
}

#[cfg(unix)]
#[test]
fn unusual_unix_files() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("link");
    symlink(dir.path().join("gone"), &link).unwrap();
    let found = problems(loader(&[]).optional_file(&link).load::<App>());
    assert_eq!(found[0].1, "the settings file does not exist", "a dangling link is not an absent file");

    let found = problems(loader(&[]).file("/dev/null").load::<App>());
    assert_eq!(found[0].1, "the settings file is not a regular file");

    let locked = dir.path().join("locked");
    std::fs::write(&locked, "title = 'x'").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::File::open(&locked).is_ok() {
        eprintln!("running as root: file permissions cannot be tested");
        return;
    }
    let found = problems(loader(&[]).optional_file(&locked).load::<App>());
    assert!(found[0].1.starts_with("cannot read the settings file: "), "{found:?}");
}

#[test]
fn hostile_nesting_does_not_overflow_the_stack() {
    let dotted = format!("{} = 1\n", vec!["a"; 50_000].join("."));
    let arrays = format!("v = {}", "[".repeat(100_000));
    let tables = format!("[{}]\n", vec!["a"; 50_000].join("."));
    for content in [dotted, arrays, tables] {
        assert!(from_file::<App>(&content, &[]).is_err());
    }
}

// ---- non-UTF-8 ----

#[cfg(unix)]
#[test]
fn non_utf8_variables_are_named() {
    use std::os::unix::ffi::OsStringExt;
    let bytes = |b: &[u8]| OsString::from_vec(b.to_vec());
    let vars = vec![
        (bytes(b"APP_DATABASE__URL"), bytes(b"hunter2-planted\xff")),
        (bytes(b"APP_X\xff"), bytes(b"hunter2-planted")),
        (bytes(b"UNRELATED\xff"), bytes(b"\xff")),
    ];
    let error = SettingsLoader::new("APP").environment(vars).load::<App>().unwrap_err();
    assert_no_leak(&error);
    assert_eq!(error.problems().len(), 2, "{error}");
    assert!(error.problems()[0].message().contains("name of this variable is not valid UTF-8"));
    assert_eq!(error.problems()[1].setting(), Some("database.url"));
    assert_eq!(error.problems()[1].source(), &SettingSource::Env("APP_DATABASE__URL".into()));
    assert!(error.problems()[1].message().contains("not valid UTF-8"));
}

// ---- validation, prefix, secrets ----

#[test]
fn validation_reports_with_the_source_and_together_with_unknown_settings() {
    let file = TempFile::new("title = 'x'\nnope = 1\n[database]\nurl = 'u'\n");
    let load = |vars: Vars<'_>| {
        loader(vars).file(file.path()).load_with(|app: &App, problems| {
            if app.title.len() < 3 {
                problems.add("title", "must have at least 3 characters");
            }
            if app.database.pool_size > 5 {
                problems.add("database.pool_size", "must be at most 5");
            }
            assert_eq!(problems.is_empty(), app.title.len() >= 3 && app.database.pool_size <= 5);
        })
    };
    let error = load(&[]).unwrap_err();
    let found: Vec<_> = error.problems().iter().map(|p| (p.setting().unwrap(), p.source().clone())).collect();
    let line = |n| SettingSource::File { path: file.path(), line: Some(n) };
    let expected = [("database.pool_size", SettingSource::Unset), ("nope", line(2)), ("title", line(1))];
    assert_eq!(found, expected);
    let error = load(&[("APP_DATABASE__POOL_SIZE", "6"), ("APP_TITLE", "long")]).unwrap_err();
    assert_eq!(error.problems()[0].source(), &SettingSource::Env("APP_DATABASE__POOL_SIZE".into()));
}

#[test]
fn validation_does_not_run_on_unusable_settings() {
    let result = loader(&[("APP_DATABASE__URL", "u"), ("APP_DEBUG", "x")])
        .load_with(|_: &App, _| panic!("there is no complete value to validate"));
    assert_eq!(settings_of(result), ["debug"]);
}

#[test]
fn a_section_that_rejects_itself_as_a_whole() {
    #[derive(Debug, Deserialize)]
    #[serde(try_from = "Raw")]
    struct Range;
    #[derive(Deserialize)]
    struct Raw {
        min: u8,
        max: u8,
    }
    impl TryFrom<Raw> for Range {
        type Error = String;
        fn try_from(raw: Raw) -> Result<Self, String> {
            if raw.min <= raw.max { Ok(Self) } else { Err(format!("{} > {}", raw.min, raw.max)) }
        }
    }
    let found = problems(from_env::<One<Range>>(&[("APP_V__MIN", "2"), ("APP_V__MAX", "1")]));
    assert_eq!(found, [("v".to_owned(), "the settings of this section are not valid together".to_owned())]);
    assert_eq!(settings_of(from_env::<One<Range>>(&[])), ["v.max", "v.min"]);
    // With a broken member, the combination cannot be judged.
    assert_eq!(settings_of(from_env::<One<Range>>(&[("APP_V__MIN", "2"), ("APP_V__MAX", "x")])), ["v.max"]);
}

#[test]
fn unusable_prefixes_are_errors_not_panics() {
    for prefix in ["", "app", "APP_", "A__B", "1APP", "MY-APP", "CARAVEL", "CARAVEL_X"] {
        let result = SettingsLoader::new(prefix).environment([("X", "y")]).load::<One<u8>>();
        assert_eq!(problems(result).len(), 1, "{prefix:?}");
    }
    assert_eq!(
        SettingsLoader::new("MY_APP2").environment([("MY_APP2_V", "1")]).load::<One<u8>>().unwrap().v,
        1
    );
}

#[test]
fn secrets_never_show() {
    #[derive(Debug, Deserialize)]
    struct S {
        key: Secret,
        backup: Option<Secret>,
    }
    let s: S = from_file("key = 'hunter2-planted'\n", &[("APP_BACKUP", PLANTED)]).unwrap();
    assert_eq!(s.key.expose(), PLANTED);
    assert_eq!(s.backup.as_ref().unwrap().expose(), PLANTED);
    assert_eq!(format!("{s:?}"), "S { key: Secret(***), backup: Some(Secret(***)) }");
    assert_eq!(format!("{} {:#?}", s.key, s.key.clone()), "*** Secret(***)");
    assert!(Secret::default().is_empty() && !Secret::from("x").is_empty());

    // Wrong type, wrong shape, wrong place.
    assert_eq!(settings_of(from_file::<S>("key = ['hunter2-planted']\n", &[])), ["key"]);
    assert_eq!(settings_of(from_file::<S>("key = { a = 'hunter2-planted' }\n", &[])), ["key"]);
    assert_eq!(settings_of(from_file::<S>("kee = 'hunter2-planted'\n", &[])), ["kee", "key"]);
    assert_eq!(settings_of(from_env::<S>(&[("APP_KEY__X", PLANTED)])), ["key"]);

    let l = loader(&[("APP_KEY", PLANTED)]);
    assert_eq!(format!("{l:?}"), r#"SettingsLoader { prefix: "APP", .. }"#);
}

#[test]
fn numbers_that_are_secrets_do_not_show_either() {
    let error = from_file::<One<Secret>>("v = 48151623\n", &[]).unwrap_err();
    assert!(!format!("{error} {error:?}").contains("48151623"));
    let error = from_env::<One<u8>>(&[("APP_V", "48151623")]).unwrap_err();
    assert!(!format!("{error} {error:?}").contains("48151623"));
}

#[test]
fn control_characters_in_names_cannot_forge_lines() {
    let error = from_file::<App>("\"a\\n  - forged\\u001b[31m\" = 1\ndatabase.url = 'u'\n", &[]).unwrap_err();
    assert_eq!(error.to_string().lines().count(), 2, "{error}");
    assert!(!error.to_string().contains('\u{1b}'));
}

/// The process environment is the default source. `cargo test` sets `CARGO_MANIFEST_DIR`.
#[test]
fn the_process_environment_is_read_by_default() {
    #[derive(Deserialize)]
    struct Manifest {
        dir: PathBuf,
    }
    let manifest: Manifest = SettingsLoader::new("CARGO_MANIFEST")
        .ignore_var("CARGO_MANIFEST_PATH")
        .ignore_var("CARGO_MANIFEST_LINKS")
        .load()
        .unwrap();
    assert_eq!(manifest.dir, Path::new(env!("CARGO_MANIFEST_DIR")));
}
