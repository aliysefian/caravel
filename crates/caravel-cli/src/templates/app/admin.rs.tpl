use caravel_admin::{AdminSite, RegisterError};
use caravel_orm::SeaAdapter;
use sea_orm::DatabaseConnection;

use super::models;

/// Expose the model in the admin. Nothing is exposed unless it is registered here.
pub fn register(site: AdminSite, db: DatabaseConnection) -> Result<AdminSite, RegisterError> {
    site.register(SeaAdapter::<models::Model>::new(db))
}
