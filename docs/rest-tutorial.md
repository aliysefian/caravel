# Build a REST API: a worked example

In this example you build a **support-ticket API** for a help desk: other programs can create tickets, list the urgent
ones, and close them. It takes a new project and shows **every file you touch**. All paths are relative to your project
folder, `helpdesk/`.

## What you get

| Method and URL | What it does |
|---|---|
| `GET /api/v1/tickets` | list tickets (pages, filters, search) |
| `POST /api/v1/tickets` | create a ticket |
| `GET /api/v1/tickets/{id}` | read one ticket |
| `PUT` / `PATCH /api/v1/tickets/{id}` | replace / change a ticket |
| `DELETE /api/v1/tickets/{id}` | delete a ticket |
| `GET /docs/` | Swagger UI: try the API in the browser |
| `GET /openapi.json` | the OpenAPI document for client generators |

## 1. Create the project and the app

```bash
caravel new helpdesk --framework-path /path/to/caravel
cd helpdesk
caravel startapp tickets
```

Already have a project? Run only `caravel startapp tickets` inside it. `startapp` creates these files:

| File | What it is for |
|---|---|
| `src/tickets/models.rs` | the fields of a ticket |
| `src/tickets/migration.rs` | creates the `tickets` table |
| `src/tickets/serializers.rs` | what clients may send and receive, and validation |
| `src/tickets/views.rs` | copies request data into the model |
| `src/tickets/permissions.rs` | who may read and write |
| `src/tickets/services.rs` | your business rules |
| `src/tickets/urls.rs` | the REST routes |
| `src/tickets/admin.rs` | shows tickets in the admin |
| `src/tickets/mod.rs` | lists the files above |

## 2. Add your own field: `priority`

A new app already has `title`, `body` and `done`. Add a priority from 1 (low) to 3 (urgent). Do this **before** the first
`migrate`. After a table exists, a change needs a new migration instead (see [migrations](migrations.md)).

### `src/tickets/models.rs`

Add the field to `Model`:

```rust
    #[admin(filterable)]
    pub priority: i32,
```

`filterable` allows `?priority=3` in the URL.

### `src/tickets/migration.rs`

Add `Priority` to the `enum Item` list, and this column in `up`:

```rust
                .col(ColumnDef::new(Item::Priority).integer().not_null())
```

### `src/tickets/serializers.rs`

A field is only visible to API clients if it is listed here. Replace the file with:

```rust
//! Request and response DTOs. Only fields listed here can be written or read through the REST API.

use caravel_rest::validate::check;
use caravel_rest::{Patch, Validate, ValidationErrors};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::models;

const TITLE_MAX: usize = 200;

fn priority_rules(e: &mut ValidationErrors, priority: i32) {
    if !(1..=3).contains(&priority) {
        e.add("priority", "Use 1 (low), 2 (normal) or 3 (urgent).");
    }
}

fn title_rules(e: &mut ValidationErrors, title: &str) {
    check::not_blank(e, "title", title);
    check::max_chars(e, "title", title, TITLE_MAX);
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TicketsCreate {
    #[schema(max_length = 200)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    pub priority: i32,
}

impl Validate for TicketsCreate {
    fn validate(&self, e: &mut ValidationErrors) {
        title_rules(e, &self.title);
        priority_rules(e, self.priority);
    }
}

/// `PUT`: every writable field.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TicketsUpdate {
    #[schema(max_length = 200)]
    pub title: String,
    pub body: String,
    pub done: bool,
    pub priority: i32,
}

impl Validate for TicketsUpdate {
    fn validate(&self, e: &mut ValidationErrors) {
        title_rules(e, &self.title);
        priority_rules(e, self.priority);
    }
}

/// `PATCH`: absent fields are left alone; `null` is refused because no column is nullable.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TicketsPatch {
    #[serde(default)]
    #[schema(value_type = Option<String>, max_length = 200)]
    pub title: Patch<String>,
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub body: Patch<String>,
    #[serde(default)]
    #[schema(value_type = Option<bool>)]
    pub done: Patch<bool>,
    #[serde(default)]
    #[schema(value_type = Option<i32>)]
    pub priority: Patch<i32>,
}

impl Validate for TicketsPatch {
    fn validate(&self, e: &mut ValidationErrors) {
        for (field, null) in [("title", self.title.is_null()), ("body", self.body.is_null()), ("done", self.done.is_null()), ("priority", self.priority.is_null())] {
            if null {
                e.add(field, "This field may not be null.");
            }
        }
        if let Some(t) = self.title.value() {
            title_rules(e, t);
        }
        if let Some(p) = self.priority.value() {
            priority_rules(e, *p);
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TicketsResponse {
    #[schema(read_only)]
    pub id: i32,
    pub title: String,
    pub body: String,
    pub done: bool,
    pub priority: i32,
}

impl From<&models::Model> for TicketsResponse {
    fn from(m: &models::Model) -> Self {
        Self { id: m.id, title: m.title.clone(), body: m.body.clone(), done: m.done, priority: m.priority }
    }
}
```

### `src/tickets/views.rs`

Copy `priority` into the model in these three functions:

```rust
    fn create(&self, dto: TicketsCreate) -> models::ActiveModel {
        models::ActiveModel {
            title: Set(services::normalize_title(&dto.title)),
            body: Set(dto.body),
            done: Set(false),
            priority: Set(dto.priority),
            ..Default::default()
        }
    }

    fn update(&self, a: &mut models::ActiveModel, dto: TicketsUpdate) {
        a.title = Set(services::normalize_title(&dto.title));
        a.body = Set(dto.body);
        a.done = Set(dto.done);
        a.priority = Set(dto.priority);
    }

    fn patch(&self, a: &mut models::ActiveModel, dto: TicketsPatch) {
        if let Some(t) = dto.title.value() {
            a.title = Set(services::normalize_title(t));
        }
        if let Some(b) = dto.body.value() {
            a.body = Set(b.clone());
        }
        if let Some(d) = dto.done.value() {
            a.done = Set(*d);
        }
        if let Some(p) = dto.priority.value() {
            a.priority = Set(*p);
        }
    }
```

## 3. Switch the app on

Nothing is active until you add four lines. `startapp` leaves a marker comment for each; replace the marker with the line.

| File | Replace this comment | With this line |
|---|---|---|
| `src/lib.rs` | `// startapp:mod` | `pub mod tickets;` |
| `src/migrator.rs` | `// startapp:migration` | `m.push(Box::new(crate::tickets::migration::Migration));` |
| `src/lib.rs` | `// startapp:admin` | `let site = tickets::admin::register(site, db.clone()).expect("unique slugs");` |
| `src/lib.rs` | `// startapp:rest` | `.merge(tickets::urls::router(db.clone()))` |

Then create the tables, create a user and start the server:

```bash
caravel migrate
caravel createsuperuser --username admin
caravel runserver
```

## 4. Try it in the browser (Swagger UI)

1. Sign in at <http://127.0.0.1:8000/admin/>.
2. Open <http://127.0.0.1:8000/docs/> in the same browser.
3. To **read**, open `GET /api/v1/tickets`, click **Try it out**, then **Execute**.
4. To **write**, first get your CSRF token: open <http://127.0.0.1:8000/admin/api/session> and copy the token. In Swagger
   UI click **Authorize** and paste it into `csrfToken`.

## 5. Call it from a program (token)

Scripts, mobile apps and other servers use a token instead of signing in. Create one in a second terminal, in the project folder:

```bash
caravel createtoken --username admin --name my-script
```

The secret starts with `cv_` and is shown **once**. Then:

```bash
export TOKEN=cv_paste_your_token_here
export API=http://127.0.0.1:8000/api/v1/tickets
```

**Create a ticket**

```bash
curl -i -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"title":"Printer is broken","body":"Room 4","priority":3}' $API
```

Answer: `201 Created`, with the new ticket:

```json
{"body":"Room 4","done":false,"id":1,"priority":3,"title":"Printer is broken"}
```

**List urgent tickets that mention "printer"**

```bash
curl -H "Authorization: Bearer $TOKEN" "$API?priority=3&search=printer"
```

The tickets are in `results`; `count`, `page` and `total_pages` describe the list.

**Close a ticket**

Updates need the ticket's current version, so that two people cannot silently overwrite each other. Read the ticket and
copy the `etag` header:

```bash
curl -i -H "Authorization: Bearer $TOKEN" $API/1
```

Send it back in `If-Match`, including the quotes:

```bash
curl -X PATCH -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -H 'If-Match: "paste-the-etag-here"' -d '{"done":true}' $API/1
```

## When something goes wrong

| Status | Meaning | Fix |
|---|---|---|
| `401` | no valid sign-in or token | check the `Authorization` header; the token may have expired |
| `403` | signed in, but not allowed | grant access (below); in the browser, add the CSRF token |
| `404` | wrong URL | the API is under `/api/v1/`; check the four lines in step 3 |
| `412` | the ticket changed since you read it | read it again and use the new `etag` |
| `422` | invalid data, for example `"priority": 9` | the answer's `errors` names the field |
| `428` | `If-Match` is missing | add it, as above |

## Give other users access

Any signed-in user can read tickets; writing needs a grant (the rule is in `src/tickets/permissions.rs`):

```bash
caravel createuser --username agent
caravel grant --username agent --model tickets --actions add,change
caravel createtoken --username agent --name agent-app
```

## Change the docs settings

In `src/lib.rs`, the function `rest_api` builds `RestConfig`. To switch Swagger UI off in production, use
`docs: DocsConfig::disabled()`. See [OpenAPI and Swagger UI](rest-openapi.md). For custom actions, function views, CORS
and rate limits, see the [REST framework guide](rest-framework.md).
