use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum BlogPosts {
    Table,
    Id,
    Title,
    Content,
    Published,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.create_table(
            Table::create()
                .table(BlogPosts::Table)
                .col(ColumnDef::new(BlogPosts::Id).integer().not_null().auto_increment().primary_key())
                .col(ColumnDef::new(BlogPosts::Title).string_len(200).not_null())
                .col(ColumnDef::new(BlogPosts::Content).text().not_null())
                .col(ColumnDef::new(BlogPosts::Published).boolean().not_null().default(false))
                .to_owned(),
        )
        .await?;

        match m.get_database_backend() {
            sea_orm::DbBackend::Sqlite => {
                m.get_connection()
                    .execute_unprepared(
                        r#"
                        CREATE VIRTUAL TABLE blog_posts_fts USING fts5(
                            title,
                            content='blog_posts',
                            content_rowid='id'
                        );
                        CREATE TRIGGER blog_posts_fts_ai AFTER INSERT ON blog_posts BEGIN
                            INSERT INTO blog_posts_fts(rowid, title) VALUES (new.id, new.title);
                        END;
                        CREATE TRIGGER blog_posts_fts_ad AFTER DELETE ON blog_posts BEGIN
                            INSERT INTO blog_posts_fts(blog_posts_fts, rowid, title)
                            VALUES ('delete', old.id, old.title);
                        END;
                        CREATE TRIGGER blog_posts_fts_au AFTER UPDATE ON blog_posts BEGIN
                            INSERT INTO blog_posts_fts(blog_posts_fts, rowid, title)
                            VALUES ('delete', old.id, old.title);
                            INSERT INTO blog_posts_fts(rowid, title) VALUES (new.id, new.title);
                        END;
                        INSERT INTO blog_posts_fts(blog_posts_fts) VALUES ('rebuild');
                        "#,
                    )
                    .await?;
            }
            sea_orm::DbBackend::Postgres => {
                m.get_connection()
                    .execute_unprepared(
                        "CREATE INDEX blog_posts_fts ON blog_posts USING GIN \
                         (to_tsvector('simple', coalesce(title, '')))",
                    )
                    .await?;
            }
            _ => unreachable!("Caravel currently supports SQLite and PostgreSQL"),
        }
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        if m.get_database_backend() == sea_orm::DbBackend::Sqlite {
            m.get_connection()
                .execute_unprepared(
                    "DROP TRIGGER IF EXISTS blog_posts_fts_au; \
                     DROP TRIGGER IF EXISTS blog_posts_fts_ad; \
                     DROP TRIGGER IF EXISTS blog_posts_fts_ai; \
                     DROP TABLE IF EXISTS blog_posts_fts;",
                )
                .await?;
        }
        m.drop_table(Table::drop().table(BlogPosts::Table).to_owned()).await
    }
}
