//! The OpenAPI document and Swagger UI.

mod common;

use std::collections::BTreeSet;

use axum::http::{Method, StatusCode, header};
use caravel_admin::permissions::{self, Action};
use common::{Session, TestApp};
use serde_json::{Value, json};

const SPEC: &str = "/admin/api/openapi.json";

async fn spec(app: &TestApp, s: &Session) -> Value {
    let r = app.get(SPEC, Some(s)).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    r.body
}

fn operations(spec: &Value) -> Vec<(String, String, Value)> {
    let mut out = vec![];
    for (path, item) in spec["paths"].as_object().unwrap() {
        for (method, op) in item.as_object().unwrap() {
            out.push((path.clone(), method.to_uppercase(), op.clone()));
        }
    }
    out
}

fn collect_refs(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(m) => {
            if let Some(Value::String(r)) = m.get("$ref") {
                out.insert(r.clone());
            }
            m.values().for_each(|c| collect_refs(c, out));
        }
        Value::Array(a) => a.iter().for_each(|c| collect_refs(c, out)),
        _ => {}
    }
}

#[tokio::test]
async fn the_document_requires_a_session() {
    let app = TestApp::new().await;
    assert_eq!(app.get(SPEC, None).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_document_is_valid_openapi_with_resolvable_references_and_unique_operation_ids() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let doc = spec(&app, &s).await;

    // Independent validation: parse with a typed OpenAPI 3.0 model.
    let parsed: openapiv3::OpenAPI = serde_json::from_value(doc.clone()).expect("valid OpenAPI 3.0 document");
    assert_eq!(parsed.openapi, "3.0.3");

    // Every $ref points at something that exists.
    let mut refs = BTreeSet::new();
    collect_refs(&doc, &mut refs);
    assert!(refs.len() > 10);
    for r in refs {
        let pointer = r.strip_prefix('#').unwrap_or_else(|| panic!("external ref {r}"));
        assert!(doc.pointer(pointer).is_some(), "dangling $ref {r}");
    }

    // operationIds are unique.
    let ops = operations(&doc);
    let ids: Vec<_> = ops.iter().map(|(_, _, o)| o["operationId"].as_str().unwrap().to_owned()).collect();
    assert_eq!(ids.len(), ids.iter().collect::<BTreeSet<_>>().len(), "duplicate operationId in {ids:?}");
    assert!(ids.contains(&"posts_create".to_owned()) && ids.contains(&"audit_list".to_owned()));
    assert_eq!(doc["paths"]["/models/posts/choices"]["get"]["parameters"][0]["name"], "ids");
}

#[tokio::test]
async fn schemas_are_derived_from_the_model_metadata() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let doc = spec(&app, &s).await;
    let schemas = &doc["components"]["schemas"];

    let post = &schemas["Post"];
    assert_eq!(post["properties"]["title"]["maxLength"], 200);
    assert_eq!(post["properties"]["id"]["readOnly"], true);
    assert_eq!(post["properties"]["published"]["type"], "boolean");

    let input = &schemas["PostInput"];
    let required: BTreeSet<_> =
        input["required"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert_eq!(required, BTreeSet::from(["title", "content", "published"]));
    assert!(input["properties"].get("id").is_none(), "the primary key is not writable");
    assert_eq!(
        input["additionalProperties"], false,
        "unknown fields are rejected by the server, so the schema says so"
    );
    assert!(schemas["PostPatch"].get("required").is_none(), "PATCH has no required fields");
    assert_eq!(schemas["PostBulkUpdate"]["properties"]["items"]["maxItems"], 100);
    assert_eq!(schemas["PostBulkUpdate"]["properties"]["changes"]["$ref"], "#/components/schemas/PostPatch");
    assert_eq!(doc["paths"]["/models/posts/records/bulk"]["patch"]["operationId"], "posts_bulk_update");
    assert_eq!(doc["paths"]["/models/posts/records/bulk"]["delete"]["operationId"], "posts_bulk_delete");
    // The set of a bulk operation on every match is named by the list's filters and search only.
    let names = |operation: &Value| -> Vec<String> {
        let params = operation["parameters"].as_array().unwrap();
        params.iter().map(|p| p["name"].as_str().or(p["$ref"].as_str()).unwrap().to_owned()).collect()
    };
    let matching = &doc["paths"]["/models/posts/records/bulk/matching"];
    assert_eq!(names(&matching["get"]), ["q", "filter.published"]);
    assert!(names(&matching["delete"]).contains(&"#/components/parameters/IfMatchSet".to_owned()));
    let audit = names(&doc["paths"]["/audit"]["get"]);
    assert_eq!(audit[2..], ["username", "model", "event", "from", "to"]);

    // List parameters reflect the allowlists.
    let list = &doc["paths"]["/models/posts/records"]["get"];
    let params: Vec<&str> =
        list["parameters"].as_array().unwrap().iter().filter_map(|p| p["name"].as_str()).collect();
    assert!(params.contains(&"filter.published") && params.contains(&"q") && params.contains(&"sort"));
    let sort_enum: BTreeSet<_> = list["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "sort")
        .unwrap()["schema"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(sort_enum.contains("-title") && sort_enum.contains("id"));
    assert!(!sort_enum.contains("content"), "text fields are not sortable");
    assert!(!params.contains(&"filter.title"), "title is not filterable");

    // Export shares the query allowlists but has no paging parameters, and
    // announces truncation with a response header.
    let export = &doc["paths"]["/models/posts/export"]["get"];
    let params: Vec<&str> =
        export["parameters"].as_array().unwrap().iter().filter_map(|p| p["name"].as_str()).collect();
    assert!(params.contains(&"sort") && params.contains(&"q") && params.contains(&"filter.published"));
    assert!(!params.contains(&"page") && !params.contains(&"per_page"), "export is not paginated");
    assert_eq!(export["parameters"][0]["$ref"], "#/components/parameters/ExportFormat");
    let formats: BTreeSet<_> = doc["components"]["parameters"]["ExportFormat"]["schema"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(formats, BTreeSet::from(["csv", "json"]));
    assert_eq!(
        export["responses"]["200"]["headers"]["X-Caravel-Truncated"]["$ref"],
        "#/components/headers/Truncated"
    );
}

/// A declared nested relation shows up on the create input schema as an array of
/// the child's writable fields, without the foreign key the server injects.
#[tokio::test]
async fn nested_relations_are_documented_on_the_create_input_schema() {
    let app = common::related::app().await;
    let s = app.login().await;
    let doc = spec(&app, &s).await;

    let input = &doc["components"]["schemas"]["AuthorInput"];
    let books = &input["properties"]["books"];
    assert_eq!(books["type"], "array");
    assert_eq!(books["maxItems"], 100);
    let items = &books["items"];
    assert_eq!(items["type"], "object");
    assert_eq!(items["additionalProperties"], false);
    assert!(items["properties"]["title"].is_object());
    // The parent link is injected server-side, so it is not a client field.
    assert!(items["properties"].get("author_id").is_none(), "the FK must not be documented as writable");

    // Updates reject the nested key: it is absent from the patch schema.
    assert!(doc["components"]["schemas"]["AuthorPatch"]["properties"].get("books").is_none());

    // The model metadata endpoint announces the declaration too.
    let meta = app.get("/admin/api/models/authors", Some(&s)).await;
    assert_eq!(meta.status, StatusCode::OK);
    assert_eq!(meta.body["nested"], json!(["books"]));
}

/// Every documented operation must correspond to a real route: the document cannot promise endpoints that 404.
#[tokio::test]
async fn every_documented_operation_exists() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let created = app
        .post(
            "/admin/api/models/posts/records",
            json!({"title":"t","content":"c","published":true}),
            Some(&s),
        )
        .await;
    let id = created.body["id"].as_i64().unwrap().to_string();
    let group = app.post("/admin/api/groups", json!({"name":"doc-check"}), Some(&s)).await;
    let group_id = group.body["id"].as_i64().unwrap().to_string();
    let token = app
        .post(
            "/admin/api/tokens",
            json!({"username":"admin","name":"doc-check","ttl_seconds":3600}),
            Some(&s),
        )
        .await;
    assert_eq!(token.status, StatusCode::CREATED, "{:?}", token.body);
    let token_id = token.body["id"].as_i64().unwrap().to_string();
    let doc = spec(&app, &s).await;

    let stale = [("if-match", "\"00000000000000000000000000000000\"")];
    let mut checked = 0;
    for (path, method, _op) in operations(&doc) {
        // `{id}` is a record id for model routes, a group id for group routes and a token id for
        // token routes (a missing row is a genuine 404, which this test must not mistake for an
        // unrouted path).
        let path_id = if path.starts_with("/groups/") {
            &group_id
        } else if path.starts_with("/tokens/") {
            &token_id
        } else {
            &id
        };
        let uri = format!("/admin/api{}", path.replace("{id}", path_id));
        let m = Method::from_bytes(method.as_bytes()).unwrap();
        let body = matches!(method.as_str(), "POST" | "PUT" | "PATCH").then(|| json!({}));
        // /login is exercised separately; sending bogus credentials here just proves the route exists.
        let body = if path == "/login" { Some(json!({"username": "nobody", "password": "x"})) } else { body };
        let extra: &[(&str, &str)] =
            if matches!(method.as_str(), "PUT" | "PATCH" | "DELETE") { &stale } else { &[] };
        let r = app.send(m.clone(), &uri, body, Some(&s), extra).await;
        assert!(
            r.status != StatusCode::NOT_FOUND && r.status != StatusCode::METHOD_NOT_ALLOWED,
            "{method} {path} is documented but the server answered {}",
            r.status
        );
        checked += 1;
    }
    assert!(checked >= 12, "only {checked} operations checked");
}

#[tokio::test]
async fn each_user_sees_only_what_they_may_do() {
    let app = TestApp::new().await;
    let reader = app.restricted_session("reader").await;
    permissions::grant(&app.db, "reader", "posts", &[Action::View]).await.unwrap();
    let doc = spec(&app, &reader).await;
    let ops: BTreeSet<String> = operations(&doc).into_iter().map(|(p, m, _)| format!("{m} {p}")).collect();
    assert!(ops.contains("GET /models/posts/records") && ops.contains("GET /models/posts/records/{id}"));
    assert!(ops.contains("GET /models/posts/choices"));
    assert!(ops.contains("GET /models/posts/export"), "export requires the view grant, which reader has");
    for hidden in [
        "POST /models/posts/records",
        "PUT /models/posts/records/{id}",
        "PATCH /models/posts/records/{id}",
        "DELETE /models/posts/records/{id}",
        "PATCH /models/posts/records/bulk",
        "DELETE /models/posts/records/bulk",
        "PATCH /models/posts/records/bulk/matching",
        "DELETE /models/posts/records/bulk/matching",
        "GET /audit",
    ] {
        assert!(!ops.contains(hidden), "{hidden} must not be documented for a view-only user");
    }

    let nobody = app.restricted_session("nobody").await;
    let doc = spec(&app, &nobody).await;
    assert!(
        doc["paths"].as_object().unwrap().keys().all(|p| !p.starts_with("/models/posts")),
        "model paths leaked"
    );
    assert!(doc["components"]["schemas"].get("Post").is_none(), "schema for an invisible model leaked");

    // Add-only: can create but the document must not claim they can list.
    let adder = app.restricted_session("adder").await;
    permissions::grant(&app.db, "adder", "posts", &[Action::Add]).await.unwrap();
    let ops: BTreeSet<String> =
        operations(&spec(&app, &adder).await).into_iter().map(|(p, m, _)| format!("{m} {p}")).collect();
    assert!(ops.contains("POST /models/posts/records") && !ops.contains("GET /models/posts/records"));
    assert!(!ops.contains("GET /models/posts/choices"));
    assert!(!ops.contains("GET /models/posts/export"), "export requires View, which an add-only user lacks");
}

#[tokio::test]
async fn swagger_ui_is_served_with_its_own_relaxed_csp_and_nothing_else_is_relaxed() {
    let app = TestApp::new().await;
    let r = app.send_raw(Method::GET, "/admin/api/docs/", "", "text/html").await;
    assert_eq!(r.status, StatusCode::OK);
    let csp = r.headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap().to_owned();
    assert!(csp.contains("style-src 'self' 'unsafe-inline'") && !csp.contains("script-src 'unsafe"), "{csp}");
    assert!(csp.contains("frame-ancestors 'none'"));
    assert!(r.body.as_str().unwrap().contains("swagger"), "not the Swagger UI page");

    // The relaxation is confined to the docs subtree.
    let s = app.login().await;
    let other = app.get("/admin/api/models", Some(&s)).await;
    assert!(!other.headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap().contains("unsafe-inline"));
    let ui = app.get("/admin/", None).await;
    assert!(!ui.headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap().contains("unsafe-inline"));
}
