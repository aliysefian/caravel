use sea_orm_migration::prelude::*;

mod m20260101_000001_create_post;

/// All migrations, in order. The admin's own tables come first; application
/// migrations are appended explicitly. Nothing is generated or diffed.
pub struct Migrator;

impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        let mut m = caravel_admin::migrations();
        m.push(Box::new(m20260101_000001_create_post::Migration));
        m
    }
}
