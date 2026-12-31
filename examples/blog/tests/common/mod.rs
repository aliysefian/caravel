#![allow(dead_code)]
use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use blog::migrator::Migrator;
use caravel_admin::{AdminConfig, PasswordResetMail, auth};
use caravel_core::mail::{Mailbox, MemoryMailer};
use caravel_orm::testing::{Factory, TestDatabase};
use http_body_util::BodyExt;
use sea_orm::{ActiveValue::Set, DatabaseConnection};
use sea_orm_migration::MigratorTrait;
use serde_json::{Value, json};
use tower::ServiceExt;

pub const PASSWORD: &str = "correct horse battery";

/// Posts "Post 1", "Post 2", …: drafts with the content "c" unless a test says otherwise. Written straight to the
/// database, for tests that need posts to exist and do not test how they are created.
pub fn posts() -> Factory<blog::post::Model> {
    Factory::new(|n| blog::post::ActiveModel {
        title: Set(format!("Post {n}")),
        content: Set("c".into()),
        published: Set(false),
        ..Default::default()
    })
}

/// Notes "Note 1", "Note 2", … without an owner: every test must name one.
pub fn notes() -> Factory<blog::note::Model> {
    Factory::new(|n| blog::note::ActiveModel { body: Set(format!("Note {n}")), ..Default::default() })
}

/// A real SQLite file in a temp dir, fully migrated, with one administrator.
pub struct TestApp {
    pub router: Router,
    pub db: DatabaseConnection,
    /// Keeps the throwaway database alive (and removes it afterwards).
    pub t: TestDatabase,
    /// The media directory, removed afterwards.
    pub media: tempfile::TempDir,
    /// Where the blog's mails end up.
    pub mailer: MemoryMailer,
}

/// The configured address of the site, unlike the `Host` the tests send.
pub const PUBLIC_URL: &str = "https://blog.example.com";

#[derive(Clone)]
pub struct Session {
    pub cookie: String,
    pub csrf: String,
}

pub struct Resp {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Value,
}

impl TestApp {
    pub async fn new() -> Self {
        Self::with_config(AdminConfig::default()).await
    }

    pub async fn with_config(config: AdminConfig) -> Self {
        Self::build(config, None).await
    }

    /// Like [`TestApp::new`], recording every SQL statement the application executes after start-up.
    pub async fn with_query_log() -> (Self, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let log = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        (Self::build(AdminConfig::default(), Some(log.clone())).await, log)
    }

    async fn build(config: AdminConfig, log: Option<std::sync::Arc<std::sync::Mutex<Vec<String>>>>) -> Self {
        // SQLite by default; PostgreSQL when CARAVEL_TEST_DATABASE_URL is set.
        let mut t = TestDatabase::new().await;
        if let Some(log) = log {
            // Set before the first clone so the router's handle shares it; setup statements are cleared below.
            t.db.set_metric_callback(move |info| log.lock().unwrap().push(info.statement.sql.clone()));
        }
        let db = t.db.clone();
        Migrator::up(&db, None).await.unwrap();
        auth::create_admin_user(&db, "admin", PASSWORD).await.unwrap();
        let media = tempfile::tempdir().unwrap();
        let settings =
            blog::settings::BlogSettings { media_dir: media.path().to_owned(), ..Default::default() };
        let mailer = MemoryMailer::new();
        let from = Mailbox::new("noreply@example.com").unwrap();
        let reset_mail = PasswordResetMail::new(Arc::new(mailer.clone()), from, PUBLIC_URL).unwrap();
        let router = blog::router(db.clone(), config, &settings, Some(reset_mail));
        Self { router, db, t, media, mailer }
    }

    pub async fn send(
        &self,
        method: Method,
        uri: &str,
        body: Option<Value>,
        session: Option<&Session>,
        extra: &[(&str, &str)],
    ) -> Resp {
        let mut b = Request::builder().method(method).uri(uri).header(header::HOST, "localhost:8000");
        if body.is_some() {
            b = b.header(header::CONTENT_TYPE, "application/json");
        }
        if let Some(s) = session {
            b = b.header(header::COOKIE, &s.cookie).header("x-csrf-token", &s.csrf);
        }
        for (k, v) in extra {
            b = b.header(*k, *v);
        }
        let mut req = b.body(Body::from(body.map(|v| v.to_string()).unwrap_or_default())).unwrap();
        let ip = extra.iter().find(|(k, _)| *k == "x-test-ip").map_or("127.0.0.1:5555", |(_, v)| v);
        req.extensions_mut().insert(ConnectInfo(ip.parse::<SocketAddr>().unwrap()));
        let res = self.router.clone().oneshot(req).await.unwrap();
        let (parts, body) = res.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes();
        let body =
            serde_json::from_slice(&bytes).unwrap_or(Value::String(String::from_utf8_lossy(&bytes).into()));
        Resp { status: parts.status, headers: parts.headers, body }
    }

    /// Authenticated by cookie only: no CSRF header at all.
    pub async fn send_cookie_only(
        &self,
        method: Method,
        uri: &str,
        body: Option<Value>,
        cookie: &str,
        extra: &[(&str, &str)],
    ) -> Resp {
        let mut all = vec![("cookie", cookie)];
        all.extend_from_slice(extra);
        self.send(method, uri, body, None, &all).await
    }

    pub async fn send_raw(&self, method: Method, uri: &str, body: &str, content_type: &str) -> Resp {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "localhost:8000")
            .header(header::CONTENT_TYPE, content_type)
            .body(Body::from(body.to_owned()))
            .unwrap();
        req.extensions_mut().insert(ConnectInfo("127.0.0.1:5555".parse::<SocketAddr>().unwrap()));
        let res = self.router.clone().oneshot(req).await.unwrap();
        let (parts, body) = res.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes();
        let body =
            serde_json::from_slice(&bytes).unwrap_or(Value::String(String::from_utf8_lossy(&bytes).into()));
        Resp { status: parts.status, headers: parts.headers, body }
    }

    /// Authenticated JSON-ish request with an arbitrary raw body (for malformed/oversized payloads).
    pub async fn raw_send(&self, method: Method, uri: &str, s: &Session, body: &str) -> Resp {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "localhost:8000")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::COOKIE, &s.cookie)
            .header("x-csrf-token", &s.csrf)
            .body(Body::from(body.to_owned()))
            .unwrap();
        req.extensions_mut().insert(ConnectInfo("127.0.0.1:5555".parse::<SocketAddr>().unwrap()));
        let res = self.router.clone().oneshot(req).await.unwrap();
        let (parts, body) = res.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes();
        let body =
            serde_json::from_slice(&bytes).unwrap_or(Value::String(String::from_utf8_lossy(&bytes).into()));
        Resp { status: parts.status, headers: parts.headers, body }
    }

    /// Current quoted ETag of a record (via GET).
    pub async fn etag(&self, uri: &str, s: &Session) -> String {
        let r = self.get(uri, Some(s)).await;
        assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
        r.headers.get(header::ETAG).expect("ETag header").to_str().unwrap().to_owned()
    }

    /// Write with a fresh `If-Match` taken from the record's current state.
    pub async fn write_fresh(&self, method: Method, uri: &str, body: Option<Value>, s: &Session) -> Resp {
        let tag = self.etag(uri, s).await;
        self.send(method, uri, body, Some(s), &[("if-match", &tag)]).await
    }

    /// `PUT` to `uri` with the current `ETag` of another resource, `versioned` (a password uses its account's).
    pub async fn write_fresh_from(&self, versioned: &str, uri: &str, body: Value, s: &Session) -> Resp {
        let tag = self.etag(versioned, s).await;
        self.send(Method::PUT, uri, Some(body), Some(s), &[("if-match", &tag)]).await
    }

    pub async fn get(&self, uri: &str, s: Option<&Session>) -> Resp {
        self.send(Method::GET, uri, None, s, &[]).await
    }

    pub async fn post(&self, uri: &str, body: Value, s: Option<&Session>) -> Resp {
        self.send(Method::POST, uri, Some(body), s, &[]).await
    }

    pub async fn login_as(&self, user: &str, password: &str, ip: &str) -> Resp {
        self.send(
            Method::POST,
            "/admin/api/login",
            Some(json!({"username": user, "password": password})),
            None,
            &[("x-test-ip", ip)],
        )
        .await
    }

    /// Create a restricted staff account (no permissions yet) and sign in as it. Staff is
    /// what lets an account reach `/admin/` at all (ADR-0021); the grants decide what it sees.
    pub async fn restricted_session(&self, username: &str) -> Session {
        auth::create_user(&self.db, username, PASSWORD, false, true).await.unwrap();
        self.session_for(username).await
    }

    /// Create a non-staff account and sign in as it: the session is valid, but every
    /// `/admin/` route is a 403 (ADR-0021). REST policies are unaffected.
    pub async fn nonstaff_session(&self, username: &str) -> Session {
        auth::create_user(&self.db, username, PASSWORD, false, false).await.unwrap();
        self.session_for(username).await
    }

    /// The database id of a user (row policies and `owner_id` filter on it).
    pub async fn user_id(&self, username: &str) -> i32 {
        use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
        auth::user::Entity::find()
            .filter(auth::user::Column::Username.eq(username))
            .one(&self.db)
            .await
            .unwrap()
            .map(|u| u.id)
            .unwrap_or_else(|| panic!("no user {username:?}"))
    }

    pub async fn session_for(&self, username: &str) -> Session {
        let r = self.login_as(username, PASSWORD, "127.0.0.1:5556").await;
        assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
        let cookie = r.headers.get(header::SET_COOKIE).unwrap().to_str().unwrap();
        Session {
            cookie: cookie.split(';').next().unwrap().to_owned(),
            csrf: r.body["csrf_token"].as_str().unwrap().to_owned(),
        }
    }

    pub async fn login(&self) -> Session {
        let r = self.login_as("admin", PASSWORD, "127.0.0.1:5555").await;
        assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
        let cookie = r.headers.get(header::SET_COOKIE).unwrap().to_str().unwrap();
        Session {
            cookie: cookie.split(';').next().unwrap().to_owned(),
            csrf: r.body["csrf_token"].as_str().unwrap().to_owned(),
        }
    }
}

/// The public HTML pages (`tests/pages.rs`, `tests/security.rs`).
impl TestApp {
    /// `POST` a urlencoded form as a browser on this site does. `extra` headers are added; a `content-type` or
    /// `origin` among them replaces the default.
    pub async fn post_form(
        &self,
        uri: &str,
        body: impl Into<Body>,
        cookie: Option<&str>,
        extra: &[(&str, &str)],
    ) -> Resp {
        let mut b = Request::builder().method(Method::POST).uri(uri).header(header::HOST, "localhost:8000");
        for (k, v) in
            [("content-type", "application/x-www-form-urlencoded"), ("origin", "http://localhost:8000")]
        {
            if !extra.iter().any(|(e, _)| *e == k) {
                b = b.header(k, v);
            }
        }
        for (k, v) in cookie.map(|c| ("cookie", c)).iter().chain(extra) {
            b = b.header(*k, *v);
        }
        let mut req = b.body(body.into()).unwrap();
        let ip = extra.iter().find(|(k, _)| *k == "x-test-ip").map_or("127.0.0.1:5555", |(_, v)| v);
        req.extensions_mut().insert(ConnectInfo(ip.parse::<SocketAddr>().unwrap()));
        let (parts, body) = self.router.clone().oneshot(req).await.unwrap().into_parts();
        let bytes = body.collect().await.unwrap().to_bytes();
        let body = Value::String(String::from_utf8_lossy(&bytes).into());
        Resp { status: parts.status, headers: parts.headers, body }
    }

    /// Insert a post directly; returns its id.
    pub async fn add_post(&self, title: &str, content: &str, published: bool) -> i32 {
        use sea_orm::{ActiveModelTrait, ActiveValue::Set};
        let post = blog::post::ActiveModel {
            title: Set(title.to_owned()),
            content: Set(content.to_owned()),
            published: Set(published),
            ..Default::default()
        };
        post.insert(&self.db).await.unwrap().id
    }
}

impl Resp {
    /// The body of an HTML page.
    pub fn html(&self) -> &str {
        self.body.as_str().expect("not a JSON body")
    }
}

pub mod related {
    use caravel_orm::AdminModel;
    use sea_orm::entity::prelude::*;

    pub mod author {
        use super::*;

        #[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
        #[sea_orm(table_name = "test_authors")]
        #[admin(name = "Author", slug = "authors", nested = "books")]
        pub struct Model {
            #[sea_orm(primary_key)]
            pub id: i32,
            #[admin(max_length = 50, searchable)]
            pub name: String,
        }
        #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
        pub enum Relation {
            #[sea_orm(has_many = "super::book::Entity")]
            Books,
        }
        impl Related<super::book::Entity> for Entity {
            fn to() -> RelationDef {
                Relation::Books.def()
            }
        }
        impl ActiveModelBehavior for ActiveModel {}
    }

    pub mod book {
        use super::*;

        #[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
        #[sea_orm(table_name = "test_books")]
        #[admin(name = "Book", slug = "books")]
        pub struct Model {
            #[sea_orm(primary_key)]
            pub id: i32,
            #[admin(max_length = 70)]
            pub title: String,
            #[admin(fk = "authors", fk_table = "test_authors")]
            pub author_id: i32,
        }
        #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
        pub enum Relation {
            #[sea_orm(
                belongs_to = "super::author::Entity",
                from = "Column::AuthorId",
                to = "super::author::Column::Id"
            )]
            Author,
        }
        impl Related<super::author::Entity> for Entity {
            fn to() -> RelationDef {
                Relation::Author.def()
            }
        }
        impl ActiveModelBehavior for ActiveModel {}
    }

    pub async fn app() -> super::TestApp {
        use caravel_orm::{SeaAdapter, sea_orm::ConnectionTrait};
        let mut app = super::TestApp::new().await;
        let pk = if app.t.is_postgres() { "SERIAL PRIMARY KEY" } else { "INTEGER PRIMARY KEY AUTOINCREMENT" };
        app.db
            .execute_unprepared(&format!("CREATE TABLE test_authors (id {pk}, name VARCHAR(50) NOT NULL)"))
            .await
            .unwrap();
        app.db.execute_unprepared(&format!("CREATE TABLE test_books (id {pk}, title VARCHAR(70) NOT NULL, author_id INTEGER NOT NULL REFERENCES test_authors(id) ON DELETE RESTRICT)")).await.unwrap();
        app.router = caravel_admin::AdminSite::new(app.db.clone(), caravel_admin::AdminConfig::default())
            .register(SeaAdapter::<author::Model>::new(app.db.clone()))
            .unwrap()
            .register(SeaAdapter::<book::Model>::new(app.db.clone()))
            .unwrap()
            .router();
        app
    }
}
