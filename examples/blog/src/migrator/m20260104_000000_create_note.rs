use sea_orm_migration::prelude::*;

// Migration name is the module name (`m20260104_000000_create_note`): explicit
// and stable, like every other migration in this project.
#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum BlogNotes {
    Table,
    Id,
    OwnerId,
    Body,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.create_table(
            Table::create()
                .table(BlogNotes::Table)
                .col(ColumnDef::new(BlogNotes::Id).integer().not_null().auto_increment().primary_key())
                .col(ColumnDef::new(BlogNotes::OwnerId).integer().not_null())
                .col(ColumnDef::new(BlogNotes::Body).text().not_null())
                .to_owned(),
        )
        .await?;

        // Row policies filter on `owner_id` for every list/get; index it on both
        // backends.
        m.create_index(
            Index::create()
                .name("blog_notes_owner_id_idx")
                .table(BlogNotes::Table)
                .col(BlogNotes::OwnerId)
                .to_owned(),
        )
        .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.drop_index(Index::drop().name("blog_notes_owner_id_idx").table(BlogNotes::Table).to_owned())
            .await?;
        m.drop_table(Table::drop().table(BlogNotes::Table).to_owned()).await
    }
}
