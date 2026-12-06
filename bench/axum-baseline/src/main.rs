//! The minimum a hand-written Axum service needs to expose the same public
//! endpoint as the Caravel blog: `GET /api/posts` -> newest 25 published posts.
//! Same ORM (SeaORM), same SQLite file, same JSON shape; no admin, no auth,
//! no extra layers. The delta against `blog` is the framework's overhead.

use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use sea_orm::entity::prelude::*;
use sea_orm::{Database, DatabaseConnection, QueryOrder, QuerySelect};

mod post {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, serde::Serialize)]
    #[sea_orm(table_name = "blog_posts")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        pub title: String,
        pub content: String,
        pub published: bool,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

async fn list(State(db): State<DatabaseConnection>) -> Result<Json<Vec<post::Model>>, StatusCode> {
    post::Entity::find()
        .filter(post::Column::Published.eq(true))
        .order_by_desc(post::Column::Id)
        .limit(25)
        .all(&db)
        .await
        .map(Json)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

#[tokio::main]
async fn main() {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let addr = std::env::var("ADDR").unwrap_or_else(|_| "127.0.0.1:8001".into());
    let db = Database::connect(url).await.expect("connect");
    let app = Router::new().route("/api/posts", get(list)).with_state(db);
    let listener = tokio::net::TcpListener::bind(&addr).await.expect("bind");
    axum::serve(listener, app).await.expect("serve");
}
