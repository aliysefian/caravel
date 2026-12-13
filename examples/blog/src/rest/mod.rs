//! The Post and Note REST APIs, laid out like a Django app:
//! `serializers` (DTOs), `permissions`, `services` (business rules), `views` (the resources and their
//! actions), `urls` (registration). The models are `crate::post` and `crate::note`; the admin registration is
//! `crate::admin_site`. REST and the admin read and write the same tables. Notes are the row-level
//! permissions demo (ADR-0020): owner-only rows in both APIs.

pub mod permissions;
pub mod serializers;
pub mod services;
pub mod urls;
pub mod views;
