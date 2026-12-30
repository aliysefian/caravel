//! Row-level permissions on the blog's `notes` model (ADR-0020).
//!
//! Notes are owner-only rows: an admin user may see and write only the notes
//! they own; a superuser sees everything. A hidden row is indistinguishable
//! from a missing one — every surface answers 404, never 412.

mod common;

use axum::http::{Method, StatusCode};
use caravel_admin::permissions::{self, Action};
use common::TestApp;
use serde_json::{Value, json};

const NOTES: &str = "/admin/api/models/notes/records";
const EXPORT: &str = "/admin/api/models/notes/export";
const REST_NOTES: &str = "/api/v1/notes";

/// A well-formed (32 hex digits) but wrong ETag: the shape bulk targets demand.
fn bogus_etag() -> String {
    format!("\"{}\"", "0".repeat(32))
}

async fn grant_all_users(app: &TestApp, names: &[&str]) {
    for name in names {
        permissions::grant(
            &app.db,
            name,
            "notes",
            &[Action::View, Action::Add, Action::Change, Action::Delete],
        )
        .await
        .unwrap();
    }
}

async fn create_note(app: &TestApp, s: &common::Session, owner_id: i32, body: &str) -> i64 {
    let r = app.post(NOTES, json!({"owner_id": owner_id, "body": body}), Some(s)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    r.body["id"].as_i64().unwrap()
}

#[tokio::test]
async fn admin_surface_hides_foreign_notes_and_the_superuser_sees_all() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let carol = app.restricted_session("carol").await;
    let dave = app.restricted_session("dave").await;
    grant_all_users(&app, &["carol", "dave"]).await;
    let carol_id = app.user_id("carol").await;
    let dave_id = app.user_id("dave").await;

    create_note(&app, &carol, carol_id, "carol's note").await;
    create_note(&app, &dave, dave_id, "dave's note").await;

    // Each owner sees exactly their own note; the superuser sees both.
    let r = app.get(NOTES, Some(&carol)).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!(r.body["total"], 1);
    assert_eq!(r.body["results"][0]["body"], "carol's note");
    assert_eq!(app.get(NOTES, Some(&dave)).await.body["total"], 1);
    assert_eq!(app.get(NOTES, Some(&dave)).await.body["results"][0]["body"], "dave's note");
    assert_eq!(app.get(NOTES, Some(&admin)).await.body["total"], 2);

    // Fetching a foreign row by id: 404, the same as a row that does not exist.
    let dave_note = format!("{NOTES}/{}", app.get(NOTES, Some(&dave)).await.body["results"][0]["id"]);
    assert_eq!(app.get(&dave_note, Some(&carol)).await.status, StatusCode::NOT_FOUND);

    // A filter aimed at another user's id reveals nothing: the row policy hides
    // the row before the filter can matter.
    assert_eq!(app.get(&format!("{NOTES}?filter.owner_id={dave_id}"), Some(&carol)).await.body["total"], 0);

    // The export endpoint is scoped exactly like the list.
    let r = app.get(EXPORT, Some(&carol)).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    let csv = r.body.as_str().expect("CSV body").to_owned();
    assert!(csv.contains("carol's note"));
    assert!(!csv.contains("dave's note"));
    let r = app.get(EXPORT, Some(&admin)).await;
    let csv = r.body.as_str().expect("CSV body");
    assert!(csv.contains("carol's note") && csv.contains("dave's note"));
}

#[tokio::test]
async fn foreign_notes_are_404_never_412_even_with_a_well_formed_if_match() {
    let app = TestApp::new().await;
    let carol = app.restricted_session("carol").await;
    let dave = app.restricted_session("dave").await;
    grant_all_users(&app, &["carol", "dave"]).await;
    let carol_id = app.user_id("carol").await;
    let dave_id = app.user_id("dave").await;
    let carol_note = create_note(&app, &carol, carol_id, "carol's").await;
    let dave_note = create_note(&app, &dave, dave_id, "dave's").await;

    // dave targets carol's row on every verb. A hidden row answers 404 whether
    // the If-Match is garbage or well-formed but wrong — never 412: a stale
    // ETag must not confirm that the row exists.
    let item = format!("{NOTES}/{carol_note}");
    for (m, body) in [
        (Method::PUT, json!({"owner_id": carol_id, "body": "hijacked"})),
        (Method::PATCH, json!({"body": "hijacked"})),
        (Method::DELETE, Value::Null),
    ] {
        for tag in ["\"00\"".to_owned(), bogus_etag()] {
            let r = app.send(m.clone(), &item, Some(body.clone()), Some(&dave), &[("if-match", &tag)]).await;
            assert_eq!(r.status, StatusCode::NOT_FOUND, "{m} {item}");
        }
    }
    // GET is 404 too, and leaks no ETag header.
    let r = app.get(&item, Some(&dave)).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(r.headers.get(axum::http::header::ETAG).is_none());

    // Bulk writes are no different: the per-record read happens before the ETag
    // check, so a hidden row is 404 even with a perfectly formatted ETag.
    let targets = json!({"items": [{"id": carol_note, "etag": bogus_etag()}]});
    let r = app
        .send(
            Method::PATCH,
            &format!("{NOTES}/bulk"),
            Some(json!({"items": targets["items"], "changes": {"body": "x"}})),
            Some(&dave),
            &[],
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{:?}", r.body);
    let r = app.send(Method::DELETE, &format!("{NOTES}/bulk"), Some(targets), Some(&dave), &[]).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{:?}", r.body);

    // dave can still manage his own row: the policy hides foreign rows, not all
    // rows. (His own write without If-Match is 428 — the requirement applies
    // uniformly, hidden rows included.)
    let r = app
        .send(
            Method::PATCH,
            &format!("{NOTES}/{dave_note}"),
            Some(json!({"body": "edited"})),
            Some(&dave),
            &[],
        )
        .await;
    assert_eq!(r.status, StatusCode::PRECONDITION_REQUIRED);
    let tag = app.etag(&format!("{NOTES}/{dave_note}"), &dave).await;
    let r = app
        .send(
            Method::PATCH,
            &format!("{NOTES}/{dave_note}"),
            Some(json!({"body": "edited"})),
            Some(&dave),
            &[("if-match", &tag)],
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
}

#[tokio::test]
async fn anonymous_callers_are_unauthorized_on_both_surfaces() {
    let app = TestApp::new().await;
    for uri in [NOTES, EXPORT] {
        assert_eq!(app.get(uri, None).await.status, StatusCode::UNAUTHORIZED, "GET {uri}");
    }
    for uri in [NOTES, REST_NOTES] {
        assert_eq!(
            app.post(uri, json!({"owner_id": 1, "body": "x"}), None).await.status,
            StatusCode::UNAUTHORIZED,
            "POST {uri}"
        );
    }
}

#[tokio::test]
async fn rest_notes_are_owner_scoped_and_cannot_be_transferred() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let carol = app.restricted_session("carol").await;
    let dave = app.restricted_session("dave").await;
    let nobody = app.restricted_session("nobody").await;
    grant_all_users(&app, &["carol", "dave"]).await;
    let carol_id = app.user_id("carol").await;
    let dave_id = app.user_id("dave").await;

    // The model is closed until granted: an authenticated caller without the
    // grant is 403 (anonymous is 401, tested above).
    assert_eq!(app.get(REST_NOTES, Some(&nobody)).await.status, StatusCode::FORBIDDEN);

    // carol creates her own note; `owner_id` must be a real user id (>= 1).
    let r = app.post(REST_NOTES, json!({"owner_id": carol_id, "body": "mine"}), Some(&carol)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    assert_eq!(r.body["owner_id"], carol_id);
    let mine = r.body["id"].as_i64().unwrap();
    for bad in [json!({"owner_id": 0, "body": "x"}), json!({"owner_id": -1, "body": "x"})] {
        assert_eq!(app.post(REST_NOTES, bad, Some(&carol)).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // dave creates his own.
    let r = app.post(REST_NOTES, json!({"owner_id": dave_id, "body": "his"}), Some(&dave)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    let his = r.body["id"].as_i64().unwrap();

    // Lists are scoped: each owner sees only their own; the superuser sees both.
    assert_eq!(app.get(REST_NOTES, Some(&carol)).await.body["count"], 1);
    assert_eq!(app.get(REST_NOTES, Some(&carol)).await.body["results"][0]["body"], "mine");
    assert_eq!(app.get(REST_NOTES, Some(&dave)).await.body["count"], 1);
    assert_eq!(app.get(REST_NOTES, Some(&admin)).await.body["count"], 2);

    // dave's row is invisible to carol on every verb — 404, never 412.
    let item = format!("{REST_NOTES}/{his}");
    for (m, body) in [
        (Method::PUT, json!({"body": "hijacked"})),
        (Method::PATCH, json!({"body": "hijacked"})),
        (Method::DELETE, Value::Null),
    ] {
        let r = app.send(m.clone(), &item, Some(body), Some(&carol), &[("if-match", &bogus_etag())]).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{m} {item}");
    }

    // Ownership cannot be transferred through REST: `owner_id` is absent from
    // the update/patch DTOs, so an attempt is a 422 unknown field.
    let tag = app.etag(&format!("{REST_NOTES}/{mine}"), &carol).await;
    for m in [Method::PUT, Method::PATCH] {
        let r = app
            .send(
                m.clone(),
                &format!("{REST_NOTES}/{mine}"),
                Some(json!({"body": "x", "owner_id": dave_id})),
                Some(&carol),
                &[("if-match", &tag)],
            )
            .await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{m}: {:?}", r.body);
    }

    // carol can still edit and delete her own row through REST.
    let tag = app.etag(&format!("{REST_NOTES}/{mine}"), &carol).await;
    let r = app
        .send(
            Method::PATCH,
            &format!("{REST_NOTES}/{mine}"),
            Some(json!({"body": "edited"})),
            Some(&carol),
            &[("if-match", &tag)],
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!(app.get(&format!("{NOTES}/{mine}"), Some(&carol)).await.body["body"], "edited");
    let tag = app.etag(&format!("{REST_NOTES}/{mine}"), &carol).await;
    assert_eq!(
        app.send(Method::DELETE, &format!("{REST_NOTES}/{mine}"), None, Some(&carol), &[("if-match", &tag)])
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(app.get(REST_NOTES, Some(&carol)).await.body["count"], 0);
}

#[tokio::test]
async fn admin_write_and_filter_validation_rejects_hostile_owner_ids() {
    let app = TestApp::new().await;
    let admin = app.login().await;

    // Create: `owner_id` is required, must be an integer and must be >= 1.
    for bad in [
        json!({"owner_id": 0, "body": "x"}),
        json!({"owner_id": -1, "body": "x"}),
        json!({"owner_id": "abc", "body": "x"}),
        json!({"owner_id": 0.5, "body": "x"}),
        json!({"body": "x"}),
        json!({"owner_id": 1, "body": "x", "owner_idd": 2}),
    ] {
        assert_eq!(
            app.post(NOTES, bad.clone(), Some(&admin)).await.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{bad}"
        );
    }

    // List: filters and sorts are allowlisted from the model metadata.
    for q in ["filter.owner_id=abc", "filter.body=x", "filter.owner_id__gte=abc", "sort=body"] {
        assert_eq!(
            app.get(&format!("{NOTES}?{q}"), Some(&admin)).await.status,
            StatusCode::BAD_REQUEST,
            "{q}"
        );
    }
    // `owner_id` is a sortable integer (unlike the text `body`), and a
    // well-formed but meaningless filter simply matches nothing.
    assert_eq!(app.get(&format!("{NOTES}?sort=owner_id"), Some(&admin)).await.status, StatusCode::OK);
    assert_eq!(app.get(&format!("{NOTES}?filter.owner_id=0"), Some(&admin)).await.body["total"], 0);
}

#[tokio::test]
async fn ownership_can_be_transferred_through_the_admin_only() {
    let app = TestApp::new().await;
    let carol = app.restricted_session("carol").await;
    let dave = app.restricted_session("dave").await;
    grant_all_users(&app, &["carol", "dave"]).await;
    let carol_id = app.user_id("carol").await;
    let dave_id = app.user_id("dave").await;
    let note = create_note(&app, &carol, carol_id, "first").await;

    // Staff may reassign ownership through the admin: the row follows the owner.
    let tag = app.etag(&format!("{NOTES}/{note}"), &carol).await;
    let r = app
        .send(
            Method::PATCH,
            &format!("{NOTES}/{note}"),
            Some(json!({"owner_id": dave_id})),
            Some(&carol),
            &[("if-match", &tag)],
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    // carol has lost sight of it; dave now owns exactly one note.
    assert_eq!(app.get(NOTES, Some(&carol)).await.body["total"], 0);
    assert_eq!(app.get(NOTES, Some(&dave)).await.body["total"], 1);
    // Even a well-formed If-Match cannot resurrect carol's view of the row.
    assert_eq!(
        app.send(
            Method::DELETE,
            &format!("{NOTES}/{note}"),
            None,
            Some(&carol),
            &[("if-match", &bogus_etag())]
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
}

/// The policy's create hook (M4-31): a non-superuser can only create notes they
/// own, on both surfaces, and a refused create writes nothing. Superusers bypass
/// the hook and may create notes for anyone.
#[tokio::test]
async fn create_hook_refuses_foreign_owners_on_both_surfaces() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let carol = app.restricted_session("carol").await;
    app.restricted_session("dave").await;
    grant_all_users(&app, &["carol", "dave"]).await;
    let carol_id = app.user_id("carol").await;
    let dave_id = app.user_id("dave").await;

    // Hostile owners: another user, a superuser, a non-existent user, a number
    // encoded as a float. The admin surface answers 422 on `owner_id`.
    let admin_id = app.user_id("admin").await;
    for owner in [json!(dave_id), json!(admin_id), json!(987_654), json!(f64::from(dave_id))] {
        let r = app.post(NOTES, json!({"owner_id": owner, "body": "planted"}), Some(&carol)).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "admin owner {owner}: {:?}", r.body);
        assert!(r.body.to_string().contains("owner_id"), "{:?}", r.body);
        let r = app.post(REST_NOTES, json!({"owner_id": owner, "body": "planted"}), Some(&carol)).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "rest owner {owner}: {:?}", r.body);
        // A float is already refused by the typed DTO (422, schema error); integers reach the policy.
        if owner.is_i64() {
            assert_eq!(
                r.body["errors"]["owner_id"][0], "You can only create notes that you own.",
                "{:?}",
                r.body
            );
        }
    }

    // Nothing was written: the superuser, who sees every row, finds no planted note,
    // and no create audit entry exists for one.
    let all = app.get(NOTES, Some(&admin)).await;
    assert_eq!(all.body["total"], 0, "{:?}", all.body);
    let audit = app.get("/admin/api/audit?per_page=100", Some(&admin)).await;
    assert!(!audit.body.to_string().contains("planted"));

    // The caller's own id still works on both surfaces.
    create_note(&app, &carol, carol_id, "admin side").await;
    let r = app.post(REST_NOTES, json!({"owner_id": carol_id, "body": "rest side"}), Some(&carol)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);

    // Superusers bypass the hook on both surfaces.
    let r = app.post(NOTES, json!({"owner_id": dave_id, "body": "for dave"}), Some(&admin)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    let r = app.post(REST_NOTES, json!({"owner_id": dave_id, "body": "for dave too"}), Some(&admin)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    assert_eq!(app.get(NOTES, Some(&admin)).await.body["total"], 4);
}

/// "Every match" means every match the caller may see: the owner's bulk operations never count or touch
/// anybody else's notes, whatever the filters say.
#[tokio::test]
async fn bulk_operations_on_every_match_never_reach_hidden_notes() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let carol = app.restricted_session("carol").await;
    let dave = app.restricted_session("dave").await;
    grant_all_users(&app, &["carol", "dave"]).await;
    let (carol_id, dave_id) = (app.user_id("carol").await, app.user_id("dave").await);
    for i in 0..3 {
        create_note(&app, &carol, carol_id, &format!("carol {i}")).await;
        create_note(&app, &dave, dave_id, &format!("dave {i}")).await;
    }
    let matching = format!("{NOTES}/bulk/matching");

    // Naming the other owner matches nothing; naming both matches the caller's own.
    let foreign = format!("{matching}?filter.owner_id={dave_id}");
    assert_eq!(app.get(&foreign, Some(&carol)).await.body, json!({"count": 0}));
    let tag = app.etag(&foreign, &carol).await;
    let r = app.send(Method::DELETE, &foreign, None, Some(&carol), &[("if-match", &tag)]).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "an empty set: {:?}", r.body);
    let both = format!("{matching}?filter.owner_id={dave_id}&filter.owner_id={carol_id}");
    assert_eq!(app.get(&both, Some(&carol)).await.body, json!({"count": 3}));

    // A set counted by someone who sees more is not this caller's set.
    let all = app.etag(&matching, &admin).await;
    let r = app.send(Method::DELETE, &matching, None, Some(&carol), &[("if-match", &all)]).await;
    assert_eq!(r.status, StatusCode::PRECONDITION_FAILED);

    let tag = app.etag(&both, &carol).await;
    let changes = Some(json!({"changes": {"body": "bulk"}}));
    let r = app.send(Method::PATCH, &both, changes, Some(&carol), &[("if-match", &tag)]).await;
    assert_eq!((r.status, &r.body["updated"]), (StatusCode::OK, &json!(3)), "{:?}", r.body);
    assert!(!r.body.to_string().contains("dave"));
    let tag = app.etag(&matching, &carol).await;
    let r = app.send(Method::DELETE, &matching, None, Some(&carol), &[("if-match", &tag)]).await;
    assert_eq!(r.body, json!({"deleted": 3}));

    let left = app.get(NOTES, Some(&admin)).await.body;
    assert_eq!(left["total"], 3);
    assert!(
        left["results"].as_array().unwrap().iter().all(|n| n["body"].as_str().unwrap().starts_with("dave"))
    );
}

/// A policy may let a caller read more than they may write. Such a record is part of the set, and the write is
/// refused as a whole, as it is when the record is named in an ordinary bulk request.
#[tokio::test]
async fn a_match_the_caller_may_only_read_refuses_the_whole_bulk_operation() {
    use caravel_orm::{RowCaller, RowOp, RowPolicy, SeaAdapter};
    struct ReadAllWriteOwn;
    impl RowPolicy for ReadAllWriteOwn {
        fn condition(&self, caller: &RowCaller, op: RowOp) -> Option<sea_orm::Condition> {
            (op == RowOp::Write).then(|| blog::note::owner_condition(caller.user_id))
        }
    }
    let mut app = TestApp::new().await;
    app.router = caravel_admin::AdminSite::new(app.db.clone(), Default::default())
        .register(SeaAdapter::<blog::note::Model>::new(app.db.clone()).with_row_policy(ReadAllWriteOwn))
        .unwrap()
        .router();
    let admin = app.login().await;
    let carol = app.restricted_session("carol").await;
    grant_all_users(&app, &["carol"]).await;
    let (carol_id, admin_id) = (app.user_id("carol").await, app.user_id("admin").await);
    create_note(&app, &admin, admin_id, "admin's").await;
    create_note(&app, &carol, carol_id, "carol's").await;

    let matching = format!("{NOTES}/bulk/matching");
    let before = app.get(NOTES, Some(&admin)).await.body;
    let tag = app.etag(&matching, &carol).await;
    for (m, body) in [(Method::PATCH, Some(json!({"changes": {"body": "bulk"}}))), (Method::DELETE, None)] {
        let r = app.send(m.clone(), &matching, body, Some(&carol), &[("if-match", &tag)]).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{m}: {:?}", r.body);
    }
    assert_eq!(app.get(NOTES, Some(&admin)).await.body, before, "carol's own note was rolled back too");
}
