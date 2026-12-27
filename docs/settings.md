# Application settings

Your application's own settings are a plain serde struct, loaded once at startup from an optional TOML file and the
environment. If anything is wrong, `runserver` and `worker` exit with every problem listed, before they open the database.
The framework's own flags and variables are separate and unchanged: [configuration.md](configuration.md).

## Define and load

```rust
// src/settings.rs
use caravel_cli::settings::{Problems, Secret, SettingsError, SettingsLoader};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct Settings {
    #[serde(default = "default_title")]
    pub title: String,
    pub smtp: Smtp,
}

#[derive(Debug, Deserialize)]
pub struct Smtp {
    pub host: String,               // required
    #[serde(default = "default_port")]
    pub port: u16,
    pub password: Option<Secret>,   // optional
}

fn default_title() -> String {
    "My shop".into()
}

fn default_port() -> u16 {
    587
}

impl Settings {
    pub fn load() -> Result<Self, SettingsError> {
        SettingsLoader::new("SHOP").optional_file("shop.toml").load_with(Self::check)
    }

    /// Rules the types cannot express. Describe the rule; do not quote the value.
    fn check(&self, problems: &mut Problems) {
        if self.smtp.host.is_empty() {
            problems.add("smtp.host", "must not be empty");
        }
    }
}
```

Hand the value to what needs it in `Project::startup`. Nothing is global, and nothing is read again later:

```rust
// src/lib.rs
use caravel_cli::{CliError, Startup};

impl caravel_cli::Project for Shop {
    // ... type Migrator, admin_site ...

    fn startup() -> Result<Startup, CliError> {
        let settings = Settings::load()?;
        Ok(Startup::of::<Self>().with_router(move |db, config| router(db, config, &settings)))
    }
}
```

`Startup::with_workers` does the same for `run_workers`. Without `startup`, `Project::router` and `Project::run_workers` are
used as before. Other commands (`migrate`, `createsuperuser`, `openapi export`, …) do not call `startup`, so they work without the
application's settings. The blog example does this in `examples/blog/src/settings.rs`.

## Where values come from

The environment wins over the file, and the file over serde defaults, setting by setting: a variable for `smtp.host` leaves
`smtp.port` from the file in place.

```toml
# shop.toml
title = "Corner shop"

[smtp]
host = "mail.example.com"
```

**Variables** are `<PREFIX>_` plus the field path in upper case, with **two** underscores between levels: `smtp.host` is
`SHOP_SMTP__HOST`, and a field `api_docs` is `SHOP_API_DOCS`. Dashes in a name become underscores. Do not use `__` inside a field
name. The prefix is upper-case letters, digits and single underscores; `CARAVEL` is reserved.

**The file** is the first of: the path given to `.file(path)`, the path in `<PREFIX>_SETTINGS_FILE`, the path given to
`.optional_file(path)`. Only the last may be absent. A relative path is relative to the working directory. The file must be a regular
file of at most 256 KiB in UTF-8.

**Unknown names are errors**, both keys in the file and variables with the prefix, so a typo cannot go unnoticed. If a variable with
your prefix belongs to something else, name it with `.ignore_var("SHOP_BIN")`. On Kubernetes, a Service called `shop` adds
variables such as `SHOP_SERVICE_HOST` to every pod in its namespace: set `enableServiceLinks: false` or choose another prefix.

## How variables are converted

The struct's type decides. In the file, values have their TOML type, and a quoted number is text.

| Type | Accepted text |
|---|---|
| `String`, `Secret`, `PathBuf`, … | taken as is, including spaces and the empty string |
| `bool` | `true`, `false` (any case), `1`, `0` |
| integers | decimal, within the range of the type |
| floats | decimal or `1e3`; `nan` and `inf` are refused (in the file too) |
| lists | items separated by commas, spaces around them removed: `a, b`; the empty string is an empty list |
| enums | the variant's exact name; a variant with data is a section: `SHOP_STORE__DISK=/data` |
| `Option<T>` | like `T`; leave the variable out for `None` (an *empty* variable is a value) |
| sections and maps | one variable per entry, `SHOP_LIMITS__READ=5`; new map keys are lower-cased |

For numbers, booleans and lists, surrounding spaces are ignored. A list from a variable replaces the file's list. Items that contain commas,
and lists of sections, can only be written in the file.

`#[serde(flatten)]`, `#[serde(tag)]` and `#[serde(untagged)]` on a section are refused at startup, because serde would hide
unknown keys in it.

## What an operator sees

```text
error: invalid settings (3 problems)
  - smtp.host: required but not set; set SHOP_SMTP__HOST, or this key in the settings file
  - smtp.port: expected an integer from 0 to 65535 (environment variable SHOP_SMTP__PORT)
  - tilte: unknown setting; expected one of `title`, `smtp` (shop.toml line 1)
```

The offending **value is never shown**, nor is the line of a malformed file, because either may be a secret in the wrong place. For the same
reason the message of a type's own `TryFrom` or `FromStr` is replaced by a general one; put rules that deserve an explanation in the
validation function, whose messages are shown as written. It runs only when every setting has a usable value.

If a problem prevents other settings from being checked (a malformed file, for instance), the message says so.

## Secrets

`Secret` is a string that prints as `***` in `Debug` and `Display`, does not implement `Serialize`, and is read with
`expose()`. Use it for passwords and keys. It does not wipe memory, and a secret in a plain `String` field is not protected
from your own `{:?}`.

## Testing

Pass the environment in instead of changing the process's:

```rust
let settings: Settings =
    SettingsLoader::new("SHOP").environment([("SHOP_SMTP__HOST", "localhost")]).load()?;
```

Without `.optional_file` or `.file`, no file is read unless that environment has `SHOP_SETTINGS_FILE`.
