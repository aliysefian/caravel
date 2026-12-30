//! Uploaded files (ADR-0028) through the real router, on SQLite and PostgreSQL: the REST API and the admin share the
//! storage, the checks and the record, so every rule is tested on both.

mod common;

use std::path::{Path, PathBuf};

use axum::body::{Body, Bytes};
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use caravel_admin::audit::entity as audit_log;
use caravel_admin::permissions::{self, Action};
use common::{Session, TestApp};
use http_body_util::BodyExt;
use sea_orm::{ConnectionTrait, EntityTrait, QueryOrder};
use serde_json::{Value, json};
use tower::ServiceExt;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nnot really a picture";
const GIF: &[u8] = b"GIF89a, another one";
const PDF: &[u8] = b"%PDF-1.7 a document";

#[derive(Clone, Copy, Debug)]
enum Api {
    Rest,
    Admin,
}
use Api::{Admin, Rest};

impl Api {
    fn list(self) -> &'static str {
        match self {
            Rest => "/api/v1/posts",
            Admin => "/admin/api/models/posts/records",
        }
    }

    fn record(self, id: i32) -> String {
        format!("{}/{id}", self.list())
    }

    fn file(self, id: i32, field: &str) -> String {
        match self {
            Rest => format!("{}/{field}", self.record(id)),
            Admin => format!("{}/files/{field}", self.record(id)),
        }
    }
}

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    bytes: Bytes,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.bytes).unwrap_or(Value::Null)
    }

    fn header(&self, name: header::HeaderName) -> &str {
        self.headers.get(name).map_or("", |v| v.to_str().unwrap())
    }
}

fn multipart(name: &str, content: &[u8]) -> Vec<u8> {
    let mut body = format!(
        "--B0undary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\
         Content-Type: image/png\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(content);
    body.extend_from_slice(b"\r\n--B0undary--\r\n");
    body
}

/// Any request with a raw body. `If-Match` and the like are among `headers`.
async fn send(
    app: &TestApp,
    method: Method,
    uri: &str,
    s: Option<&Session>,
    headers: &[(&str, &str)],
    body: Body,
) -> Answer {
    let mut req = Request::builder().method(method).uri(uri).header(header::HOST, "localhost:8000");
    if let Some(s) = s {
        req = req.header(header::COOKIE, &s.cookie).header("x-csrf-token", &s.csrf);
    }
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let mut req = req.body(body).unwrap();
    req.extensions_mut().insert(ConnectInfo("127.0.0.1:5555".parse::<std::net::SocketAddr>().unwrap()));
    let (parts, body) = app.router.clone().oneshot(req).await.unwrap().into_parts();
    let bytes = body.collect().await.unwrap().to_bytes();
    Answer { status: parts.status, headers: parts.headers, bytes }
}

const MULTIPART: (&str, &str) = ("content-type", "multipart/form-data; boundary=B0undary");

async fn put(app: &TestApp, uri: &str, s: &Session, etag: &str, name: &str, content: &[u8]) -> Answer {
    let headers = [MULTIPART, ("if-match", etag)];
    send(app, Method::PUT, uri, Some(s), &headers, multipart(name, content).into()).await
}

/// Upload with the record's current version.
async fn upload(
    app: &TestApp,
    api: Api,
    id: i32,
    field: &str,
    s: &Session,
    name: &str,
    content: &[u8],
) -> Answer {
    let etag = app.etag(&api.record(id), s).await;
    put(app, &api.file(id, field), s, &etag, name, content).await
}

async fn get(app: &TestApp, uri: &str, s: Option<&Session>) -> Answer {
    send(app, Method::GET, uri, s, &[], Body::empty()).await
}

/// Every file below the media directory, as storage keys.
fn stored(app: &TestApp) -> Vec<String> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() { walk(&path, out) } else { out.push(path) }
        }
    }
    let mut files = vec![];
    walk(app.media.path(), &mut files);
    files
        .iter()
        .map(|f| f.strip_prefix(app.media.path()).unwrap().to_str().unwrap().replace('\\', "/"))
        .collect()
}

async fn key(app: &TestApp, id: i32, field: &str, s: &Session) -> Option<String> {
    app.get(&Admin.record(id), Some(s)).await.body[field].as_str().map(str::to_owned)
}

async fn with_grants(app: &TestApp, name: &str, actions: &[Action]) -> Session {
    let s = app.restricted_session(name).await;
    if !actions.is_empty() {
        permissions::grant(&app.db, name, "posts", actions).await.unwrap();
    }
    s
}

#[tokio::test]
async fn a_file_is_uploaded_served_replaced_and_removed() {
    for api in [Rest, Admin] {
        let app = TestApp::new().await;
        let s = app.login().await;
        let id = app.add_post("with a cover", "c", true).await;
        let uri = api.file(id, "cover");
        assert_eq!(get(&app, &uri, Some(&s)).await.status, StatusCode::NOT_FOUND, "{api:?}: none yet");

        let done = upload(&app, api, id, "cover", &s, "My Sunset.PNG", PNG).await;
        assert_eq!(done.status, StatusCode::OK, "{api:?} {}", done.json());
        // The answer is the record in its new version.
        assert_eq!(done.header(header::ETAG), app.etag(&api.record(id), &s).await);
        let first = key(&app, id, "cover", &s).await.unwrap();
        assert!(first.starts_with("posts/cover/20") && first.ends_with("-my-sunset.png"), "{first}");
        assert_eq!(stored(&app), std::slice::from_ref(&first));

        let file = get(&app, &uri, Some(&s)).await;
        assert_eq!((file.status, &file.bytes[..]), (StatusCode::OK, PNG));
        assert_eq!(file.header(header::CONTENT_TYPE), "image/png");
        assert_eq!(file.header(header::CACHE_CONTROL), "private, no-cache");
        assert_eq!(file.header(header::CONTENT_SECURITY_POLICY), "default-src 'none'; sandbox");
        let cached = [("if-none-match", file.header(header::ETAG))];
        let again = send(&app, Method::GET, &uri, Some(&s), &cached, Body::empty()).await;
        assert_eq!((again.status, again.bytes.len()), (StatusCode::NOT_MODIFIED, 0));
        let head = send(&app, Method::HEAD, &uri, Some(&s), &[], Body::empty()).await;
        assert_eq!((head.status, head.bytes.len()), (StatusCode::OK, 0));

        // Replacing deletes the old file.
        assert_eq!(upload(&app, api, id, "cover", &s, "b.gif", GIF).await.status, StatusCode::OK);
        let second = key(&app, id, "cover", &s).await.unwrap();
        assert_eq!(stored(&app), std::slice::from_ref(&second));
        assert_eq!(&get(&app, &uri, Some(&s)).await.bytes[..], GIF);

        // Another field is another file.
        assert_eq!(upload(&app, api, id, "attachment", &s, "a.pdf", PDF).await.status, StatusCode::OK);
        assert_eq!(stored(&app).len(), 2);
        let pdf = get(&app, &api.file(id, "attachment"), Some(&s)).await;
        assert_eq!(pdf.header(header::CONTENT_DISPOSITION), "attachment; filename=\"a.pdf\"");

        for _ in 0..2 {
            let etag = app.etag(&api.record(id), &s).await;
            let gone =
                send(&app, Method::DELETE, &uri, Some(&s), &[("if-match", &etag)], Body::empty()).await;
            assert_eq!(gone.status, StatusCode::OK, "removing twice is not an error");
        }
        assert_eq!(key(&app, id, "cover", &s).await, None);
        assert_eq!(stored(&app).len(), 1);

        let log = audit_log::Entity::find().order_by_asc(audit_log::Column::Id).all(&app.db).await.unwrap();
        let details: Vec<Value> = log
            .iter()
            .filter(|e| e.event == "update")
            .map(|e| serde_json::from_str(e.detail.as_deref().unwrap()).unwrap())
            .collect();
        assert_eq!(details.len(), 4, "{api:?}: two covers, one attachment, one removal: {details:?}");
        assert_eq!(details[1]["changes"]["cover"], json!({"from": first, "to": second}));
    }
}

#[tokio::test]
async fn writing_needs_the_same_rights_as_changing_the_record() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let id = app.add_post("p", "c", true).await;
    let viewer = with_grants(&app, "viewer", &[Action::View, Action::Add, Action::Delete]).await;
    let nobody = with_grants(&app, "nobody", &[]).await;
    let editor = with_grants(&app, "editor", &[Action::View, Action::Change]).await;
    let etag = app.etag(&Admin.record(id), &admin).await;

    for (api, method) in
        [(Rest, Method::PUT), (Rest, Method::DELETE), (Admin, Method::PUT), (Admin, Method::DELETE)]
    {
        let uri = api.file(id, "cover");
        let request = |uri: String, s: Option<Session>, headers: Vec<(&'static str, String)>| {
            let (app, method) = (&app, method.clone());
            async move {
                let headers: Vec<_> =
                    headers.iter().map(|(k, v)| (*k, v.as_str())).chain([MULTIPART]).collect();
                send(app, method, &uri, s.as_ref(), &headers, multipart("a.png", PNG).into()).await.status
            }
        };
        let version = vec![("if-match", etag.clone())];
        let cookie_only = vec![("if-match", etag.clone()), ("cookie", admin.cookie.clone())];
        let stale = vec![("if-match", format!("\"{}\"", "0".repeat(32)))];
        let hidden = if matches!(api, Rest) { StatusCode::FORBIDDEN } else { StatusCode::NOT_FOUND };
        let expected = [
            ("anonymous", request(uri.clone(), None, version.clone()).await, StatusCode::UNAUTHORIZED),
            ("no grants", request(uri.clone(), Some(nobody.clone()), version.clone()).await, hidden),
            (
                "no change grant",
                request(uri.clone(), Some(viewer.clone()), version.clone()).await,
                StatusCode::FORBIDDEN,
            ),
            ("no CSRF token", request(uri.clone(), None, cookie_only).await, StatusCode::FORBIDDEN),
            (
                "no If-Match",
                request(uri.clone(), Some(editor.clone()), vec![]).await,
                StatusCode::PRECONDITION_REQUIRED,
            ),
            (
                "stale If-Match",
                request(uri.clone(), Some(editor.clone()), stale).await,
                StatusCode::PRECONDITION_FAILED,
            ),
            (
                "no such record",
                request(api.file(id + 1, "cover"), Some(editor.clone()), version.clone()).await,
                StatusCode::NOT_FOUND,
            ),
            (
                "not a file field",
                request(api.file(id, "title"), Some(editor.clone()), version.clone()).await,
                StatusCode::NOT_FOUND,
            ),
        ];
        for (what, status, wanted) in expected {
            assert_eq!(status, wanted, "{api:?} {method}: {what}");
        }
    }
    assert_eq!(stored(&app), Vec::<String>::new(), "nothing refused was stored");
    assert_eq!(upload(&app, Rest, id, "cover", &editor, "a.png", PNG).await.status, StatusCode::OK);
    assert_eq!(upload(&app, Admin, id, "cover", &editor, "a.png", PNG).await.status, StatusCode::OK);
}

#[tokio::test]
async fn reading_needs_the_same_rights_as_reading_the_record() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let nobody = with_grants(&app, "nobody", &[]).await;
    let draft = app.add_post("draft", "c", false).await;
    let public = app.add_post("public", "c", true).await;
    for id in [draft, public] {
        for (field, name, content) in [("cover", "a.png", PNG), ("attachment", "a.pdf", PDF)] {
            assert_eq!(upload(&app, Rest, id, field, &admin, name, content).await.status, StatusCode::OK);
        }
    }
    for field in ["cover", "attachment"] {
        let status = async |api: Api, id, s| get(&app, &api.file(id, field), s).await.status;
        // The REST scope hides drafts from everyone without the view grant.
        assert_eq!(status(Rest, draft, None).await, StatusCode::NOT_FOUND);
        assert_eq!(status(Rest, draft, Some(&nobody)).await, StatusCode::NOT_FOUND);
        assert_eq!(status(Rest, public, None).await, StatusCode::OK);
        assert_eq!(status(Admin, public, None).await, StatusCode::UNAUTHORIZED);
        assert_eq!(status(Admin, public, Some(&nobody)).await, StatusCode::NOT_FOUND);
    }

    // The public route knows covers only, by their exact address.
    let cover = key(&app, public, "cover", &admin).await.unwrap();
    let attachment = key(&app, public, "attachment", &admin).await.unwrap();
    let served = get(&app, &format!("/media/{cover}"), None).await;
    assert_eq!((served.status, &served.bytes[..]), (StatusCode::OK, PNG));
    assert_eq!(app.get(&Rest.record(public), None).await.body["cover"], json!(format!("/media/{cover}")));
    let page = app.get(&format!("/posts/{public}"), None).await;
    let html = page.html().replace("&#x2f;", "/");
    assert!(html.contains(&format!("src=\"/media/{cover}\"")), "{html}");
    for path in [
        format!("/media/{attachment}"),
        "/media/".into(),
        "/media/posts/cover/".into(),
        format!("/media/{}", cover.replace(".png", ".jpg")),
        format!("/media/posts/cover/..%2f..%2f{attachment}"),
        "/media/..%2f..%2fetc/passwd".into(),
    ] {
        assert_eq!(get(&app, &path, None).await.status, StatusCode::NOT_FOUND, "{path}");
    }
    // Neither the public list nor a page names the attachment.
    assert!(!app.get("/api/posts", None).await.body.to_string().contains("attachment"));
}

#[tokio::test]
async fn hostile_uploads_are_refused_and_leave_nothing() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let id = app.add_post("p", "c", true).await;
    let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>";
    for api in [Rest, Admin] {
        for (field, name, content) in [
            ("cover", "a.png", &svg[..]),
            ("cover", "a.svg", svg),
            ("cover", "a.png", b"<html><script>alert(1)</script>"),
            ("cover", "a.png", b""),
            ("cover", "a.pdf", PDF),
            ("attachment", "a.html", b"<script>alert(1)</script>"),
            ("attachment", "a.pdf", b"<script>alert(1)</script>"),
            ("attachment", "a.pdf.exe", PDF),
            ("attachment", "a.png", PNG),
        ] {
            let r = upload(&app, api, id, field, &s, name, content).await;
            assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{api:?} {field} {name}");
            let body = r.json();
            let errors = if matches!(api, Rest) { &body["errors"] } else { &body["error"]["fields"] };
            assert!(errors["file"][0].is_string(), "{body}");
        }

        let etag = app.etag(&api.record(id), &s).await;
        let uri = api.file(id, "cover");
        let raw = async |content_type: &str, body: Body| {
            let headers = [("content-type", content_type), ("if-match", etag.as_str())];
            send(&app, Method::PUT, &uri, Some(&s), &headers, body).await.status
        };
        assert_eq!(raw("application/json", "{}".into()).await, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(raw("image/png", PNG.into()).await, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(raw("multipart/form-data", "x".into()).await, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(raw(MULTIPART.1, "garbage".into()).await, StatusCode::BAD_REQUEST);
        let twice =
            [&multipart("a.png", PNG)[..multipart("a.png", PNG).len() - 14], &multipart("b.png", PNG)];
        assert_eq!(raw(MULTIPART.1, twice.concat().into()).await, StatusCode::BAD_REQUEST);
    }
    assert_eq!(stored(&app), Vec::<String>::new());
    assert_eq!(key(&app, id, "cover", &s).await, None);

    // A name cannot choose the place.
    let done = upload(&app, Rest, id, "cover", &s, "../../../../tmp/evil.png", PNG).await;
    assert_eq!(done.status, StatusCode::OK);
    let stored = stored(&app);
    assert!(stored.len() == 1 && stored[0].starts_with("posts/cover/20") && !stored[0].contains(".."));
}

#[tokio::test]
async fn only_upload_routes_take_large_bodies_and_only_up_to_the_field_limit() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let id = app.add_post("p", "c", true).await;
    let picture = |size: usize| [PNG, &vec![0; size - PNG.len()]].concat();
    const MIB: usize = 1024 * 1024;
    for api in [Rest, Admin] {
        assert_eq!(
            upload(&app, api, id, "cover", &s, "a.png", &picture(5 * MIB)).await.status,
            StatusCode::OK
        );
        for size in [5 * MIB + 1, 5 * MIB + 200_000] {
            let r = upload(&app, api, id, "cover", &s, "a.png", &picture(size)).await;
            assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE, "{api:?} {size}");
        }
        // The requests above have no Content-Length, so the limit was found while reading. With one the body is
        // not read at all.
        let etag = app.etag(&api.record(id), &s).await;
        let headers = [MULTIPART, ("if-match", etag.as_str()), ("content-length", "40000000")];
        let r = send(&app, Method::PUT, &api.file(id, "cover"), Some(&s), &headers, Body::empty()).await;
        assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE, "{api:?} declared");

        // Every other endpoint keeps the small limit.
        let long = json!({"title": "t", "content": "x".repeat(2 * MIB)}).to_string();
        for (method, uri) in [(Method::POST, api.list().to_owned()), (Method::PATCH, api.record(id))] {
            let headers = [("content-type", "application/json"), ("if-match", etag.as_str())];
            let r = send(&app, method.clone(), &uri, Some(&s), &headers, long.clone().into()).await;
            assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE, "{method} {uri}");
        }
    }
    assert_eq!(stored(&app).len(), 1);
}

#[tokio::test]
async fn a_json_body_cannot_name_a_file() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let other = app.add_post("other", "c", false).await;
    assert_eq!(upload(&app, Rest, other, "cover", &s, "a.png", PNG).await.status, StatusCode::OK);
    let theirs = key(&app, other, "cover", &s).await.unwrap();
    let id = app.add_post("mine", "c", true).await;
    for api in [Rest, Admin] {
        for value in [json!(theirs), json!("../../etc/passwd"), json!(null)] {
            let mut body = json!({"title": "t", "content": "c", "cover": value});
            if matches!(api, Admin) {
                body["published"] = json!(true);
            }
            let r = app.post(api.list(), body.clone(), Some(&s)).await;
            assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{api:?} {:?}", r.body);
            for method in [Method::PUT, Method::PATCH] {
                let r = app.write_fresh(method, &api.record(id), Some(body.clone()), &s).await;
                assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{api:?} {:?}", r.body);
            }
        }
    }
    assert_eq!(key(&app, id, "cover", &s).await, None);
}

#[tokio::test]
async fn deleting_records_deletes_their_files() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let kept = app.add_post("kept", "c", false).await;
    upload(&app, Rest, kept, "cover", &s, "kept.png", PNG).await;
    let mut ids = vec![];
    for title in ["rest", "admin", "rest bulk", "admin bulk", "matching"] {
        let id = app.add_post(title, "c", false).await;
        upload(&app, Rest, id, "cover", &s, "a.png", PNG).await;
        upload(&app, Admin, id, "attachment", &s, "a.pdf", PDF).await;
        ids.push(id);
    }
    assert_eq!(stored(&app).len(), 11);

    for (api, id, left) in [(Rest, ids[0], 9), (Admin, ids[1], 7)] {
        let r = app.write_fresh(Method::DELETE, &api.record(id), None, &s).await;
        assert_eq!((r.status, stored(&app).len()), (StatusCode::NO_CONTENT, left), "{api:?}");
    }
    for (api, id, left) in [(Rest, ids[2], 5), (Admin, ids[3], 3)] {
        let etag = app.etag(&api.record(id), &s).await;
        let uri = format!("{}/bulk", api.list());
        // One stale item: nothing is deleted, no file either.
        let stale = json!({"items": [{"id": id, "etag": etag}, {"id": kept, "etag": etag}]});
        let r = app.send(Method::DELETE, &uri, Some(stale), Some(&s), &[]).await;
        assert_eq!((r.status, stored(&app).len()), (StatusCode::PRECONDITION_FAILED, left + 2), "{api:?}");
        let body = json!({"items": [{"id": id, "etag": etag}]});
        let r = app.send(Method::DELETE, &uri, Some(body), Some(&s), &[]).await;
        assert_eq!((r.status, stored(&app).len()), (StatusCode::OK, left), "{api:?}");
    }
    let matching = "/admin/api/models/posts/records/bulk/matching?q=matching";
    let r = app.write_fresh(Method::DELETE, matching, None, &s).await;
    assert_eq!((r.status, r.body["deleted"].as_i64()), (StatusCode::OK, Some(1)));
    let left = stored(&app);
    assert!(left.len() == 1 && left[0].ends_with("-kept.png"), "{left:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn of_simultaneous_uploads_one_wins_and_one_file_remains() {
    let app = std::sync::Arc::new(TestApp::new().await);
    let s = app.login().await;
    for api in [Rest, Admin] {
        let id = app.add_post("p", "c", true).await;
        let before = stored(&app).len();
        let etag = app.etag(&api.record(id), &s).await;
        let mut requests = tokio::task::JoinSet::new();
        for _ in 0..6 {
            let (app, s, etag) = (app.clone(), s.clone(), etag.clone());
            requests.spawn(
                async move { put(&app, &api.file(id, "cover"), &s, &etag, "a.png", PNG).await.status },
            );
        }
        let results = requests.join_all().await;
        assert_eq!(results.iter().filter(|r| **r == StatusCode::OK).count(), 1, "{api:?} {results:?}");
        let rest = results.iter().filter(|r| **r != StatusCode::OK);
        assert!(rest.into_iter().all(|r| *r == StatusCode::PRECONDITION_FAILED), "{results:?}");
        assert_eq!(stored(&app).len(), before + 1, "{api:?}");
        assert!(stored(&app).contains(&key(&app, id, "cover", &s).await.unwrap()));
    }
}

#[tokio::test]
async fn a_failed_write_keeps_the_old_file_and_drops_the_new_one() {
    for api in [Rest, Admin] {
        let app = TestApp::new().await;
        let s = app.login().await;
        let id = app.add_post("p", "c", true).await;
        assert_eq!(upload(&app, api, id, "cover", &s, "old.png", PNG).await.status, StatusCode::OK);
        let etag = app.etag(&api.record(id), &s).await;
        let before = stored(&app);
        // The audit entry cannot be written, so the change must not happen.
        app.db.execute_unprepared("ALTER TABLE admin_audit_log RENAME TO gone").await.unwrap();
        let r = put(&app, &api.file(id, "cover"), &s, &etag, "new.png", PNG).await;
        assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{api:?}");
        assert_eq!(stored(&app), before, "{api:?}");
        app.db.execute_unprepared("ALTER TABLE gone RENAME TO admin_audit_log").await.unwrap();
        assert_eq!(app.etag(&api.record(id), &s).await, etag);
    }
}

#[tokio::test]
async fn the_api_documents_describe_the_uploads() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let part = json!({"type": "string", "format": "binary"});
    for (doc, path) in [
        ("/openapi.json", "/api/v1/posts/{id}/cover"),
        ("/admin/api/openapi.json", "/models/posts/records/{id}/files/cover"),
    ] {
        let doc = app.get(doc, Some(&s)).await.body;
        let put = &doc["paths"][path]["put"];
        let body = &put["requestBody"]["content"]["multipart/form-data"]["schema"];
        assert_eq!(body["properties"]["file"], part, "{put}");
        assert_eq!(body["required"], json!(["file"]));
        let types = doc["paths"][path]["get"]["responses"]["200"]["content"].as_object().unwrap();
        assert!(types.contains_key("image/png") && !types.contains_key("application/json"), "{types:?}");
        assert!(doc["paths"][path]["delete"].is_object());
    }
}
