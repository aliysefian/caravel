//! The Post REST API, laid out like a Django app:
//! `serializers` (DTOs), `permissions`, `services` (business rules), `views` (the resource and its
//! `publish` action), `urls` (registration). The model is `crate::post`; the admin registration is
//! `crate::admin_site`. REST and the admin read and write the same `blog_posts` table.

pub mod permissions;
pub mod serializers;
pub mod services;
pub mod urls;
pub mod views;
