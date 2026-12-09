//! Generic views: the standard operations, one or a few at a time (DRF's `ListAPIView` & co.).
//!
//! Each is a [`ViewSet`] restricted to the operations of its name, so they share every rule (permissions,
//! scoping, validation, `If-Match`, audit, OpenAPI) with [`ViewSet::new`] (a `ModelViewSet`).

use sea_orm::DatabaseConnection;

use crate::viewset::{ModelResource, Operations, ViewSet};

macro_rules! generic_view {
    ($(#[$doc:meta])* $name:ident => $ops:expr) => {
        $(#[$doc])*
        pub struct $name;
        impl $name {
            pub const OPERATIONS: Operations = $ops;

            pub fn viewset<R: ModelResource>(resource: R, db: DatabaseConnection) -> ViewSet<R> {
                ViewSet::new(resource, db).operations(Self::OPERATIONS)
            }
        }
    };
}

generic_view!(
    /// `GET /{resource}`
    ListApiView => Operations::LIST
);
generic_view!(
    /// `POST /{resource}`
    CreateApiView => Operations::CREATE
);
generic_view!(
    /// `GET /{resource}/{id}`
    RetrieveApiView => Operations::RETRIEVE
);
generic_view!(
    /// `PUT` and `PATCH /{resource}/{id}`
    UpdateApiView => Operations::UPDATE.union(Operations::PARTIAL_UPDATE)
);
generic_view!(
    /// `DELETE /{resource}/{id}`
    DestroyApiView => Operations::DESTROY
);
generic_view!(
    /// `GET` and `POST /{resource}`
    ListCreateApiView => Operations::LIST.union(Operations::CREATE)
);
generic_view!(
    /// `GET`, `PUT`, `PATCH` and `DELETE /{resource}/{id}`
    RetrieveUpdateDestroyApiView =>
        Operations::RETRIEVE.union(Operations::UPDATE).union(Operations::PARTIAL_UPDATE).union(Operations::DESTROY)
);
