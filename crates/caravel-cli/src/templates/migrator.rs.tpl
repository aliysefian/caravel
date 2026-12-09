use sea_orm_migration::prelude::*;

mod m0001_create_note;

pub struct Migrator;

impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        let mut m = caravel_admin::migrations();
        m.push(Box::new(m0001_create_note::Migration));
        // `caravel startapp` prints what replaces the next comment line.
        // startapp:migration
        m
    }
}
