use sea_orm_migration::prelude::*;

/// Migrations for the identity tables (accounts, sessions, grants, groups, tokens, second factor).
/// Include them in the application's `MigratorTrait::migrations()` so that one
/// `migrate` command applies everything:
///
/// ```
/// # use sea_orm_migration::prelude::*;
/// # mod m20240101_create_post {
/// #     use sea_orm_migration::prelude::*;
/// #     #[derive(DeriveMigrationName)] pub struct Migration;
/// #     #[async_trait::async_trait] impl MigrationTrait for Migration {
/// #         async fn up(&self, _: &SchemaManager) -> Result<(), DbErr> { Ok(()) }
/// #     }
/// # }
/// fn migrations() -> Vec<Box<dyn MigrationTrait>> {
///     let mut m = caravel_auth::migrations();
///     m.push(Box::new(m20240101_create_post::Migration));
///     m
/// }
/// # assert_eq!(migrations().len(), caravel_auth::migrations().len() + 1);
/// ```
///
/// The applied names (`m2026…_caravel_admin_*`) are persisted in user
/// databases and must never change; `caravel_admin::migrations` re-exports
/// this function for projects that already call it.
pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(CreateAdminAuth),
        Box::new(PermissionsAndAudit),
        Box::new(Groups),
        Box::new(StaffFlag),
        Box::new(CreateAuthTokens),
        Box::new(PasswordResets),
        Box::new(Totp),
        Box::new(AccountEmail),
    ]
}

struct CreateAdminAuth;

// Explicit, stable name: it is recorded in users' databases, so it must never
// derive from a file or type name that could be refactored.
impl MigrationName for CreateAdminAuth {
    fn name(&self) -> &str {
        "m20260101_000000_caravel_admin_auth"
    }
}

#[derive(DeriveIden)]
enum AdminUsers {
    Table,
    Id,
    Username,
    PasswordHash,
    IsActive,
    CreatedAt,
}

#[derive(DeriveIden)]
enum AdminSessions {
    Table,
    Id,
    TokenHash,
    UserId,
    CsrfToken,
    CreatedAt,
    LastSeenAt,
    ExpiresAt,
}

#[async_trait::async_trait]
impl MigrationTrait for CreateAdminAuth {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.create_table(
            Table::create()
                .table(AdminUsers::Table)
                .col(ColumnDef::new(AdminUsers::Id).integer().not_null().auto_increment().primary_key())
                .col(ColumnDef::new(AdminUsers::Username).string_len(150).not_null().unique_key())
                .col(ColumnDef::new(AdminUsers::PasswordHash).text().not_null())
                .col(ColumnDef::new(AdminUsers::IsActive).boolean().not_null().default(true))
                .col(ColumnDef::new(AdminUsers::CreatedAt).big_integer().not_null())
                .to_owned(),
        )
        .await?;
        m.create_table(
            Table::create()
                .table(AdminSessions::Table)
                .col(ColumnDef::new(AdminSessions::Id).integer().not_null().auto_increment().primary_key())
                .col(ColumnDef::new(AdminSessions::TokenHash).string_len(64).not_null().unique_key())
                .col(ColumnDef::new(AdminSessions::UserId).integer().not_null())
                .col(ColumnDef::new(AdminSessions::CsrfToken).string_len(64).not_null())
                .col(ColumnDef::new(AdminSessions::CreatedAt).big_integer().not_null())
                .col(ColumnDef::new(AdminSessions::LastSeenAt).big_integer().not_null())
                .col(ColumnDef::new(AdminSessions::ExpiresAt).big_integer().not_null())
                .foreign_key(
                    ForeignKey::create()
                        .from(AdminSessions::Table, AdminSessions::UserId)
                        .to(AdminUsers::Table, AdminUsers::Id)
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .to_owned(),
        )
        .await
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.drop_table(Table::drop().table(AdminSessions::Table).to_owned()).await?;
        m.drop_table(Table::drop().table(AdminUsers::Table).to_owned()).await
    }
}

// ---- 2: superuser flag, per-model permissions, audit log -------------------------------

struct PermissionsAndAudit;

impl MigrationName for PermissionsAndAudit {
    fn name(&self) -> &str {
        "m20260102_000000_caravel_admin_permissions_audit"
    }
}

#[derive(DeriveIden)]
enum AdminPermissions {
    Table,
    Id,
    UserId,
    ModelSlug,
    Action,
}

#[derive(DeriveIden)]
enum AdminAuditLog {
    Table,
    Id,
    At,
    UserId,
    Username,
    Event,
    ModelSlug,
    RecordId,
    Detail,
}

#[async_trait::async_trait]
impl MigrationTrait for PermissionsAndAudit {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        // New column defaults to *false* (safe by default); every administrator that
        // exists before this migration was fully privileged, so keep them that way.
        m.alter_table(
            Table::alter()
                .table(AdminUsers::Table)
                .add_column(ColumnDef::new(IsSuperuser).boolean().not_null().default(false))
                .to_owned(),
        )
        .await?;
        m.get_connection().execute_unprepared("UPDATE admin_users SET is_superuser = TRUE").await?;

        m.create_table(
            Table::create()
                .table(AdminPermissions::Table)
                .col(ColumnDef::new(AdminPermissions::Id).integer().not_null().auto_increment().primary_key())
                .col(ColumnDef::new(AdminPermissions::UserId).integer().not_null())
                .col(ColumnDef::new(AdminPermissions::ModelSlug).string_len(100).not_null())
                .col(ColumnDef::new(AdminPermissions::Action).string_len(10).not_null())
                .foreign_key(
                    ForeignKey::create()
                        .from(AdminPermissions::Table, AdminPermissions::UserId)
                        .to(AdminUsers::Table, AdminUsers::Id)
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .index(
                    Index::create()
                        .col(AdminPermissions::UserId)
                        .col(AdminPermissions::ModelSlug)
                        .col(AdminPermissions::Action)
                        .unique(),
                )
                .to_owned(),
        )
        .await?;

        // No foreign key on user_id: audit rows must outlive the user they describe.
        m.create_table(
            Table::create()
                .table(AdminAuditLog::Table)
                .col(ColumnDef::new(AdminAuditLog::Id).integer().not_null().auto_increment().primary_key())
                .col(ColumnDef::new(AdminAuditLog::At).big_integer().not_null())
                .col(ColumnDef::new(AdminAuditLog::UserId).integer().null())
                .col(ColumnDef::new(AdminAuditLog::Username).string_len(150).not_null())
                .col(ColumnDef::new(AdminAuditLog::Event).string_len(40).not_null())
                .col(ColumnDef::new(AdminAuditLog::ModelSlug).string_len(100).null())
                .col(ColumnDef::new(AdminAuditLog::RecordId).big_integer().null())
                .col(ColumnDef::new(AdminAuditLog::Detail).text().null())
                .to_owned(),
        )
        .await
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.drop_table(Table::drop().table(AdminAuditLog::Table).to_owned()).await?;
        m.drop_table(Table::drop().table(AdminPermissions::Table).to_owned()).await?;
        m.get_connection()
            .execute_unprepared("ALTER TABLE admin_users DROP COLUMN is_superuser")
            .await
            .map(|_| ())
    }
}

#[derive(DeriveIden)]
struct IsSuperuser;

// ---- 3: groups (ADR-0020) ---------------------------------------------------------------------

struct Groups;

impl MigrationName for Groups {
    fn name(&self) -> &str {
        "m20260103_000000_caravel_admin_groups"
    }
}

#[derive(DeriveIden)]
enum AdminGroups {
    Table,
    Id,
    Name,
    CreatedAt,
}

#[derive(DeriveIden)]
enum AdminGroupPermissions {
    Table,
    Id,
    GroupId,
    ModelSlug,
    Action,
}

#[derive(DeriveIden)]
enum AdminUserGroups {
    Table,
    Id,
    UserId,
    GroupId,
}

#[async_trait::async_trait]
impl MigrationTrait for Groups {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.create_table(
            Table::create()
                .table(AdminGroups::Table)
                .col(ColumnDef::new(AdminGroups::Id).integer().not_null().auto_increment().primary_key())
                .col(ColumnDef::new(AdminGroups::Name).string_len(100).not_null().unique_key())
                .col(ColumnDef::new(AdminGroups::CreatedAt).big_integer().not_null())
                .to_owned(),
        )
        .await?;
        // Foreign keys are declared for PostgreSQL but not relied on: SQLite does not enforce
        // them unless a connection enables them, so deletes are explicit and transactional.
        m.create_table(
            Table::create()
                .table(AdminGroupPermissions::Table)
                .col(
                    ColumnDef::new(AdminGroupPermissions::Id)
                        .integer()
                        .not_null()
                        .auto_increment()
                        .primary_key(),
                )
                .col(ColumnDef::new(AdminGroupPermissions::GroupId).integer().not_null())
                .col(ColumnDef::new(AdminGroupPermissions::ModelSlug).string_len(100).not_null())
                .col(ColumnDef::new(AdminGroupPermissions::Action).string_len(10).not_null())
                .foreign_key(
                    ForeignKey::create()
                        .from(AdminGroupPermissions::Table, AdminGroupPermissions::GroupId)
                        .to(AdminGroups::Table, AdminGroups::Id)
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .index(
                    Index::create()
                        .col(AdminGroupPermissions::GroupId)
                        .col(AdminGroupPermissions::ModelSlug)
                        .col(AdminGroupPermissions::Action)
                        .unique(),
                )
                .to_owned(),
        )
        .await?;
        m.create_table(
            Table::create()
                .table(AdminUserGroups::Table)
                .col(ColumnDef::new(AdminUserGroups::Id).integer().not_null().auto_increment().primary_key())
                .col(ColumnDef::new(AdminUserGroups::UserId).integer().not_null())
                .col(ColumnDef::new(AdminUserGroups::GroupId).integer().not_null())
                .foreign_key(
                    ForeignKey::create()
                        .from(AdminUserGroups::Table, AdminUserGroups::UserId)
                        .to(AdminUsers::Table, AdminUsers::Id)
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .foreign_key(
                    ForeignKey::create()
                        .from(AdminUserGroups::Table, AdminUserGroups::GroupId)
                        .to(AdminGroups::Table, AdminGroups::Id)
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .index(Index::create().col(AdminUserGroups::UserId).col(AdminUserGroups::GroupId).unique())
                .to_owned(),
        )
        .await
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.drop_table(Table::drop().table(AdminUserGroups::Table).to_owned()).await?;
        m.drop_table(Table::drop().table(AdminGroupPermissions::Table).to_owned()).await?;
        m.drop_table(Table::drop().table(AdminGroups::Table).to_owned()).await
    }
}

// ---- 4: staff flag (ADR-0021) ---------------------------------------------------------------------

/// `is_staff` gates the `/admin/` surface: every account that exists before this
/// migration was applied is an admin account (there was no other kind), so the
/// column is added fail-closed (`NOT NULL DEFAULT false`) and existing rows are
/// explicitly backfilled to `true`.
struct StaffFlag;

impl MigrationName for StaffFlag {
    fn name(&self) -> &str {
        "m20260104_000000_caravel_admin_is_staff"
    }
}

#[derive(DeriveIden)]
struct IsStaff;

#[async_trait::async_trait]
impl MigrationTrait for StaffFlag {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.alter_table(
            Table::alter()
                .table(AdminUsers::Table)
                .add_column(ColumnDef::new(IsStaff).boolean().not_null().default(false))
                .to_owned(),
        )
        .await?;
        m.get_connection().execute_unprepared("UPDATE admin_users SET is_staff = TRUE").await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE admin_users DROP COLUMN is_staff")
            .await
            .map(|_| ())
    }
}

// ---- 5: bearer / API tokens (ADR-0021) ---------------------------------------------------------------------

/// Bearer tokens for REST clients and scripts. The secret itself is never
/// stored: only its 8-character lookup prefix and its SHA-256 (hex), with an
/// expiry and a revocation timestamp. The enum is named so that `Table`
/// snake-cases to the table name `auth_tokens` (DeriveIden maps the `Table`
/// variant to the enum's own name).
struct CreateAuthTokens;

impl MigrationName for CreateAuthTokens {
    fn name(&self) -> &str {
        "m20260105_000000_caravel_auth_tokens"
    }
}

#[derive(DeriveIden)]
enum AuthTokens {
    Table,
    Id,
    UserId,
    Name,
    Prefix,
    TokenHash,
    CreatedAt,
    ExpiresAt,
    LastUsedAt,
    RevokedAt,
}

#[async_trait::async_trait]
impl MigrationTrait for CreateAuthTokens {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.create_table(
            Table::create()
                .table(AuthTokens::Table)
                .col(ColumnDef::new(AuthTokens::Id).integer().not_null().auto_increment().primary_key())
                .col(ColumnDef::new(AuthTokens::UserId).integer().not_null())
                .col(ColumnDef::new(AuthTokens::Name).string_len(100).not_null())
                // The lookup hint, indexed and non-unique: collisions are
                // resolved by comparing hashes, never by the index alone.
                .col(ColumnDef::new(AuthTokens::Prefix).string_len(8).not_null())
                .col(ColumnDef::new(AuthTokens::TokenHash).string_len(64).not_null())
                .col(ColumnDef::new(AuthTokens::CreatedAt).big_integer().not_null())
                .col(ColumnDef::new(AuthTokens::ExpiresAt).big_integer().not_null())
                .col(ColumnDef::new(AuthTokens::LastUsedAt).big_integer().null())
                .col(ColumnDef::new(AuthTokens::RevokedAt).big_integer().null())
                .foreign_key(
                    ForeignKey::create()
                        .from(AuthTokens::Table, AuthTokens::UserId)
                        .to(AdminUsers::Table, AdminUsers::Id)
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .to_owned(),
        )
        .await?;

        // The lookup prefix is indexed but *not* unique: collisions are resolved by
        // comparing hashes, never by the index alone. A named, standalone index so
        // both backends render it (an unnamed non-unique index inlined into
        // CREATE TABLE is invalid SQLite).
        m.create_index(
            Index::create()
                .name("caravel_auth_tokens_prefix_idx")
                .table(AuthTokens::Table)
                .col(AuthTokens::Prefix)
                .to_owned(),
        )
        .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.drop_index(
            Index::drop().name("caravel_auth_tokens_prefix_idx").table(AuthTokens::Table).to_owned(),
        )
        .await?;
        m.drop_table(Table::drop().table(AuthTokens::Table).to_owned()).await
    }
}

struct PasswordResets;

// Explicit, stable name: it is recorded in users' databases, so it must never
// derive from a file or type name that could be refactored.
impl MigrationName for PasswordResets {
    fn name(&self) -> &str {
        "m20260106_000000_caravel_auth_password_resets"
    }
}

#[derive(DeriveIden)]
enum AuthPasswordResets {
    Table,
    Id,
    UserId,
    TokenHash,
    CreatedAt,
    ExpiresAt,
    UsedAt,
}

#[async_trait::async_trait]
impl MigrationTrait for PasswordResets {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.create_table(
            Table::create()
                .table(AuthPasswordResets::Table)
                .col(
                    ColumnDef::new(AuthPasswordResets::Id)
                        .integer()
                        .not_null()
                        .auto_increment()
                        .primary_key(),
                )
                .col(ColumnDef::new(AuthPasswordResets::UserId).integer().not_null())
                // The hash of the presented token is the lookup key: unique, so an
                // exchange resolves to (in practice) exactly one indexed row.
                .col(ColumnDef::new(AuthPasswordResets::TokenHash).string_len(64).not_null().unique_key())
                .col(ColumnDef::new(AuthPasswordResets::CreatedAt).big_integer().not_null())
                .col(ColumnDef::new(AuthPasswordResets::ExpiresAt).big_integer().not_null())
                .col(ColumnDef::new(AuthPasswordResets::UsedAt).big_integer().null())
                .foreign_key(
                    ForeignKey::create()
                        .from(AuthPasswordResets::Table, AuthPasswordResets::UserId)
                        .to(AdminUsers::Table, AdminUsers::Id)
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .to_owned(),
        )
        .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.drop_table(Table::drop().table(AuthPasswordResets::Table).to_owned()).await
    }
}

struct Totp;

// Explicit, stable name: it is recorded in users' databases, so it must never
// derive from a file or type name that could be refactored.
impl MigrationName for Totp {
    fn name(&self) -> &str {
        "m20260107_000000_caravel_auth_totp"
    }
}

#[derive(DeriveIden)]
enum AuthTotp {
    Table,
    UserId,
    Secret,
    CreatedAt,
    ConfirmedAt,
    LastStep,
}

#[derive(DeriveIden)]
enum AuthTotpRecoveryCodes {
    Table,
    Id,
    UserId,
    CodeHash,
    UsedAt,
}

#[derive(DeriveIden)]
enum AuthLoginChallenges {
    Table,
    Id,
    UserId,
    TokenHash,
    PasswordTag,
    CreatedAt,
    ExpiresAt,
}

#[async_trait::async_trait]
impl MigrationTrait for Totp {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        // One row per account: the primary key is the owner.
        m.create_table(
            Table::create()
                .table(AuthTotp::Table)
                .col(ColumnDef::new(AuthTotp::UserId).integer().not_null().primary_key())
                .col(ColumnDef::new(AuthTotp::Secret).string_len(64).not_null())
                .col(ColumnDef::new(AuthTotp::CreatedAt).big_integer().not_null())
                .col(ColumnDef::new(AuthTotp::ConfirmedAt).big_integer().null())
                .col(ColumnDef::new(AuthTotp::LastStep).big_integer().null())
                .foreign_key(
                    ForeignKey::create()
                        .from(AuthTotp::Table, AuthTotp::UserId)
                        .to(AdminUsers::Table, AdminUsers::Id)
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .to_owned(),
        )
        .await?;
        m.create_table(
            Table::create()
                .table(AuthTotpRecoveryCodes::Table)
                .col(
                    ColumnDef::new(AuthTotpRecoveryCodes::Id)
                        .integer()
                        .not_null()
                        .auto_increment()
                        .primary_key(),
                )
                .col(ColumnDef::new(AuthTotpRecoveryCodes::UserId).integer().not_null())
                .col(ColumnDef::new(AuthTotpRecoveryCodes::CodeHash).string_len(64).not_null())
                .col(ColumnDef::new(AuthTotpRecoveryCodes::UsedAt).big_integer().null())
                .foreign_key(
                    ForeignKey::create()
                        .from(AuthTotpRecoveryCodes::Table, AuthTotpRecoveryCodes::UserId)
                        .to(AdminUsers::Table, AdminUsers::Id)
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .index(
                    Index::create()
                        .col(AuthTotpRecoveryCodes::UserId)
                        .col(AuthTotpRecoveryCodes::CodeHash)
                        .unique(),
                )
                .to_owned(),
        )
        .await?;
        m.create_table(
            Table::create()
                .table(AuthLoginChallenges::Table)
                .col(
                    ColumnDef::new(AuthLoginChallenges::Id)
                        .integer()
                        .not_null()
                        .auto_increment()
                        .primary_key(),
                )
                .col(ColumnDef::new(AuthLoginChallenges::UserId).integer().not_null())
                .col(ColumnDef::new(AuthLoginChallenges::TokenHash).string_len(64).not_null().unique_key())
                .col(ColumnDef::new(AuthLoginChallenges::PasswordTag).string_len(64).not_null())
                .col(ColumnDef::new(AuthLoginChallenges::CreatedAt).big_integer().not_null())
                .col(ColumnDef::new(AuthLoginChallenges::ExpiresAt).big_integer().not_null())
                .foreign_key(
                    ForeignKey::create()
                        .from(AuthLoginChallenges::Table, AuthLoginChallenges::UserId)
                        .to(AdminUsers::Table, AdminUsers::Id)
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .to_owned(),
        )
        .await
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.drop_table(Table::drop().table(AuthLoginChallenges::Table).to_owned()).await?;
        m.drop_table(Table::drop().table(AuthTotpRecoveryCodes::Table).to_owned()).await?;
        m.drop_table(Table::drop().table(AuthTotp::Table).to_owned()).await
    }
}

// ---- 8: email address of an account -----------------------------------------------------

struct AccountEmail;

impl MigrationName for AccountEmail {
    fn name(&self) -> &str {
        "m20260108_000000_caravel_auth_account_email"
    }
}

#[derive(DeriveIden)]
enum AdminUsersEmail {
    #[sea_orm(iden = "admin_users")]
    Table,
    Email,
}

const EMAIL_INDEX: &str = "uq_admin_users_email";

#[async_trait::async_trait]
impl MigrationTrait for AccountEmail {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.alter_table(
            Table::alter()
                .table(AdminUsersEmail::Table)
                .add_column(ColumnDef::new(AdminUsersEmail::Email).string_len(254).null())
                .to_owned(),
        )
        .await?;
        // Both databases allow any number of accounts without an address.
        m.create_index(
            Index::create()
                .name(EMAIL_INDEX)
                .table(AdminUsersEmail::Table)
                .col(AdminUsersEmail::Email)
                .unique()
                .to_owned(),
        )
        .await
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.drop_index(Index::drop().name(EMAIL_INDEX).table(AdminUsersEmail::Table).to_owned()).await?;
        m.alter_table(
            Table::alter().table(AdminUsersEmail::Table).drop_column(AdminUsersEmail::Email).to_owned(),
        )
        .await
    }
}
