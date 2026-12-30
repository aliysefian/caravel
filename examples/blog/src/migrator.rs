use sea_orm_migration::prelude::*;

mod m20260101_000001_create_post;
mod m20260104_000000_create_note;
mod m20261227_000000_create_comment;
mod m20261229_000000_add_post_files;

/// All migrations, in order. The admin's own tables come first; application
/// migrations are appended explicitly. Nothing is generated or diffed.
pub struct Migrator;

impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        let mut m = caravel_admin::migrations();
        m.push(Box::new(m20260101_000001_create_post::Migration));
        m.push(Box::new(m20260104_000000_create_note::Migration));
        m.push(Box::new(m20261227_000000_create_comment::Migration));
        m.push(Box::new(m20261229_000000_add_post_files::Migration));
        m
    }
}
