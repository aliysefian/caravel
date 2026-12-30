[package]
name = "{{name}}"
version = "0.1.0"
edition = "2024"
publish = false

[dependencies]
caravel-admin = { path = "{{framework_path}}/crates/caravel-admin" }
caravel-cli = { path = "{{framework_path}}/crates/caravel-cli" }
caravel-http = { path = "{{framework_path}}/crates/caravel-http" }
caravel-orm = { path = "{{framework_path}}/crates/caravel-orm" }
caravel-rest = { path = "{{framework_path}}/crates/caravel-rest" }
caravel-web = { path = "{{framework_path}}/crates/caravel-web" }
axum = { version = "0.8", default-features = false }
serde = { version = "1", features = ["derive"] }
utoipa = { version = "6", default-features = false, features = ["macros"] }
async-trait = "0.1"
sea-orm = { version = "2.0", default-features = false, features = ["sqlx-sqlite", "sqlx-postgres", "runtime-tokio-rustls", "macros"] }
sea-orm-migration = { version = "2.0", default-features = false, features = ["sqlx-sqlite", "sqlx-postgres", "runtime-tokio-rustls"] }
tokio = { version = "1", features = ["rt-multi-thread", "macros"] }

[dev-dependencies]
tower = { version = "0.5", features = ["util"] }
