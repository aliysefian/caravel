use caravel_orm::{AdapterError, AdminModel, ModelAdapter, RowCaller, SeaAdapter, check_schema};
use caravel_orm::{
    sea_orm::{ConnectionTrait, QueryFilter, entity::prelude::*},
    serde_json::{Value, json},
    testing::TestDatabase,
};

mod person {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
    #[sea_orm(table_name = "people")]
    #[admin(name = "Person", slug = "people")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        #[admin(max_length = 40)]
        pub name: String,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(has_one = "super::profile::Entity")]
        Profile,
    }
    impl Related<super::profile::Entity> for Entity {
        fn to() -> RelationDef {
            Relation::Profile.def()
        }
    }
    impl ActiveModelBehavior for ActiveModel {}
}

mod profile {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
    #[sea_orm(table_name = "profiles")]
    #[admin(name = "Profile", slug = "profiles")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        #[admin(fk = "people", unique)]
        pub person_id: i32,
        #[admin(max_length = 80)]
        pub bio: String,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(
            belongs_to = "super::person::Entity",
            from = "Column::PersonId",
            to = "super::person::Column::Id"
        )]
        Person,
    }
    impl Related<super::person::Entity> for Entity {
        fn to() -> RelationDef {
            Relation::Person.def()
        }
    }
    impl ActiveModelBehavior for ActiveModel {}
}

mod article {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
    #[sea_orm(table_name = "articles")]
    #[admin(name = "Article", slug = "articles")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        #[admin(max_length = 80)]
        pub title: String,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl Related<super::label::Entity> for Entity {
        fn to() -> RelationDef {
            super::article_label::Relation::Label.def()
        }
        fn via() -> Option<RelationDef> {
            Some(super::article_label::Relation::Article.def().rev())
        }
    }
    impl ActiveModelBehavior for ActiveModel {}
}

mod label {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
    #[sea_orm(table_name = "labels")]
    #[admin(name = "Label", slug = "labels")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        #[admin(max_length = 40)]
        pub name: String,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl Related<super::article::Entity> for Entity {
        fn to() -> RelationDef {
            super::article_label::Relation::Article.def()
        }
        fn via() -> Option<RelationDef> {
            Some(super::article_label::Relation::Label.def().rev())
        }
    }
    impl ActiveModelBehavior for ActiveModel {}
}

mod article_label {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
    #[sea_orm(table_name = "article_labels")]
    #[admin(name = "ArticleLabel", slug = "article_labels", unique_together = "article_id,label_id")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        #[admin(fk = "articles", filterable)]
        pub article_id: i32,
        #[admin(fk = "labels", filterable)]
        pub label_id: i32,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(
            belongs_to = "super::article::Entity",
            from = "Column::ArticleId",
            to = "super::article::Column::Id"
        )]
        Article,
        #[sea_orm(
            belongs_to = "super::label::Entity",
            from = "Column::LabelId",
            to = "super::label::Column::Id"
        )]
        Label,
    }
    impl Related<super::article::Entity> for Entity {
        fn to() -> RelationDef {
            Relation::Article.def()
        }
    }
    impl Related<super::label::Entity> for Entity {
        fn to() -> RelationDef {
            Relation::Label.def()
        }
    }
    impl ActiveModelBehavior for ActiveModel {}
}

fn object(value: Value) -> caravel_orm::JsonMap {
    value.as_object().unwrap().clone()
}

async fn setup() -> TestDatabase {
    let t = TestDatabase::new().await;
    let pk = if t.is_postgres() { "SERIAL PRIMARY KEY" } else { "INTEGER PRIMARY KEY AUTOINCREMENT" };
    for sql in [
        format!("CREATE TABLE people (id {pk}, name VARCHAR(40) NOT NULL)"),
        format!(
            "CREATE TABLE profiles (id {pk}, person_id INTEGER NOT NULL UNIQUE REFERENCES people(id) ON DELETE RESTRICT, bio VARCHAR(80) NOT NULL)"
        ),
        format!("CREATE TABLE articles (id {pk}, title VARCHAR(80) NOT NULL)"),
        format!("CREATE TABLE labels (id {pk}, name VARCHAR(40) NOT NULL)"),
        format!(
            "CREATE TABLE article_labels (id {pk}, article_id INTEGER NOT NULL REFERENCES articles(id) ON DELETE CASCADE, label_id INTEGER NOT NULL REFERENCES labels(id) ON DELETE CASCADE, UNIQUE (article_id, label_id))"
        ),
    ] {
        t.db.execute_unprepared(&sql).await.unwrap();
    }
    t
}

#[tokio::test]
async fn one_to_one_enforces_uniqueness_and_loads_both_directions() {
    let t = setup().await;
    let people = SeaAdapter::<person::Model>::new(t.db.clone());
    let profiles = SeaAdapter::<profile::Model>::new(t.db.clone());
    let p = people.create(&RowCaller::anonymous(), object(json!({"name": "Ada"}))).await.unwrap();
    let id = p["id"].as_i64().unwrap();
    profiles.create(&RowCaller::anonymous(), object(json!({"person_id": id, "bio": "First"}))).await.unwrap();
    assert!(matches!(
        profiles.create(&RowCaller::anonymous(), object(json!({"person_id": id, "bio": "Second"}))).await,
        Err(AdapterError::Validation(_))
    ));
    assert!(matches!(
        profiles.create(&RowCaller::anonymous(), object(json!({"person_id": 987654, "bio": "Orphan"}))).await,
        Err(AdapterError::Validation(_))
    ));
    let p = person::Entity::find().filter(person::Column::Id.eq(id)).one(&t.db).await.unwrap().unwrap();
    let profile = p.find_related(profile::Entity).one(&t.db).await.unwrap().unwrap();
    assert_eq!(profile.bio, "First");
    assert_eq!(profile.find_related(person::Entity).one(&t.db).await.unwrap().unwrap().name, "Ada");
    assert!(matches!(
        people.delete(&RowCaller::anonymous(), id, None).await,
        Err(AdapterError::Validation(_))
    ));
    assert!(check_schema::<profile::Model>(&t.db).await.unwrap().is_empty());
}

#[tokio::test]
async fn many_to_many_links_are_unique_queryable_and_removed_on_delete() {
    let t = setup().await;
    let articles = SeaAdapter::<article::Model>::new(t.db.clone());
    let labels = SeaAdapter::<label::Model>::new(t.db.clone());
    let links = SeaAdapter::<article_label::Model>::new(t.db.clone());
    let a = articles.create(&RowCaller::anonymous(), object(json!({"title": "Rust"}))).await.unwrap();
    let a_id = a["id"].as_i64().unwrap();
    let l = labels.create(&RowCaller::anonymous(), object(json!({"name": "Language"}))).await.unwrap();
    let l_id = l["id"].as_i64().unwrap();
    let link = links
        .create(&RowCaller::anonymous(), object(json!({"article_id": a_id, "label_id": l_id})))
        .await
        .unwrap();
    assert!(matches!(
        links.create(&RowCaller::anonymous(), object(json!({"article_id": a_id, "label_id": l_id}))).await,
        Err(AdapterError::Validation(_))
    ));
    assert!(matches!(
        links.create(&RowCaller::anonymous(), object(json!({"article_id": a_id, "label_id": 987654}))).await,
        Err(AdapterError::Validation(_))
    ));
    let article =
        article::Entity::find().filter(article::Column::Id.eq(a_id)).one(&t.db).await.unwrap().unwrap();
    assert_eq!(article.find_related(label::Entity).all(&t.db).await.unwrap()[0].name, "Language");
    let label = label::Entity::find().filter(label::Column::Id.eq(l_id)).one(&t.db).await.unwrap().unwrap();
    assert_eq!(label.find_related(article::Entity).all(&t.db).await.unwrap()[0].title, "Rust");
    assert!(check_schema::<article_label::Model>(&t.db).await.unwrap().is_empty());
    links.delete(&RowCaller::anonymous(), link["id"].as_i64().unwrap(), None).await.unwrap();
    assert!(article.find_related(label::Entity).all(&t.db).await.unwrap().is_empty());
    links
        .create(&RowCaller::anonymous(), object(json!({"article_id": a_id, "label_id": l_id})))
        .await
        .unwrap();
    articles.delete(&RowCaller::anonymous(), a_id, None).await.unwrap();
    assert_eq!(
        links.list(&RowCaller::anonymous(), &caravel_orm::ListQuery::default()).await.unwrap().total,
        0
    );
}

#[tokio::test]
async fn schema_check_reports_missing_unique_indexes() {
    let t = setup().await;
    t.db.execute_unprepared("DROP TABLE profiles").await.unwrap();
    t.db.execute_unprepared("CREATE TABLE profiles (id INTEGER PRIMARY KEY, person_id INTEGER NOT NULL REFERENCES people(id), bio VARCHAR(80) NOT NULL)").await.unwrap();
    let problems = check_schema::<profile::Model>(&t.db).await.unwrap();
    assert!(problems.iter().any(|p| p.contains("expected unique constraint or index")), "{problems:?}");
    t.db.execute_unprepared("DROP TABLE article_labels").await.unwrap();
    t.db.execute_unprepared("CREATE TABLE article_labels (id INTEGER PRIMARY KEY, article_id INTEGER NOT NULL REFERENCES articles(id), label_id INTEGER NOT NULL REFERENCES labels(id))").await.unwrap();
    let problems = check_schema::<article_label::Model>(&t.db).await.unwrap();
    assert!(
        problems.iter().any(|p| p.contains("expected unique constraint or index on (article_id, label_id)")),
        "{problems:?}"
    );
}
