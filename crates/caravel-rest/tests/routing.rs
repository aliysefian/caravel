//! RestRouter: route conflicts, prefixes/versions, nesting, trailing slashes, fallbacks, generic views,
//! custom actions and function-based views.

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::http::{Method, StatusCode, header};
use caravel_http::{RateLimiter, RedisRateLimiter};
use caravel_orm::sea_orm::{
    ActiveValue::Set, ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
};
use caravel_rest::ModelResource;
use caravel_rest::actions::{ActionCall, ActionRoute, ActionSpec, Input, NoInput, Reply};
use caravel_rest::views::{ListApiView, RetrieveApiView};
use caravel_rest::{
    BuildError, Caller, DocsConfig, Grant, RestConfig, RestError, RestRouter, RouteLimit, TrailingSlash,
    ViewSet,
};
use common::{App, AuditLog, HeaderAuth, NoteResource, note};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use utoipa_axum::routes;

#[utoipa::path(get, path = "/ping", operation_id = "ping_a", responses((status = 200, body = String)))]
async fn ping_a() -> &'static str {
    "a"
}

#[utoipa::path(get, path = "/ping", operation_id = "ping_b", responses((status = 200, body = String)))]
async fn ping_b() -> &'static str {
    "b"
}

#[utoipa::path(get, path = "/thing/{id}", operation_id = "thing_by_id", responses((status = 200, body = String)))]
async fn thing_by_id() -> &'static str {
    "id"
}

#[utoipa::path(get, path = "/thing/{pk}", operation_id = "thing_by_pk", responses((status = 200, body = String)))]
async fn thing_by_pk() -> &'static str {
    "pk"
}

mod one {
    #[utoipa::path(get, path = "/one", responses((status = 200, body = String)))]
    pub async fn index() -> &'static str {
        "1"
    }
}

mod two {
    #[utoipa::path(get, path = "/two", responses((status = 200, body = String)))]
    pub async fn index() -> &'static str {
        "2"
    }
}

#[utoipa::path(get, path = "/whoami", operation_id = "whoami", responses((status = 200, body = String)),
    security(("sessionCookie" = [])))]
async fn whoami(caller: Caller) -> Result<String, RestError> {
    Ok(caller.require_authenticated()?.username.clone())
}

fn build(router: RestRouter, config: &RestConfig) -> Result<caravel_rest::RestApi, Vec<BuildError>> {
    router.build(config, Arc::new(HeaderAuth), Arc::new(AuditLog::default()))
}

fn errors(router: RestRouter) -> Vec<String> {
    match build(router, &RestConfig::default()) {
        Ok(_) => vec![],
        Err(e) => e.iter().map(|e| e.to_string()).collect(),
    }
}

#[tokio::test]
async fn route_conflicts_are_detected_at_build_time() {
    // Same method + path from two function views.
    let e = errors(RestRouter::new().routes(routes!(ping_a)).routes(routes!(ping_b)));
    assert!(e.iter().any(|m| m.contains("route conflict: GET /api/v1/ping")), "{e:?}");

    // Parameter names do not make routes distinct.
    let e = errors(RestRouter::new().routes(routes!(thing_by_id)).routes(routes!(thing_by_pk)));
    assert!(e.iter().any(|m| m.contains("route conflict")), "{e:?}");

    // Conflicts across nested routers are found after prefixing.
    let e = errors(
        RestRouter::new()
            .nest("/x", RestRouter::new().routes(routes!(ping_a)))
            .nest("/x", RestRouter::new().routes(routes!(ping_b))),
    );
    assert!(e.iter().any(|m| m.contains("/api/v1/x/ping")), "{e:?}");

    // The same resource registered twice.
    let t = common::database().await;
    let e = errors(
        RestRouter::new()
            .viewset(ViewSet::new(NoteResource, t.db.clone()))
            .viewset(ViewSet::new(NoteResource, t.db.clone())),
    );
    assert!(e.iter().any(|m| m.contains("route conflict")), "{e:?}");
    assert!(e.iter().any(|m| m.contains("operation id 'notes_list'")), "{e:?}");

    // utoipa's default operationId is the function name: two `index` handlers collide, and that is reported.
    let e = errors(RestRouter::new().routes(routes!(one::index)).routes(routes!(two::index)));
    assert!(e.iter().any(|m| m.contains("operation id 'index'")), "{e:?}");

    // Different methods on one path, and different paths, are fine.
    assert!(errors(RestRouter::new().routes(routes!(ping_a)).routes(routes!(whoami))).is_empty());
    assert!(
        errors(
            RestRouter::new()
                .viewset(ViewSet::new(NoteResource, t.db.clone()))
                .nest("/other", RestRouter::new().routes(routes!(ping_a)))
        )
        .is_empty()
    );
}

#[tokio::test]
async fn invalid_configuration_is_rejected() {
    for prefix in ["", "/", "api", "/api/"] {
        let r = build(
            RestRouter::new().routes(routes!(ping_a)),
            &RestConfig { prefix: prefix.into(), ..Default::default() },
        );
        assert!(r.is_err(), "{prefix:?}");
    }
    let r = build(
        RestRouter::new().routes(routes!(ping_a)),
        &RestConfig { version: Some("v 1".into()), ..Default::default() },
    );
    assert!(r.is_err());
    let r = build(
        RestRouter::new().nest("blog", RestRouter::new().routes(routes!(ping_a))),
        &RestConfig::default(),
    );
    assert!(r.is_err(), "nest prefix needs a leading slash");
}

#[tokio::test]
async fn cors_is_opt_in_and_only_allows_configured_origins() {
    let app = App::with(RestConfig { docs: DocsConfig::disabled(), ..Default::default() }, |r, db| {
        r.viewset(ViewSet::new(NoteResource, db))
    })
    .await;
    let preflight = app
        .send(
            Method::OPTIONS,
            "/api/v1/notes",
            None,
            None,
            &[("origin", "https://app.example"), ("access-control-request-method", "GET")],
        )
        .await;
    assert!(preflight.headers.get("access-control-allow-origin").is_none());

    let app = App::with(
        RestConfig {
            cors_origins: vec!["https://app.example".into()],
            docs: DocsConfig::disabled(),
            ..Default::default()
        },
        |r, db| r.viewset(ViewSet::new(NoteResource, db)),
    )
    .await;
    let allowed = app
        .send(
            Method::OPTIONS,
            "/api/v1/notes",
            None,
            None,
            &[
                ("origin", "https://app.example"),
                ("access-control-request-method", "GET"),
                ("access-control-request-headers", "x-csrf-token"),
            ],
        )
        .await;
    assert!(allowed.status.is_success(), "{} {:?}", allowed.status, allowed.body);
    assert_eq!(allowed.headers["access-control-allow-origin"], "https://app.example");
    assert_eq!(allowed.headers["access-control-allow-credentials"], "true");
    let denied = app
        .send(
            Method::OPTIONS,
            "/api/v1/notes",
            None,
            None,
            &[("origin", "https://evil.example"), ("access-control-request-method", "GET")],
        )
        .await;
    assert!(denied.headers.get("access-control-allow-origin").is_none());
    let actual = app
        .send(Method::GET, "/api/v1/notes", Some("root"), None, &[("origin", "https://app.example")])
        .await;
    assert_eq!(actual.headers["access-control-allow-origin"], "https://app.example");

    for bad in ["*", "https://app.example/", "https://user@app.example", "http://app.example?q=1"] {
        let errors = build(
            RestRouter::new().routes(routes!(ping_a)),
            &RestConfig { cors_origins: vec![bad.into()], ..Default::default() },
        )
        .err()
        .unwrap();
        assert!(errors.iter().any(|e| e.to_string().contains("invalid CORS origin")), "{bad}");
    }
}

#[tokio::test]
async fn rate_limits_only_the_registered_method_and_route() {
    let limited = RouteLimit {
        method: Method::GET,
        path: "/notes".into(),
        limiter: Arc::new(RateLimiter::new(1, Duration::from_secs(60))),
    };
    let app = App::with(
        RestConfig { docs: DocsConfig::disabled(), rate_limits: vec![limited], ..Default::default() },
        |r, db| r.viewset(ViewSet::new(NoteResource, db)),
    )
    .await;
    assert_eq!(app.get("/api/v1/notes", Some("root")).await.status, StatusCode::OK);
    let denied = app.get("/api/v1/notes", Some("root")).await;
    assert_eq!(denied.status, StatusCode::TOO_MANY_REQUESTS, "{:?}", denied.body);
    let retry: u64 = denied.headers[header::RETRY_AFTER].to_str().unwrap().parse().unwrap();
    assert!((1..=60).contains(&retry));
    assert_eq!(denied.body["status"], 429);
    assert_eq!(app.get("/api/v1/notes/999", Some("root")).await.status, StatusCode::NOT_FOUND);

    let errors = build(
        RestRouter::new().routes(routes!(ping_a)),
        &RestConfig {
            rate_limits: vec![RouteLimit {
                method: Method::POST,
                path: "/ping".into(),
                limiter: Arc::new(RateLimiter::new(1, Duration::from_secs(60))),
            }],
            ..Default::default()
        },
    )
    .err()
    .unwrap();
    assert!(errors.iter().any(|e| e.to_string().contains("unknown route")));
}

#[tokio::test]
async fn redis_route_limit_is_shared_between_routers() {
    let Ok(url) = std::env::var("CARAVEL_TEST_REDIS_URL") else {
        eprintln!("SKIPPED redis_route_limit_is_shared_between_routers: CARAVEL_TEST_REDIS_URL not set");
        return;
    };
    let prefix = format!(
        "rest:limit:test:{}:{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    );
    let config = || RestConfig {
        docs: DocsConfig::disabled(),
        rate_limits: vec![RouteLimit {
            method: Method::GET,
            path: "/notes".into(),
            limiter: Arc::new(RedisRateLimiter::new(&url, &prefix, 1, Duration::from_secs(60)).unwrap()),
        }],
        ..Default::default()
    };
    let first = App::with(config(), |r, db| r.viewset(ViewSet::new(NoteResource, db))).await;
    let second = App::with(config(), |r, db| r.viewset(ViewSet::new(NoteResource, db))).await;
    assert_eq!(first.get("/api/v1/notes", Some("root")).await.status, StatusCode::OK);
    let denied = second.get("/api/v1/notes", Some("root")).await;
    assert_eq!(denied.status, StatusCode::TOO_MANY_REQUESTS, "{:?}", denied.body);
    assert!(denied.headers.get(header::RETRY_AFTER).is_some());
}

#[tokio::test]
async fn prefix_version_and_nesting() {
    let t = common::database().await;
    let config = RestConfig {
        prefix: "/rest".into(),
        version: Some("v2".into()),
        api_version: "2.1.0".into(),
        docs: DocsConfig::disabled(),
        ..Default::default()
    };
    let api = build(
        RestRouter::new().routes(routes!(ping_a)).nest("/inner", RestRouter::new().routes(routes!(whoami))),
        &config,
    )
    .unwrap();
    assert_eq!(api.openapi.info.version, "2.1.0");
    let doc = serde_json::to_value(&*api.openapi).unwrap();
    let paths: Vec<_> = doc["paths"].as_object().unwrap().keys().cloned().collect();
    assert_eq!(paths, vec!["/rest/v2/inner/whoami", "/rest/v2/ping"]);
    let app = App::from_api(api, t, AuditLog::default());
    assert_eq!(app.get("/rest/v2/ping", None).await.body, "a");
    assert_eq!(app.get("/rest/v2/inner/whoami", Some("alice")).await.body, "alice");
    // The old location, the unversioned location and the wrong version are all 404 problems.
    for uri in ["/api/v1/ping", "/rest/ping", "/rest/v1/ping", "/rest/v2", "/rest/v2/"] {
        let r = app.get(uri, None).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{uri}");
    }
}

#[tokio::test]
async fn trailing_slash_modes() {
    for (mode, canonical, other) in [
        (TrailingSlash::Never, "/api/v1/notes", "/api/v1/notes/"),
        (TrailingSlash::Always, "/api/v1/notes/", "/api/v1/notes"),
    ] {
        let t = common::database().await;
        let config = RestConfig { trailing_slash: mode, docs: DocsConfig::disabled(), ..Default::default() };
        let api =
            build(RestRouter::new().viewset(ViewSet::new(NoteResource, t.db.clone())), &config).unwrap();
        let doc = serde_json::to_value(&*api.openapi).unwrap();
        assert!(doc["paths"][canonical].is_object(), "documented as {canonical}: {doc}");
        let paths: Vec<_> = doc["paths"].as_object().unwrap().keys().collect();
        assert!(paths.iter().all(|p| p.ends_with('/') == (mode == TrailingSlash::Always)), "{paths:?}");
        let app = App::from_api(api, t, AuditLog::default());
        app.seed("root", "one", false, 1).await;
        app.seed("root", "two", false, 2).await;
        assert_eq!(app.get(canonical, Some("root")).await.status, StatusCode::OK, "{canonical}");
        let list = app.get(&format!("{canonical}?page_size=1"), Some("root")).await;
        assert_eq!(list.body["next"], format!("{canonical}?page_size=1&page=2"));
        assert_eq!(app.get(other, Some("root")).await.status, StatusCode::NOT_FOUND, "{other}");
        let item = if mode == TrailingSlash::Always { "/api/v1/notes/999/" } else { "/api/v1/notes/999" };
        assert_eq!(
            app.get(item, Some("root")).await.status,
            StatusCode::NOT_FOUND,
            "valid route, no such row"
        );
    }
}

#[tokio::test]
async fn trailing_slash_location_header_matches_mode() {
    let config = RestConfig {
        trailing_slash: TrailingSlash::Always,
        docs: DocsConfig::disabled(),
        ..Default::default()
    };
    let app = App::with(config, |r, db| r.viewset(ViewSet::new(NoteResource, db))).await;
    let r = app.send(Method::POST, "/api/v1/notes/", Some("alice"), Some(json!({"title": "t"})), &[]).await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(r.headers[header::LOCATION], format!("notes/{}/", r.body["id"]));
}

#[tokio::test]
async fn problem_fallbacks_stay_inside_the_api_prefix() {
    let app = App::new().await;
    let r = app.get("/api/v1/nowhere", None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/problem+json");
    // A router merged next to the API must keep its own 404 behaviour.
    let r = app.get("/somewhere/else", None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_ne!(
        r.headers.get(header::CONTENT_TYPE).map(|v| v.to_str().unwrap()),
        Some("application/problem+json")
    );
}

#[tokio::test]
async fn generic_views_expose_only_their_operations() {
    let app = App::with(RestConfig { docs: DocsConfig::disabled(), ..Default::default() }, |r, db| {
        r.viewset(ListApiView::viewset(NoteResource, db.clone()))
            // A second, different view on the item route: no conflict because the operations differ.
            .viewset(RetrieveApiView::viewset(NoteResource, db))
    })
    .await;
    // (ids are 1-based on a fresh table)
    app.seed("alice", "t", false, 1).await;
    app.seed("alice", "u", false, 2).await;
    assert_eq!(app.get("/api/v1/notes", Some("alice")).await.status, StatusCode::OK);
    let first = app.get("/api/v1/notes?page_size=1", Some("alice")).await;
    assert_eq!(first.body["next"], "/api/v1/notes?page_size=1&page=2");
    assert_eq!(app.get("/api/v1/notes/1", Some("alice")).await.status, StatusCode::OK);
    for (m, uri) in [
        (Method::POST, "/api/v1/notes"),
        (Method::PUT, "/api/v1/notes/1"),
        (Method::PATCH, "/api/v1/notes/1"),
        (Method::DELETE, "/api/v1/notes/1"),
    ] {
        let r = app.send(m.clone(), uri, Some("alice"), Some(json!({})), &[]).await;
        assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED, "{m} {uri}");
    }
}

#[tokio::test]
async fn generic_views_registered_twice_for_one_operation_conflict() {
    let t = common::database().await;
    let e = errors(
        RestRouter::new()
            .viewset(ListApiView::viewset(NoteResource, t.db.clone()))
            .viewset(ListApiView::viewset(NoteResource, t.db.clone())),
    );
    assert!(e.iter().any(|m| m.contains("route conflict")), "{e:?}");
}

// ----- custom actions -----------------------------------------------------------

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Rename {
    title: String,
}

impl caravel_rest::Validate for Rename {
    fn validate(&self, e: &mut caravel_rest::ValidationErrors) {
        caravel_rest::validate::check::not_blank(e, "title", &self.title);
    }
}

#[derive(Serialize, ToSchema)]
struct Stats {
    mine: u64,
}

fn actions(db: DatabaseConnection) -> ViewSet<NoteResource> {
    ViewSet::new(NoteResource, db.clone())
        .action(ActionRoute::new(
            ActionSpec::detail("lock", Method::POST, Grant::Change).summary("Lock a note"),
            |call: ActionCall<NoteResource, NoInput>| async move {
                let saved = call.save(|_, a| a.locked = Set(true)).await?;
                Ok(Reply::new(call.handle.resource().to_response(&saved)))
            },
        ))
        .action(ActionRoute::new(
            ActionSpec::detail("rename", Method::POST, Grant::Change),
            |call: ActionCall<NoteResource, Input<Rename>>| async move {
                let title = call.input.0.title.clone();
                let saved = call.save(move |_, a| a.title = Set(title)).await?;
                Ok(Reply::new(call.handle.resource().to_response(&saved)))
            },
        ))
        .action(ActionRoute::new(
            ActionSpec::collection("stats", Method::GET, Grant::View),
            move |call: ActionCall<NoteResource, NoInput>| {
                let db = db.clone();
                async move {
                    let me = call.caller.require_authenticated()?.username.clone();
                    let n = note::Entity::find()
                        .filter(note::Column::Owner.eq(me))
                        .count(&db)
                        .await
                        .map_err(RestError::internal)?;
                    Ok(Reply::new(Stats { mine: n }))
                }
            },
        ))
}

#[tokio::test]
async fn custom_actions_share_the_crud_pipeline() {
    let app = App::with(RestConfig { docs: DocsConfig::disabled(), ..Default::default() }, |r, db| {
        r.viewset(actions(db))
    })
    .await;
    let id = app.seed("alice", "orig", false, 1).await;
    let other = app.seed("bob", "bobs", false, 1).await;
    let item = format!("/api/v1/notes/{id}");
    let tag = app.etag(&item, "alice").await;

    // authn / authz / scoping / csrf-free preconditions, all before the handler runs
    let r = app.send(Method::POST, &format!("{item}/lock"), None, None, &[("if-match", &tag)]).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let r = app
        .send(
            Method::POST,
            &format!("/api/v1/notes/{other}/lock"),
            Some("alice"),
            None,
            &[("if-match", &tag)],
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "out of scope");
    let r = app.send(Method::POST, &format!("{item}/lock"), Some("alice"), None, &[]).await;
    assert_eq!(r.status, StatusCode::PRECONDITION_REQUIRED);
    let r =
        app.send(Method::POST, &format!("{item}/lock"), Some("alice"), None, &[("if-match", "\"00\"")]).await;
    assert_eq!(r.status, StatusCode::PRECONDITION_FAILED);

    // body validation
    let r = app
        .send(
            Method::POST,
            &format!("{item}/rename"),
            Some("alice"),
            Some(json!({"title": " "})),
            &[("if-match", &tag)],
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let r = app
        .send(
            Method::POST,
            &format!("{item}/rename"),
            Some("alice"),
            Some(json!({"title": "n", "owner": "bob"})),
            &[("if-match", &tag)],
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "unknown field in an action body");
    let r = app
        .send(
            Method::POST,
            &format!("{item}/rename"),
            Some("alice"),
            Some(json!({"title": "renamed"})),
            &[("if-match", &tag)],
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!(r.body["title"], "renamed");

    // the change went through the same write path: conditional, audited
    let tag = app.etag(&item, "alice").await;
    let r = app.send(Method::POST, &format!("{item}/lock"), Some("alice"), None, &[("if-match", &tag)]).await;
    assert_eq!((r.status, r.body["locked"].as_bool()), (StatusCode::OK, Some(true)));
    let events: Vec<_> = app.audit.0.lock().unwrap().iter().map(|e| e.event.clone()).collect();
    assert_eq!(events, vec!["action:rename", "action:lock"]);
    // locked now: the object-level rule applies to actions too
    let tag = app.etag(&item, "alice").await;
    let r = app
        .send(
            Method::POST,
            &format!("{item}/rename"),
            Some("alice"),
            Some(json!({"title": "again"})),
            &[("if-match", &tag)],
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    // collection action, safe method, scoped to the caller
    let r = app.get("/api/v1/notes/stats", Some("alice")).await;
    assert_eq!((r.status, r.body["mine"].as_u64()), (StatusCode::OK, Some(1)));
    assert_eq!(app.get("/api/v1/notes/stats", None).await.status, StatusCode::UNAUTHORIZED);
    // wrong method on an action route
    let r = app.send(Method::GET, &format!("{item}/lock"), Some("alice"), None, &[]).await;
    assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn invalid_actions_are_rejected_at_build_time() {
    let t = common::database().await;
    let bad = |spec: ActionSpec| {
        let vs = ViewSet::new(NoteResource, t.db.clone())
            .action(ActionRoute::new(spec, |_: ActionCall<NoteResource, NoInput>| async {
                Ok(caravel_rest::NoContent)
            }));
        errors(RestRouter::new().viewset(vs))
    };
    assert!(!bad(ActionSpec::detail("x", Method::HEAD, Grant::View)).is_empty(), "unsupported method");
    assert!(!bad(ActionSpec::detail("a/b", Method::POST, Grant::Change)).is_empty(), "bad name");
    assert!(
        !bad(ActionSpec::detail("peek", Method::GET, Grant::Change)).is_empty(),
        "safe action needing a write grant"
    );
    assert!(
        bad(ActionSpec::detail("ok", Method::POST, Grant::Change).status(StatusCode::NO_CONTENT)).is_empty()
    );
}

#[tokio::test]
async fn function_based_views_get_the_same_authentication() {
    let app = App::with(RestConfig { docs: DocsConfig::disabled(), ..Default::default() }, |r, _| {
        r.routes(routes!(whoami))
    })
    .await;
    assert_eq!(app.get("/api/v1/whoami", Some("bob")).await.body, "bob");
    let r = app.get("/api/v1/whoami", None).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/problem+json");
    assert_eq!(app.get("/api/v1/whoami", Some("ghost")).await.status, StatusCode::UNAUTHORIZED);
}

#[utoipa::path(get, path = "/", operation_id = "api_root", responses((status = 200, body = String)))]
async fn api_root() -> &'static str {
    "root"
}

fn one_per_minute(path: &str) -> RouteLimit {
    RouteLimit {
        method: Method::GET,
        path: path.into(),
        limiter: Arc::new(RateLimiter::new(1, Duration::from_secs(60))),
    }
}

#[tokio::test]
async fn head_spends_the_get_budget() {
    let app = App::with(
        RestConfig {
            docs: DocsConfig::disabled(),
            rate_limits: vec![one_per_minute("/notes")],
            ..Default::default()
        },
        |r, db| r.viewset(ViewSet::new(NoteResource, db)),
    )
    .await;
    // HEAD runs the GET handler (same queries), so it must not be a way around the limit.
    let first = app.send(Method::HEAD, "/api/v1/notes", Some("root"), None, &[]).await;
    assert_eq!(first.status, StatusCode::OK);
    let head = app.send(Method::HEAD, "/api/v1/notes", Some("root"), None, &[]).await;
    assert_eq!(head.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(app.get("/api/v1/notes", Some("root")).await.status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn rate_limit_on_the_api_root_is_enforced() {
    let app = App::with(
        RestConfig {
            docs: DocsConfig::disabled(),
            rate_limits: vec![one_per_minute("/")],
            ..Default::default()
        },
        |r, _| r.routes(routes!(api_root)),
    )
    .await;
    assert_eq!(app.get("/api/v1", None).await.status, StatusCode::OK);
    assert_eq!(app.get("/api/v1", None).await.status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn options_lists_the_served_methods_without_authentication() {
    let app = App::with(RestConfig { docs: DocsConfig::disabled(), ..Default::default() }, |r, db| {
        r.viewset(ViewSet::new(NoteResource, db)).routes(routes!(api_root))
    })
    .await;
    for (uri, allow) in [
        ("/api/v1/notes", "GET, HEAD, POST, OPTIONS"),
        // The row does not exist: OPTIONS describes the route and must not reveal which ids do.
        ("/api/v1/notes/999", "GET, HEAD, PUT, PATCH, DELETE, OPTIONS"),
        ("/api/v1/notes/bulk", "PATCH, DELETE, OPTIONS"),
        ("/api/v1", "GET, HEAD, OPTIONS"),
    ] {
        for user in [None, Some("ghost"), Some("root")] {
            let r = app.send(Method::OPTIONS, uri, user, None, &[("accept", "text/html")]).await;
            assert_eq!(r.status, StatusCode::NO_CONTENT, "{uri} {user:?}");
            assert_eq!(r.headers[header::ALLOW], allow, "{uri}");
            assert_eq!(r.body, "", "{uri}");
            assert!(r.headers.contains_key(header::CONTENT_SECURITY_POLICY), "base layers apply");
        }
    }
    let r = app.send(Method::OPTIONS, "/api/v1/nowhere", None, None, &[]).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(r.headers.get(header::ALLOW).is_none());

    // 405 advertises the same list.
    let r = app.send(Method::DELETE, "/api/v1/notes", Some("root"), None, &[]).await;
    assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(r.headers[header::ALLOW], "GET, HEAD, POST, OPTIONS");
    assert_eq!(r.body["code"], "method-not-allowed");
}

#[tokio::test]
async fn plain_options_works_next_to_cors() {
    let app = App::with(
        RestConfig {
            cors_origins: vec!["https://app.example".into()],
            docs: DocsConfig::disabled(),
            ..Default::default()
        },
        |r, db| r.viewset(ViewSet::new(NoteResource, db)),
    )
    .await;
    let r = app.send(Method::OPTIONS, "/api/v1/notes", None, None, &[]).await;
    assert_eq!(
        (r.status, &r.headers[header::ALLOW]),
        (StatusCode::NO_CONTENT, &"GET, HEAD, POST, OPTIONS".parse().unwrap())
    );
    // A 406 is readable by an allowed origin, like every other error.
    let r = app
        .send(
            Method::GET,
            "/api/v1/notes",
            Some("root"),
            None,
            &[("origin", "https://app.example"), ("accept", "text/html")],
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_ACCEPTABLE);
    assert_eq!(r.headers["access-control-allow-origin"], "https://app.example");
}

#[tokio::test]
async fn head_answers_like_get_without_a_body() {
    let app = App::new().await;
    let id = app.seed("alice", "one", false, 1).await;
    let item = format!("/api/v1/notes/{id}");
    for uri in ["/api/v1/notes", &item] {
        let get = app.get(uri, Some("alice")).await;
        let head = app.send(Method::HEAD, uri, Some("alice"), None, &[]).await;
        assert_eq!((get.status, head.status), (StatusCode::OK, StatusCode::OK), "{uri}");
        assert_eq!(head.body, "", "{uri}");
        assert_eq!(get.headers.get(header::ETAG), head.headers.get(header::ETAG), "{uri}");
        assert_eq!(get.headers[header::CONTENT_TYPE], head.headers[header::CONTENT_TYPE], "{uri}");
    }
    // The same access rules as GET.
    assert_eq!(app.send(Method::HEAD, &item, None, None, &[]).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        app.send(Method::HEAD, &item, Some("bob"), None, &[]).await.status,
        app.get(&item, Some("bob")).await.status
    );
    assert_eq!(
        app.send(Method::HEAD, "/api/v1/notes/999", Some("alice"), None, &[]).await.status,
        StatusCode::NOT_FOUND
    );
    let etag = app.etag(&item, "alice").await;
    let r = app.send(Method::HEAD, &item, Some("alice"), None, &[("if-none-match", &etag)]).await;
    assert_eq!(r.status, StatusCode::NOT_MODIFIED);
}

#[tokio::test]
async fn unsupported_accept_is_406_before_anything_happens() {
    let app = App::with(RestConfig { docs: DocsConfig::disabled(), ..Default::default() }, |r, db| {
        r.viewset(ViewSet::new(NoteResource, db)).routes(routes!(ping_a))
    })
    .await;
    let id = app.seed("alice", "one", false, 1).await;
    let item = format!("/api/v1/notes/{id}");
    for accept in ["text/html", "application/xml", "application/json;q=0, */*", "garbage", "*/json"] {
        for method in [Method::GET, Method::HEAD] {
            let r = app.send(method, "/api/v1/notes", Some("alice"), None, &[("accept", accept)]).await;
            assert_eq!(r.status, StatusCode::NOT_ACCEPTABLE, "{accept}");
        }
        // The refused write is not performed and not audited.
        let body = Some(json!({"title": "x"}));
        let r = app.send(Method::POST, "/api/v1/notes", Some("alice"), body, &[("accept", accept)]).await;
        assert_eq!(r.status, StatusCode::NOT_ACCEPTABLE, "{accept}");
        assert_eq!(r.headers[header::CONTENT_TYPE], "application/problem+json");
        assert_eq!(r.body["code"], "not-acceptable");
        assert!(!r.body.to_string().contains(accept), "the header is not echoed");
    }
    assert_eq!(app.count().await, 1);
    assert!(app.audit.0.lock().unwrap().is_empty());

    for accept in ["*/*", "application/*", "text/html, */*;q=0.1", "application/json; charset=utf-8"] {
        let r = app.send(Method::GET, "/api/v1/notes", Some("alice"), None, &[("accept", accept)]).await;
        assert_eq!(r.status, StatusCode::OK, "{accept}");
    }
    // A function-based view is held to the media type it documents, not to JSON.
    let ping = |accept| app.send(Method::GET, "/api/v1/ping", None, None, accept);
    assert_eq!(ping(&[("accept", "text/plain")]).await.status, StatusCode::OK);
    assert_eq!(ping(&[("accept", "application/json")]).await.status, StatusCode::NOT_ACCEPTABLE);

    // DELETE answers 204: there is no representation to negotiate.
    let etag = app.etag(&item, "alice").await;
    let r = app
        .send(Method::DELETE, &item, Some("alice"), None, &[("accept", "text/html"), ("if-match", &etag)])
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
}
