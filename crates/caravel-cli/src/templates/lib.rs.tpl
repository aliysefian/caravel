pub mod migrator;
pub mod note;

use caravel_admin::{AdminConfig, AdminSite};
use caravel_orm::SeaAdapter;
use sea_orm::DatabaseConnection;

pub struct App;

impl caravel_cli::Project for App {
    type Migrator = migrator::Migrator;

    fn admin_site(db: DatabaseConnection, config: AdminConfig) -> AdminSite {
        // Only models registered here appear in the admin.
        AdminSite::new(db.clone(), config)
            .register(SeaAdapter::<note::Model>::new(db))
            .expect("unique slugs")
    }
}
