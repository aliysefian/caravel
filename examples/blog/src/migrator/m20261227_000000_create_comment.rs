use sea_orm_migration::prelude::*;

// Migration name is the module name (`m20261227_000000_create_comment`): explicit
// and stable, like every other migration in this project.
#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum BlogComments {
    Table,
    Id,
    PostId,
    Author,
    SignedIn,
    Body,
}

#[derive(DeriveIden)]
enum BlogPosts {
    Table,
    Id,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.create_table(
            Table::create()
                .table(BlogComments::Table)
                .col(ColumnDef::new(BlogComments::Id).integer().not_null().auto_increment().primary_key())
                .col(ColumnDef::new(BlogComments::PostId).integer().not_null())
                .col(ColumnDef::new(BlogComments::Author).string_len(150).not_null())
                .col(ColumnDef::new(BlogComments::SignedIn).boolean().not_null().default(false))
                .col(ColumnDef::new(BlogComments::Body).text().not_null())
                .foreign_key(
                    ForeignKey::create()
                        .name("blog_comments_post_id_fk")
                        .from(BlogComments::Table, BlogComments::PostId)
                        .to(BlogPosts::Table, BlogPosts::Id)
                        // Comments have no meaning without their post.
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .to_owned(),
        )
        .await?;

        // The post page reads the comments of one post.
        m.create_index(
            Index::create()
                .name("blog_comments_post_id_idx")
                .table(BlogComments::Table)
                .col(BlogComments::PostId)
                .to_owned(),
        )
        .await
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.drop_table(Table::drop().table(BlogComments::Table).to_owned()).await
    }
}
