//! Explicit migration for the `{{slug}}` table. Its name is persisted in databases that applied it: never rename it.

use sea_orm_migration::prelude::*;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "{{migration_name}}"
    }
}

#[derive(DeriveIden)]
enum Item {
    #[sea_orm(iden = "{{slug}}")]
    Table,
    Id,
    Title,
    Body,
    Done,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.create_table(
            Table::create()
                .table(Item::Table)
                .col(ColumnDef::new(Item::Id).integer().not_null().auto_increment().primary_key())
                .col(ColumnDef::new(Item::Title).string_len(200).not_null())
                .col(ColumnDef::new(Item::Body).text().not_null())
                .col(ColumnDef::new(Item::Done).boolean().not_null())
                .to_owned(),
        )
        .await
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.drop_table(Table::drop().table(Item::Table).to_owned()).await
    }
}
