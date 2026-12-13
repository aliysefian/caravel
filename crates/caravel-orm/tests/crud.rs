//! Spike + regression tests: one `#[derive(AdminModel)]` on a SeaORM entity
//! yields working typed CRUD against a real SQLite database.

use caravel_core::{Filter, FilterOperator, SortDirection};
use caravel_orm::{
    AdapterError, AdminModel, ListQuery, ModelAdapter, RowCaller, SeaAdapter, check_schema, etag,
    sea_orm::{ConnectionTrait, entity::prelude::*},
    serde_json::{Value, json},
    testing::TestDatabase,
};

mod note {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
    #[sea_orm(table_name = "notes")]
    #[admin(name = "Note", slug = "notes", verbose_name_plural = "Notes")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        #[admin(max_length = 20, searchable)]
        pub title: String,
        #[admin(text, blank)]
        pub body: String,
        #[admin(filterable)]
        pub pinned: bool,
        #[admin(label = "Rating", filterable)]
        pub score: Option<i64>,
        #[admin(read_only, text)]
        pub internal: String,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// Primary-key column definition for the backend under test.
fn pk(t: &TestDatabase) -> &'static str {
    if t.is_postgres() { "SERIAL PRIMARY KEY" } else { "INTEGER PRIMARY KEY AUTOINCREMENT" }
}

async fn setup() -> (TestDatabase, SeaAdapter<note::Model>) {
    let t = TestDatabase::new().await;
    t.db.execute_unprepared(&format!(
        "CREATE TABLE notes (id {}, title VARCHAR(20) NOT NULL, \
         body TEXT NOT NULL, pinned BOOLEAN NOT NULL, score BIGINT NULL, \
         internal TEXT NOT NULL DEFAULT 'x')",
        pk(&t)
    ))
    .await
    .unwrap();
    let adapter = SeaAdapter::new(t.db.clone());
    (t, adapter)
}

fn obj(v: Value) -> caravel_orm::JsonMap {
    v.as_object().unwrap().clone()
}

#[test]
fn metadata_is_generated() {
    let m = &note::Model::META;
    assert_eq!((m.name, m.slug, m.verbose_name, m.verbose_name_plural), ("Note", "notes", "Note", "Notes"));
    let names: Vec<_> = m.fields.iter().map(|f| f.name).collect();
    assert_eq!(names, ["id", "title", "body", "pinned", "score", "internal"]);
    let id = m.field("id").unwrap();
    assert!(id.primary_key && id.auto && !id.editable);
    let title = m.field("title").unwrap();
    assert_eq!(title.max_length, Some(20));
    assert!(title.searchable && title.sortable && title.required());
    let body = m.field("body").unwrap();
    assert!(!body.sortable && body.blank);
    assert!(m.field("pinned").unwrap().filterable);
    let score = m.field("score").unwrap();
    assert!(score.nullable && !score.required() && score.label == "Rating");
    assert!(!m.field("internal").unwrap().editable);
}

#[tokio::test]
async fn crud_roundtrip() {
    let (_db, a) = setup().await;
    let created = a
        .create(&RowCaller::anonymous(), obj(json!({"title":"first","body":"hello","pinned":false})))
        .await
        .unwrap();
    assert_eq!(created["id"], 1);
    assert_eq!(created["score"], Value::Null);
    assert_eq!(created["internal"], "x");

    let got = a.get(&RowCaller::anonymous(), 1).await.unwrap();
    assert_eq!(got, created);

    let patched = a
        .update(&RowCaller::anonymous(), 1, obj(json!({"pinned":true,"score":7})), true, None)
        .await
        .unwrap();
    assert_eq!(patched["pinned"], true);
    assert_eq!(patched["score"], 7);
    assert_eq!(patched["title"], "first");

    // Full replacement needs every required field.
    let err = a.update(&RowCaller::anonymous(), 1, obj(json!({"title":"x"})), false, None).await.unwrap_err();
    assert!(matches!(err, AdapterError::Validation(_)));

    a.delete(&RowCaller::anonymous(), 1, None).await.unwrap();
    assert!(matches!(a.get(&RowCaller::anonymous(), 1).await, Err(AdapterError::NotFound)));
    assert!(matches!(a.delete(&RowCaller::anonymous(), 1, None).await, Err(AdapterError::NotFound)));
    assert!(matches!(
        a.update(&RowCaller::anonymous(), 1, obj(json!({"title":"x"})), true, None).await,
        Err(AdapterError::NotFound)
    ));
}

#[tokio::test]
async fn create_rejects_invalid_and_mass_assignment() {
    let (_db, a) = setup().await;
    for payload in [
        json!({"title":"x","body":"b"}), // missing pinned
        json!({"title":"this title is far too long","body":"b","pinned":true}),
        json!({"title":"ok","body":"b","pinned":"true"}),
        json!({"title":"ok","body":"b","pinned":true,"id":99}), // pk
        json!({"title":"ok","body":"b","pinned":true,"internal":"pwn"}), // read-only
        json!({"title":"ok","body":"b","pinned":true,"nope":1}),
    ] {
        match a.create(&RowCaller::anonymous(), obj(payload.clone())).await {
            Err(AdapterError::Validation(e)) => assert!(!e.is_empty()),
            other => panic!("{payload} -> {other:?}"),
        }
    }
    assert_eq!(a.list(&RowCaller::anonymous(), &ListQuery::default()).await.unwrap().total, 0);
}

#[tokio::test]
async fn list_pagination_sort_filter_search() {
    let (_db, a) = setup().await;
    for i in 0..7 {
        a.create(
            &RowCaller::anonymous(),
            obj(json!({"title":format!("n{i}"),"body":"b","pinned":i % 2 == 0,"score":i})),
        )
        .await
        .unwrap();
    }
    a.create(&RowCaller::anonymous(), obj(json!({"title":"100%_sure","body":"b","pinned":false})))
        .await
        .unwrap();

    let p = a
        .list(&RowCaller::anonymous(), &ListQuery { per_page: 3, page: 2, ..Default::default() })
        .await
        .unwrap();
    assert_eq!((p.total, p.results.len()), (8, 3));
    assert_eq!(p.results[0]["id"], 5); // default sort is newest first

    let asc = a
        .list(
            &RowCaller::anonymous(),
            &ListQuery { sort: Some(("id".into(), SortDirection::Asc)), per_page: 2, ..Default::default() },
        )
        .await
        .unwrap();
    assert_eq!(asc.results[0]["id"], 1);

    let pinned = a
        .list(
            &RowCaller::anonymous(),
            &ListQuery {
                filters: vec![Filter {
                    field: "pinned".into(),
                    operator: FilterOperator::Exact,
                    values: vec!["true".into()],
                }],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(pinned.total, 4);

    let either = a
        .list(
            &RowCaller::anonymous(),
            &ListQuery {
                filters: vec![Filter {
                    field: "pinned".into(),
                    operator: FilterOperator::Exact,
                    values: vec!["true".into(), "false".into()],
                }],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(either.total, 8);

    let score_range = a
        .list(
            &RowCaller::anonymous(),
            &ListQuery {
                filters: vec![
                    Filter { field: "score".into(), operator: FilterOperator::Gte, values: vec!["2".into()] },
                    Filter { field: "score".into(), operator: FilterOperator::Lte, values: vec!["4".into()] },
                ],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(score_range.total, 3);

    assert!(matches!(
        a.list(
            &RowCaller::anonymous(),
            &ListQuery {
                filters: vec![Filter {
                    field: "pinned".into(),
                    operator: FilterOperator::Gte,
                    values: vec!["false".into()],
                }],
                ..Default::default()
            }
        )
        .await,
        Err(AdapterError::BadRequest(_))
    ));

    // LIKE wildcards in user input are literal.
    for (term, expected) in [("n3", 1), ("N", 7), ("100%", 1), ("%", 1), ("_", 1), ("zzz", 0)] {
        let r = a
            .list(&RowCaller::anonymous(), &ListQuery { search: Some(term.into()), ..Default::default() })
            .await
            .unwrap();
        assert_eq!(r.total, expected, "search {term:?}");
    }

    let beyond =
        a.list(&RowCaller::anonymous(), &ListQuery { page: 99, ..Default::default() }).await.unwrap();
    assert!(beyond.results.is_empty());
    assert!(matches!(
        a.list(&RowCaller::anonymous(), &ListQuery { page: u64::MAX, per_page: 100, ..Default::default() })
            .await,
        Err(AdapterError::BadRequest(_))
    ));
}

#[tokio::test]
async fn export_is_bounded_and_reports_truncation() {
    let (_db, a) = setup().await;
    for i in 0..7 {
        a.create(
            &RowCaller::anonymous(),
            obj(json!({"title": format!("n{i}"), "body": "b", "pinned": i % 2 == 0, "score": i})),
        )
        .await
        .unwrap();
    }

    // Default order is newest first; the cap keeps the first `max` rows and flags truncation.
    let ex = a.export(&RowCaller::anonymous(), &ListQuery::default(), 3).await.unwrap();
    assert_eq!(ex.records.len(), 3);
    assert!(ex.truncated);
    assert_eq!(ex.records[0]["id"], 7);

    // At or above the row count: everything is exported, nothing is flagged.
    let ex = a.export(&RowCaller::anonymous(), &ListQuery::default(), 100).await.unwrap();
    assert_eq!(ex.records.len(), 7);
    assert!(!ex.truncated);

    // Filters and sort use the same allowlists and semantics as listing.
    let ex = a
        .export(
            &RowCaller::anonymous(),
            &ListQuery {
                filters: vec![Filter {
                    field: "pinned".into(),
                    operator: FilterOperator::Exact,
                    values: vec!["true".into()],
                }],
                ..Default::default()
            },
            100,
        )
        .await
        .unwrap();
    assert_eq!(ex.records.len(), 4);
    assert!(!ex.truncated);

    let ex = a
        .export(
            &RowCaller::anonymous(),
            &ListQuery { sort: Some(("id".into(), SortDirection::Asc)), ..Default::default() },
            100,
        )
        .await
        .unwrap();
    assert_eq!(ex.records.len(), 7);
    assert_eq!(ex.records[0]["id"], 1);
    assert_eq!(ex.records[6]["id"], 7);

    // The same hostile input the list endpoint rejects is rejected here too.
    assert!(matches!(
        a.export(
            &RowCaller::anonymous(),
            &ListQuery { sort: Some(("nope".into(), SortDirection::Asc)), ..Default::default() },
            100
        )
        .await,
        Err(AdapterError::BadRequest(_))
    ));
}

#[tokio::test]
async fn sql_injection_attempts_are_inert() {
    let (t, a) = setup().await;
    let evil = "x'); DROP TABLE notes; --";
    // Stored as data (too long for title, so use body).
    a.create(&RowCaller::anonymous(), obj(json!({"title":"t","body":evil,"pinned":false}))).await.unwrap();

    for q in [
        ListQuery { search: Some(evil.into()), ..Default::default() },
        ListQuery { sort: Some((evil.into(), SortDirection::Asc)), ..Default::default() },
        ListQuery {
            filters: vec![Filter {
                field: evil.into(),
                operator: FilterOperator::Exact,
                values: vec!["1".into()],
            }],
            ..Default::default()
        },
        ListQuery {
            filters: vec![Filter {
                field: "pinned".into(),
                operator: FilterOperator::Exact,
                values: vec![evil.into()],
            }],
            ..Default::default()
        },
        ListQuery {
            filters: vec![Filter {
                field: "score".into(),
                operator: FilterOperator::Gte,
                values: vec![evil.into()],
            }],
            ..Default::default()
        },
    ] {
        let r = a.list(&RowCaller::anonymous(), &q).await;
        assert!(matches!(r, Ok(_) | Err(AdapterError::BadRequest(_))), "{r:?}");
    }
    let s = a
        .list(&RowCaller::anonymous(), &ListQuery { search: Some(evil.into()), ..Default::default() })
        .await
        .unwrap();
    assert_eq!(s.total, 0); // searchable is title only; no match, no error

    // Table survived and the evil body round-trips verbatim.
    assert_eq!(a.get(&RowCaller::anonymous(), 1).await.unwrap()["body"], evil);
    t.db.execute_unprepared("SELECT count(*) FROM notes").await.unwrap();
}

#[tokio::test]
async fn conditional_writes_detect_changes_atomically() {
    let (_db, a) = setup().await;
    let c = a
        .create(&RowCaller::anonymous(), obj(json!({"title":"v1","body":"b","pinned":false})))
        .await
        .unwrap();
    let tag = etag(&c);

    // Matching etag: write succeeds and the etag moves.
    let u = a.update(&RowCaller::anonymous(), 1, obj(json!({"title":"v2"})), true, Some(&tag)).await.unwrap();
    assert_ne!(etag(&u), tag);
    // Stale etag: rejected, nothing written.
    assert!(matches!(
        a.update(&RowCaller::anonymous(), 1, obj(json!({"title":"v3"})), true, Some(&tag)).await,
        Err(AdapterError::Conflict)
    ));
    assert!(matches!(a.delete(&RowCaller::anonymous(), 1, Some(&tag)).await, Err(AdapterError::Conflict)));
    assert_eq!(a.get(&RowCaller::anonymous(), 1).await.unwrap()["title"], "v2");
    // Unknown id is NotFound, not Conflict.
    assert!(matches!(
        a.update(&RowCaller::anonymous(), 9, obj(json!({"title":"x"})), true, Some(&tag)).await,
        Err(AdapterError::NotFound)
    ));
    assert!(matches!(a.delete(&RowCaller::anonymous(), 9, Some(&tag)).await, Err(AdapterError::NotFound)));
    a.delete(&RowCaller::anonymous(), 1, Some(&etag(&u))).await.unwrap();
}

#[tokio::test]
async fn racing_writers_with_the_same_etag_cannot_both_win() {
    let (_db, a) = setup().await;
    let a = std::sync::Arc::new(a);
    for round in 0..20 {
        let c = a
            .create(&RowCaller::anonymous(), obj(json!({"title":"t","body":"b","pinned":false})))
            .await
            .unwrap();
        let (id, tag) = (c["id"].as_i64().unwrap(), etag(&c));
        let writers = (0..8).map(|i| {
            let (a, tag) = (a.clone(), tag.clone());
            tokio::spawn(async move {
                a.update(
                    &RowCaller::anonymous(),
                    id,
                    obj(json!({"title": format!("w{i}")})),
                    true,
                    Some(&tag),
                )
                .await
            })
        });
        let mut wins = 0;
        for w in writers {
            match w.await.unwrap() {
                Ok(_) => wins += 1,
                Err(AdapterError::Conflict) => {}
                Err(e) => panic!("round {round}: unexpected {e:?}"),
            }
        }
        assert_eq!(wins, 1, "round {round}: exactly one writer may win");
    }
}

#[tokio::test]
async fn schema_check_accepts_matching_and_flags_drift() {
    use caravel_orm::sea_orm::ConnectionTrait;
    let (t, _a) = setup().await;
    let db = &t.db;
    assert_eq!(check_schema::<note::Model>(db).await.unwrap(), Vec::<String>::new());

    // Drift: shorter VARCHAR, nullable title, extra column, wrong type, missing column.
    db.execute_unprepared("DROP TABLE notes").await.unwrap();
    db.execute_unprepared(&format!(
        "CREATE TABLE notes (id {}, title VARCHAR(50) NULL, \
         body INTEGER NOT NULL, extra TEXT NOT NULL DEFAULT \'\', score BIGINT NULL, \
         internal TEXT NOT NULL DEFAULT \'x\')",
        pk(&t)
    ))
    .await
    .unwrap();
    let problems = check_schema::<note::Model>(db).await.unwrap().join("\n");
    for expected in [
        "Note.title: max_length is Some(20) in the model but the column is declared 'varchar(50)'",
        "Note.title: model says required but the column is nullable",
        "Note.body: text field but column type is 'integer'",
        "Note.pinned: no such column in the database",
        "database column 'extra' has no model field",
    ] {
        assert!(problems.contains(expected), "missing {expected:?} in:\n{problems}");
    }

    db.execute_unprepared("DROP TABLE notes").await.unwrap();
    assert!(check_schema::<note::Model>(db).await.unwrap()[0].contains("does not exist"));
}

#[test]
fn macro_ui() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/pass_*.rs");
    t.compile_fail("tests/ui/fail_*.rs");
}

/// A create hook (M4-31) that stamps `score` with the caller's id, overrides a
/// client-supplied title that would exceed the model's max length (to prove the
/// model validators still run on values the policy sets), and tries to set the
/// read-only `internal` field (ignored when the row is built).
struct StampPolicy;

impl caravel_orm::RowPolicy for StampPolicy {
    fn condition(&self, _: &RowCaller, _: caravel_orm::RowOp) -> Option<caravel_orm::sea_orm::Condition> {
        None
    }

    fn on_create(
        &self,
        caller: &RowCaller,
        values: &mut caravel_orm::JsonMap,
    ) -> Result<(), caravel_orm::ValidationErrors> {
        values.insert("score".into(), json!(caller.user_id));
        values.insert("internal".into(), json!("set by policy"));
        if values.get("title") == Some(&json!("too long please")) {
            values.insert("title".into(), json!("x".repeat(21)));
        }
        Ok(())
    }
}

#[tokio::test]
async fn create_hook_derives_values_validators_still_run_and_superusers_bypass() {
    let (t, _) = setup().await;
    let a = SeaAdapter::<note::Model>::new(t.db.clone()).with_row_policy(StampPolicy);
    let user = RowCaller::new(false, 42, "carol");
    // The client's score is overridden by the caller's id; `internal` stays the column default.
    let created =
        a.create(&user, obj(json!({"title":"t","body":"b","pinned":false,"score":7}))).await.unwrap();
    assert_eq!(created["score"], 42);
    assert_eq!(created["internal"], "x", "read-only fields cannot be set by the hook");
    // Values set by the hook still go through the model's validators (max_length = 20).
    let err = a.create(&user, obj(json!({"title":"too long please","body":"b","pinned":false}))).await;
    assert!(matches!(err, Err(AdapterError::Validation(ref e)) if e.get("title").is_some()), "{err:?}");
    // Superusers bypass the hook: their score is kept.
    let su = RowCaller::new(true, 1, "admin");
    let created = a.create(&su, obj(json!({"title":"s","body":"b","pinned":false,"score":7}))).await.unwrap();
    assert_eq!(created["score"], 7);
}
