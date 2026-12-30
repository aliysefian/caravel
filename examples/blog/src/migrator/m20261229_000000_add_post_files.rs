use sea_orm_migration::prelude::*;

// Migration name is the module name (`m20261229_000000_add_post_files`): explicit
// and stable, like every other migration in this project.
#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum BlogPosts {
    Table,
    Cover,
    Attachment,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        // One column per statement: SQLite does not take more.
        for column in [BlogPosts::Cover, BlogPosts::Attachment] {
            m.alter_table(
                Table::alter()
                    .table(BlogPosts::Table)
                    // The length of a storage key (`#[admin(image)]`, `#[admin(file)]`).
                    .add_column(ColumnDef::new(column).string_len(200).null())
                    .to_owned(),
            )
            .await?;
        }
        Ok(())
    }

    /// The files themselves stay in the media directory.
    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        for column in [BlogPosts::Attachment, BlogPosts::Cover] {
            m.alter_table(Table::alter().table(BlogPosts::Table).drop_column(column).to_owned()).await?;
        }
        Ok(())
    }
}
