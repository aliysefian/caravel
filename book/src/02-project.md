# Part 2: Your first project

## Create it

From any directory *outside* the Caravel checkout:

```bash
caravel new mysite --framework-path /path/to/caravel
cd mysite
```

`--framework-path` is the folder you cloned in Part 1. (Until Caravel is published, new
projects depend on that folder directly.)

## What was created

```text
mysite/
├── Cargo.toml
└── src/
    ├── main.rs                      # starts the command line
    ├── lib.rs                       # lists which models the admin may show
    ├── note.rs                      # a ready-made example model
    ├── migrator.rs                  # the ordered list of migrations
    └── migrator/m0001_create_note.rs
```

Open `src/lib.rs`. This is the heart of a Caravel project:

```rust
fn admin_site(db: DatabaseConnection, config: AdminConfig) -> AdminSite {
    // Only models registered here appear in the admin.
    AdminSite::new(db.clone(), config)
        .register(SeaAdapter::<note::Model>::new(db))
        .expect("unique slugs")
}
```

Nothing is exposed automatically. **If a model is not registered here, it does not exist
as far as the admin is concerned.** You will rely on that later.

## Create the database

```bash
caravel migrate
```

```text
Applied 3 migration(s).
```

Three migrations ran: two that belong to Caravel (accounts, permissions and the audit
log) and one for the example `Note` model. See them any time with:

```bash
caravel migrate --status
```

A file called `db.sqlite3` now exists in your project folder. That is your whole database.

## Create the first administrator

```bash
caravel createsuperuser --username admin
```

You are asked for a password twice (at least 12 characters). **There are no default
accounts**, so until you do this nobody can sign in at all.

## Run it

```bash
caravel runserver
```

Open <http://127.0.0.1:8000/admin/>, sign in, and click **Notes**. You are looking at an
admin generated from nothing but a Rust struct. Create a note. Edit it. Delete it.

By default the server listens on `127.0.0.1` only — your own machine. Caravel refuses to
bind to anything else unless you say a TLS proxy sits in front of it
([why](https://github.com/aliysefian/caravel/blob/main/docs/deployment.md)).

Press `Ctrl-C` to stop the server.

**Next:** [write your own model →](03-model.md)
