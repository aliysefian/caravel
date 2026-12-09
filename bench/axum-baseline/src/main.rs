//! The minimum a hand-written Axum service needs to expose the same public
//! endpoints as the Caravel blog:
//!
//! * `GET /api/posts` -> newest 25 published posts (a bare JSON array);
//! * `GET /api/v1/posts?page=&page_size=` -> the paginated envelope that `caravel-rest` serves for the same
//!   resource (`count`, `page`, `page_size`, `total_pages`, `next`, `previous`, `results`), anonymous callers
//!   seeing published posts only. Hand-written: query parsing, bounds checks, count + page queries, JSON.
//! Same ORM (SeaORM), same SQLite file, same JSON shape; no admin, no auth,
//! no extra layers. The delta against `blog` is the framework's overhead.

use axum::{Json, Router, extract::Query, extract::State, http::StatusCode, routing::get};
use sea_orm::entity::prelude::*;
use sea_orm::{Database, DatabaseConnection, PaginatorTrait, QueryOrder, QuerySelect};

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

#[derive(serde::Deserialize)]
struct PageQuery {
    page: Option<u64>,
    page_size: Option<u64>,
}

const MAX_PAGE_SIZE: u64 = 100;

async fn list_v1(
    State(db): State<DatabaseConnection>,
    Query(q): Query<PageQuery>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let page = q.page.unwrap_or(1);
    let page_size = q.page_size.unwrap_or(25);
    if page == 0 || page_size == 0 || page_size > MAX_PAGE_SIZE {
        return Err(StatusCode::BAD_REQUEST);
    }
    let offset = (page - 1).checked_mul(page_size).filter(|o| *o <= i64::MAX as u64).ok_or(StatusCode::BAD_REQUEST)?;
    let internal = |_| StatusCode::INTERNAL_SERVER_ERROR;
    let scope = post::Entity::find().filter(post::Column::Published.eq(true));
    let count = scope.clone().count(&db).await.map_err(internal)?;
    let rows = scope
        .order_by_desc(post::Column::Id)
        .limit(page_size)
        .offset(offset)
        .all(&db)
        .await
        .map_err(internal)?;
    let total_pages = count.div_ceil(page_size);
    Ok(Json(serde_json::json!({
        "count": count,
        "page": page,
        "page_size": page_size,
        "total_pages": total_pages,
        "next": (page < total_pages).then_some(page + 1),
        "previous": (page > 1).then_some((page - 1).min(total_pages.max(1))),
        "results": rows,
    })))
}

#[tokio::main]
async fn main() {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let addr = std::env::var("ADDR").unwrap_or_else(|_| "127.0.0.1:8001".into());
    // Same knob as the blog's `--db-max-connections`; unset keeps SeaORM's default (1 for SQLite files).
    let mut opts = sea_orm::ConnectOptions::new(url);
    if let Some(n) = std::env::var("DB_MAX_CONNECTIONS").ok().and_then(|v| v.parse::<u32>().ok()) {
        opts.max_connections(n);
    }
    let db = Database::connect(opts).await.expect("connect");
    let app = Router::new().route("/api/posts", get(list)).route("/api/v1/posts", get(list_v1)).with_state(db);
    let listener = tokio::net::TcpListener::bind(&addr).await.expect("bind");
    axum::serve(listener, app).await.expect("serve");
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use sea_orm::{ConnectOptions, ConnectionTrait};

    use super::*;

    /// How many SQL statements one `GET /api/v1/posts` executes (reported by `bench/query-counts.sh`).
    #[tokio::test]
    async fn list_v1_runs_two_queries() {
        let mut opts = ConnectOptions::new("sqlite::memory:");
        opts.max_connections(1);
        let mut db = Database::connect(opts).await.unwrap();
        db.execute_unprepared("CREATE TABLE blog_posts (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, content TEXT NOT NULL, published BOOLEAN NOT NULL)")
            .await
            .unwrap();
        for i in 0..40 {
            db.execute_unprepared(&format!("INSERT INTO blog_posts (title, content, published) VALUES ('t{i}', 'c', {})", i % 4 != 0))
                .await
                .unwrap();
        }
        let log = Arc::new(Mutex::new(vec![]));
        let sink = log.clone();
        db.set_metric_callback(move |info| sink.lock().unwrap().push(info.statement.sql.clone()));
        let Json(body) = list_v1(State(db), Query(PageQuery { page: None, page_size: Some(25) })).await.unwrap();
        assert_eq!(body["count"], 30);
        assert_eq!(body["results"].as_array().unwrap().len(), 25);
        println!("QUERIES axum-baseline GET /api/v1/posts = {}", log.lock().unwrap().len());
        assert_eq!(log.lock().unwrap().len(), 2);
    }
}
