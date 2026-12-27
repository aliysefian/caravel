//! The OpenAPI document and the embedded Swagger UI.

mod common;

use axum::http::{Method, StatusCode, header};
use caravel_rest::{DocsAccess, DocsConfig, RestConfig, ViewSet};
use common::{App, NoteResource};
use serde_json::{Value, json};

async fn documented_app(access: DocsAccess) -> App {
    let config = RestConfig { docs: DocsConfig { access, ..Default::default() }, ..Default::default() };
    App::with(config, |r, db| r.viewset(ViewSet::new(NoteResource, db))).await
}

fn operations(doc: &Value) -> Vec<(String, String, Value)> {
    let mut out = vec![];
    for (path, item) in doc["paths"].as_object().unwrap() {
        for (method, op) in item.as_object().unwrap() {
            if ["get", "put", "post", "delete", "patch", "options", "head", "trace"]
                .contains(&method.as_str())
            {
                out.push((method.to_uppercase(), path.clone(), op.clone()));
            }
        }
    }
    out
}

fn resolve<'a>(doc: &'a Value, pointer: &str) -> Option<&'a Value> {
    doc.pointer(pointer.strip_prefix('#')?)
}

fn collect_refs(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => {
            for (k, v) in m {
                match (k.as_str(), v) {
                    ("$ref", Value::String(s)) => out.push(s.clone()),
                    _ => collect_refs(v, out),
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|v| collect_refs(v, out)),
        _ => {}
    }
}

#[tokio::test]
async fn document_is_valid_openapi_31() {
    let app = documented_app(DocsAccess::Public).await;
    let r = app.get("/openapi.json", None).await;
    assert_eq!(r.status, StatusCode::OK);
    let doc = r.body;

    // Typed parse by an independent OpenAPI 3.1 implementation.
    let parsed = oas3::from_json(doc.to_string()).expect("oas3 accepts the document");
    assert!(parsed.openapi.starts_with("3.1"), "{}", parsed.openapi);

    // Every $ref resolves.
    let mut refs = vec![];
    collect_refs(&doc, &mut refs);
    assert!(!refs.is_empty());
    for r in &refs {
        assert!(resolve(&doc, r).is_some(), "dangling $ref {r}");
    }

    let ops = operations(&doc);
    // Unique, non-empty operation ids.
    let mut ids: Vec<_> =
        ops.iter().map(|(_, _, op)| op["operationId"].as_str().expect("operationId").to_owned()).collect();
    let n = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), n, "operation ids are unique");

    for (path, item) in doc["paths"].as_object().unwrap() {
        let text = item["description"].as_str().unwrap_or_default();
        assert!(text.contains("`OPTIONS` answers 204 with `Allow: "), "{path}: {text}");
        assert_eq!(text.contains("`HEAD`"), item.get("get").is_some(), "{path}: {text}");
    }

    for (method, path, op) in &ops {
        let at = format!("{method} {path}");
        // 406 is documented exactly where a success body is negotiated.
        let has_body = op["responses"]
            .as_object()
            .unwrap()
            .iter()
            .any(|(status, r)| status.starts_with('2') && r.get("content").is_some());
        assert_eq!(op["responses"].get("406").is_some(), has_body, "{at}: 406");
        assert!(op["responses"].as_object().is_some_and(|r| !r.is_empty()), "{at}: responses");
        assert!(op["tags"].as_array().is_some_and(|t| !t.is_empty()), "{at}: tags");
        assert!(op["summary"].as_str().is_some_and(|s| !s.is_empty()), "{at}: summary");
        // Every `{param}` in the path is declared as a required path parameter.
        for seg in path.split('/').filter(|s| s.starts_with('{')) {
            let name = seg.trim_matches(|c| c == '{' || c == '}');
            let declared = op["parameters"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["in"] == "path" && p["name"] == name && p["required"] == true);
            assert!(declared, "{at}: path parameter {name}");
        }
        // Every error response is a Problem; every referenced security scheme exists.
        for (status, resp) in op["responses"].as_object().unwrap() {
            if status.starts_with('4') || status.starts_with('5') {
                assert_eq!(
                    resp["content"]["application/problem+json"]["schema"]["$ref"],
                    "#/components/schemas/Problem",
                    "{at} {status}"
                );
            }
        }
        for req in op["security"].as_array().unwrap() {
            for scheme in req.as_object().unwrap().keys() {
                assert!(doc["components"]["securitySchemes"][scheme].is_object(), "{at}: scheme {scheme}");
            }
        }
        // Writes document the precondition and CSRF requirement; reads do not need CSRF.
        let unsafe_ = method != "GET";
        let needs_csrf = op["security"].as_array().unwrap().iter().any(|r| r.get("csrfToken").is_some());
        assert_eq!(unsafe_, needs_csrf, "{at}: csrfToken iff state-changing");
    }
}

#[tokio::test]
async fn document_describes_the_contract() {
    let app = documented_app(DocsAccess::Public).await;
    let doc = app.get("/openapi.json", None).await.body;
    assert_eq!(doc["info"]["version"], "1.0.0");
    assert_eq!(doc["info"]["title"], "Caravel REST API");
    assert_eq!(doc["components"]["securitySchemes"]["sessionCookie"]["in"], "cookie");
    assert_eq!(doc["components"]["securitySchemes"]["csrfToken"]["name"], "X-CSRF-Token");

    // Create / update / patch / response are separate schemas; the model's own type is not published.
    let schemas = doc["components"]["schemas"].as_object().unwrap();
    for name in ["NoteCreate", "NoteUpdate", "NotePatch", "NoteOut", "NoteOutPage", "Problem"] {
        assert!(schemas.contains_key(name), "{name} in {:?}", schemas.keys().collect::<Vec<_>>());
    }
    assert!(!schemas.contains_key("Model") && !schemas.contains_key("Note"));
    let problem: Vec<_> = schemas["Problem"]["properties"].as_object().unwrap().keys().cloned().collect();
    for field in ["type", "title", "status", "detail", "code", "errors"] {
        assert!(problem.contains(&field.to_owned()), "Problem.{field} in {problem:?}");
    }
    assert!(doc["info"].get("description").is_none(), "no empty description is emitted");

    // Read-only response fields are marked; request schemas expose only writable fields.
    assert_eq!(schemas["NoteOut"]["properties"]["id"]["readOnly"], true);
    assert_eq!(schemas["NoteOut"]["properties"]["owner"]["readOnly"], true);
    let create_props: Vec<_> =
        schemas["NoteCreate"]["properties"].as_object().unwrap().keys().cloned().collect();
    assert!(!create_props.iter().any(|p| p == "owner" || p == "id" || p == "locked"), "{create_props:?}");
    assert_eq!(schemas["NoteCreate"]["additionalProperties"], false);
    assert_eq!(schemas["NoteCreate"]["properties"]["title"]["maxLength"], 100);
    assert_eq!(schemas["NoteCreate"]["required"], json!(["title"]));

    // List: pagination, filters, ordering and search are documented query parameters.
    let list = &doc["paths"]["/api/v1/notes"]["get"];
    let params: Vec<_> = list["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap().to_owned())
        .collect();
    for p in [
        "page",
        "page_size",
        "ordering",
        "search",
        "locked",
        "rank",
        "rank__gt",
        "rank__lte",
        "title__contains",
        "owner",
        "score",
    ] {
        assert!(params.contains(&p.to_owned()), "{p} in {params:?}");
    }
    assert!(!params.contains(&"body".to_owned()), "non-filterable fields are not documented as filters");
    let page = &list["responses"]["200"]["content"]["application/json"]["schema"];
    assert_eq!(page["$ref"], "#/components/schemas/NoteOutPage");
    assert_eq!(
        schemas["NoteOutPage"]["properties"]["results"]["items"]["$ref"],
        "#/components/schemas/NoteOut"
    );
    assert_eq!(schemas["NoteOutPage"]["properties"]["page_size"]["maximum"], 100);
    assert_eq!(schemas["NoteOutPage"]["properties"]["next"]["type"], json!(["string", "null"]));
    assert_eq!(schemas["NoteOutPage"]["properties"]["previous"]["type"], json!(["string", "null"]));
    assert_eq!(schemas["NoteOutPage"]["properties"]["next_page"]["type"], json!(["integer", "null"]));

    // Writes: If-Match is a required header, bodies reference the right DTO, statuses are accurate.
    let put = &doc["paths"]["/api/v1/notes/{id}"]["put"];
    assert_eq!(
        put["requestBody"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/NoteUpdate"
    );
    let if_match = put["parameters"].as_array().unwrap().iter().find(|p| p["name"] == "If-Match").unwrap();
    assert_eq!((if_match["in"].as_str(), if_match["required"].as_bool()), (Some("header"), Some(true)));
    for s in ["401", "403", "404", "412", "422", "428"] {
        assert!(put["responses"].get(s).is_some(), "PUT documents {s}");
    }
    assert!(doc["paths"]["/api/v1/notes"]["post"]["responses"].get("201").is_some());
    assert!(doc["paths"]["/api/v1/notes/{id}"]["delete"]["responses"].get("204").is_some());
    assert_eq!(doc["paths"]["/api/v1/notes"]["post"]["operationId"], "notes_create");
    let bulk_update = &doc["paths"]["/api/v1/notes/bulk"]["patch"];
    assert_eq!(bulk_update["operationId"], "notes_bulk_update");
    assert_eq!(
        bulk_update["requestBody"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/NoteOutBulkUpdate"
    );
    assert_eq!(schemas["NoteOutBulkUpdate"]["properties"]["items"]["maxItems"], 100);
    assert_eq!(
        schemas["NoteOutBulkUpdate"]["properties"]["changes"]["$ref"],
        "#/components/schemas/NotePatch"
    );
    assert_eq!(doc["paths"]["/api/v1/notes/bulk"]["delete"]["operationId"], "notes_bulk_delete");
}

#[tokio::test]
async fn every_documented_operation_is_served() {
    // Route-to-OpenAPI consistency: for every operation in the document, the live router has that route
    // (not the 404/405 fallback). Seeded row + superuser so detail and write routes reach their handler.
    let t = common::database().await;
    let audit = common::AuditLog::default();
    let api = caravel_rest::RestRouter::new()
        .viewset(ViewSet::new(NoteResource, t.db.clone()))
        .build(
            &RestConfig::default(),
            std::sync::Arc::new(common::HeaderAuth),
            std::sync::Arc::new(audit.clone()),
        )
        .unwrap();
    let doc: Value = serde_json::from_str(&api.openapi_json()).unwrap();
    let app = App::from_api(api, t, audit);
    let id = app.seed("root", "t", false, 1).await;
    let ops = operations(&doc);
    assert_eq!(ops.len(), 8);
    for (method, path, _) in ops {
        let uri = path.replace("{id}", &id.to_string());
        let m: Method = method.parse().unwrap();
        let r = app.send(m, &uri, Some("root"), Some(json!({})), &[]).await;
        assert_ne!(r.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path} is documented but not routed");
        let from_fallback = r.status == StatusCode::NOT_FOUND;
        assert!(!from_fallback, "{method} {path} is documented but not routed: {:?}", r.body);
    }
    // And the reverse for the verbs that are NOT documented on these paths.
    for (m, uri) in [
        (Method::PUT, "/api/v1/notes"),
        (Method::PATCH, "/api/v1/notes"),
        (Method::DELETE, "/api/v1/notes"),
        (Method::POST, "/api/v1/notes/1"),
    ] {
        let r = app.send(m.clone(), uri, Some("root"), Some(json!({})), &[]).await;
        assert_eq!(
            r.status,
            StatusCode::METHOD_NOT_ALLOWED,
            "{m} {uri} is not documented, so it must not be routed"
        );
    }
}

#[tokio::test]
async fn documented_security_matches_enforced_policy() {
    // A resource that is public for reads: the document must say anonymous access is possible.
    struct PublicRead;
    #[caravel_rest::async_trait]
    impl caravel_rest::ModelResource for PublicRead {
        type Model = common::note::Model;
        type Active = common::note::ActiveModel;
        type Pk = i32;
        type Create = common::NoteCreate;
        type Update = common::NoteUpdate;
        type Patch = common::NotePatch;
        type Response = common::NoteOut;
        fn to_response(&self, m: &Self::Model) -> common::NoteOut {
            NoteResource.to_response(m)
        }
        fn create(&self, d: common::NoteCreate) -> Self::Active {
            NoteResource.create(d)
        }
        fn update(&self, a: &mut Self::Active, d: common::NoteUpdate) {
            NoteResource.update(a, d)
        }
        fn patch(&self, a: &mut Self::Active, d: common::NotePatch) {
            NoteResource.patch(a, d)
        }
        fn permission(&self, _: caravel_rest::Operation) -> &dyn caravel_rest::Permission {
            &caravel_rest::permission::IsAdminOrReadOnly
        }
    }
    let app = App::with(
        RestConfig {
            docs: DocsConfig { access: DocsAccess::Public, ..Default::default() },
            ..Default::default()
        },
        |r, db| r.viewset(ViewSet::new(PublicRead, db)),
    )
    .await;
    let doc = app.get("/openapi.json", None).await.body;
    let get = &doc["paths"]["/api/v1/notes"]["get"]["security"];
    assert!(
        get.as_array().unwrap().iter().any(|r| r.as_object().unwrap().is_empty()),
        "anonymous allowed on list: {get}"
    );
    let post = &doc["paths"]["/api/v1/notes"]["post"]["security"];
    assert!(
        post.as_array().unwrap().iter().all(|r| !r.as_object().unwrap().is_empty()),
        "anonymous not allowed on create: {post}"
    );
    // …and enforcement agrees.
    assert_eq!(app.get("/api/v1/notes", None).await.status, StatusCode::OK);
    assert_eq!(
        app.send(Method::POST, "/api/v1/notes", None, Some(json!({"title": "x"})), &[]).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        app.send(Method::POST, "/api/v1/notes", Some("alice"), Some(json!({"title": "x"})), &[]).await.status,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn docs_access_policies() {
    for (access, anon, user, root) in [
        (DocsAccess::Public, StatusCode::OK, StatusCode::OK, StatusCode::OK),
        (DocsAccess::Authenticated, StatusCode::UNAUTHORIZED, StatusCode::OK, StatusCode::OK),
        (DocsAccess::Admin, StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN, StatusCode::OK),
    ] {
        let app = documented_app(access).await;
        assert_eq!(app.get("/openapi.json", None).await.status, anon, "{access:?} anonymous");
        assert_eq!(app.get("/openapi.json", Some("alice")).await.status, user, "{access:?} user");
        assert_eq!(app.get("/openapi.json", Some("root")).await.status, root, "{access:?} superuser");
    }
}

#[tokio::test]
async fn docs_can_be_disabled() {
    let app = App::with(RestConfig { docs: DocsConfig::disabled(), ..Default::default() }, |r, db| {
        r.viewset(ViewSet::new(NoteResource, db))
    })
    .await;
    for uri in ["/openapi.json", "/docs", "/docs/", "/docs/swagger-ui-bundle.js", "/docs/index.html"] {
        assert_eq!(app.get(uri, Some("root")).await.status, StatusCode::NOT_FOUND, "{uri}");
    }
    // The API itself is unaffected.
    assert_eq!(app.get("/api/v1/notes", Some("root")).await.status, StatusCode::OK);
}

#[tokio::test]
async fn docs_paths_are_configurable() {
    let config = RestConfig {
        docs: DocsConfig {
            ui_path: "/api-docs".into(),
            spec_path: "/schema/openapi.json".into(),
            access: DocsAccess::Public,
            ..Default::default()
        },
        ..Default::default()
    };
    let app = App::with(config, |r, db| r.viewset(ViewSet::new(NoteResource, db))).await;
    assert_eq!(app.get("/schema/openapi.json", None).await.status, StatusCode::OK);
    assert_eq!(app.get("/openapi.json", None).await.status, StatusCode::NOT_FOUND);
    let ui = app.get("/api-docs/", None).await;
    assert_eq!(ui.status, StatusCode::OK);
    // The UI is pointed at the configured document.
    let init = app.get("/api-docs/swagger-initializer.js", None).await;
    assert!(init.body.as_str().unwrap().contains("/schema/openapi.json"), "{:?}", init.body);
}

#[tokio::test]
async fn swagger_ui_is_embedded_and_needs_no_network() {
    let app = documented_app(DocsAccess::Public).await;
    let html = app.get("/docs/", None).await;
    assert_eq!(html.status, StatusCode::OK);
    assert!(html.headers[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/html"));
    let page = html.body.as_str().unwrap().to_owned();
    assert!(page.contains("swagger-ui"), "{page}");
    for cdn in ["unpkg.com", "cdn.jsdelivr", "cdnjs", "googleapis", "gstatic", "https://", "http://"] {
        assert!(!page.contains(cdn), "the page references an external resource: {cdn}");
    }
    // Every script and stylesheet the page references is served by us.
    let mut assets = vec![];
    for chunk in page.split(['"', '\'']) {
        if chunk.ends_with(".js") || chunk.ends_with(".css") {
            assets.push(chunk.to_owned());
        }
    }
    assert!(assets.len() >= 3, "{assets:?}");
    for a in assets {
        let uri =
            if a.starts_with('/') { a.clone() } else { format!("/docs/{}", a.trim_start_matches("./")) };
        let r = app.get(&uri, None).await;
        assert_eq!(r.status, StatusCode::OK, "{uri}");
        assert!(!r.body.as_str().unwrap_or("").is_empty() || r.body.is_object(), "{uri} is empty");
    }
    // The inline-style relaxation is confined to the docs subtree.
    let csp = html.headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap().to_owned();
    assert!(
        csp.contains("style-src 'self' 'unsafe-inline'")
            && csp.contains("default-src 'self'")
            && !csp.contains("script-src"),
        "scripts stay 'self'-only: {csp}"
    );
    let api = app.get("/api/v1/notes", Some("root")).await;
    let api_csp = api.headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
    assert!(!api_csp.contains("unsafe-inline"), "{api_csp}");
}

/// Same callers as [`common::HeaderAuth`], from an authenticator that says it takes bearer tokens.
struct BearerAuth;

#[caravel_rest::async_trait]
impl caravel_http::Authenticator for BearerAuth {
    async fn authenticate(
        &self,
        parts: &axum::http::request::Parts,
    ) -> Result<Option<caravel_http::Principal>, caravel_http::ApiError> {
        common::HeaderAuth.authenticate(parts).await
    }
    fn accepts_bearer(&self) -> bool {
        true
    }
}

#[utoipa::path(get, path = "/open", operation_id = "open", responses((status = 200, body = String)))]
async fn open() -> &'static str {
    "open"
}

#[utoipa::path(get, path = "/mine", operation_id = "mine", responses((status = 200, body = String)),
    security(("sessionCookie" = [])))]
async fn mine() -> &'static str {
    "mine"
}

#[tokio::test]
async fn bearer_scheme_is_documented_only_when_the_authenticator_accepts_it() {
    let t = common::database().await;
    let document = |auth: std::sync::Arc<dyn caravel_http::Authenticator>| {
        let api = caravel_rest::RestRouter::<()>::new()
            .viewset(ViewSet::new(NoteResource, t.db.clone()))
            .routes(utoipa_axum::routes!(open))
            .routes(utoipa_axum::routes!(mine))
            .build(&RestConfig::default(), auth, std::sync::Arc::new(common::AuditLog::default()))
            .unwrap();
        serde_json::from_str::<Value>(&api.openapi_json()).unwrap()
    };

    let without = document(std::sync::Arc::new(common::HeaderAuth));
    assert!(!without.to_string().contains("bearerToken"), "never advertise a scheme that is refused");

    let with = document(std::sync::Arc::new(BearerAuth));
    let scheme = &with["components"]["securitySchemes"]["bearerToken"];
    assert_eq!((scheme["type"].as_str(), scheme["scheme"].as_str()), (Some("http"), Some("bearer")));
    for (method, path, op) in operations(&with) {
        let at = format!("{method} {path}");
        let Some(security) = op["security"].as_array() else {
            assert_eq!(path, "/api/v1/open", "{at}: only the public view declares no security");
            continue;
        };
        // An alternative of its own (no CSRF token next to it), offered once, beside the session.
        assert_eq!(security.iter().filter(|r| **r == json!({ "bearerToken": [] })).count(), 1, "{at}");
        assert!(security.iter().any(|r| r.get("sessionCookie").is_some()), "{at}");
    }
    oas3::from_json(with.to_string()).expect("oas3 accepts the document");
}
