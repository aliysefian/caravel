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
        .await
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.drop_table(Table::drop().table(BlogPosts::Table).to_owned()).await
    }
}
