//! Optional second factor (M4-06): time-based one-time codes (RFC 6238), ten
//! single-use recovery codes, and the short-lived state between the password
//! and the code of a two-step login
//! ([ADR-0021](https://github.com/aliysefian/caravel/blob/main/docs/adr/0021-auth-crate.md)).
//!
//! This module owns the tables and the storage primitives; the endpoints, rate
//! limits and audit entries live in `caravel-admin`. Everything that may happen
//! only once is one conditional write, so it holds for concurrent requests and
//! for several server processes on one database:
//!
//! * a time step is accepted once per account, and never a step older than the
//!   last accepted one ([`claim_step`]);
//! * a recovery code is used once ([`claim_recovery_code`]);
//! * a login challenge is used once ([`claim_challenge`]).
//!
//! **The TOTP secret is stored in plaintext.** The server needs it to compute
//! codes, and the framework has no key management; whoever reads the database
//! can compute codes. Recovery codes and challenges are stored as SHA-256.

use sea_orm::entity::prelude::*;
use sea_orm::sea_query::{Expr, ExprTrait, OnConflict};
use sea_orm::{ActiveValue::Set, ConnectionTrait, EntityTrait, QueryFilter};

use crate::auth::{hash_token, now, user};

/// Length of a TOTP time step.
pub const STEP_SECS: i64 = 30;
/// Steps accepted before and after the current one, for clocks that differ.
pub const SKEW_STEPS: u16 = 1;
/// How long a started enrolment can be confirmed.
pub const ENROLMENT_TTL_SECS: i64 = 600;
/// How long the state between password and code lives.
pub const CHALLENGE_TTL_SECS: i64 = 300;
/// Recovery codes issued when the second factor is enabled.
pub const RECOVERY_CODES: usize = 10;

/// 160 bits, the length RFC 4226 recommends.
const SECRET_BYTES: usize = 20;
/// 80 bits: too many for an offline search of the unsalted hashes.
const RECOVERY_CODE_BYTES: usize = 10;
/// The unpadded base32 length of [`RECOVERY_CODE_BYTES`].
const RECOVERY_CODE_CHARS: usize = 16;
/// Longest client input that is looked at: a code with generous spacing.
const MAX_INPUT_BYTES: usize = 64;

/// A TOTP secret in base32. `Debug` never shows it, in the entity's `Model` and
/// `ActiveModel` included.
#[derive(Clone, PartialEq, Eq, DeriveValueType)]
pub struct TotpSecret(String);

impl std::fmt::Debug for TotpSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TotpSecret(..)")
    }
}

impl TotpSecret {
    /// # Panics
    /// If the OS RNG is unavailable; continuing without entropy would be unsafe.
    pub fn generate() -> Self {
        Self(random_base32::<SECRET_BYTES>())
    }

    /// The base32 form a user types into an authenticator app.
    pub fn as_base32(&self) -> &str {
        &self.0
    }

    /// The `otpauth://` URI authenticator apps read. It contains the secret.
    pub fn otpauth_uri(&self, issuer: &str, account: &str) -> String {
        // A colon separates issuer and account in the label, so neither may contain one.
        let issuer = percent_encode(&issuer.replace(':', " "));
        let account = percent_encode(&account.replace(':', " "));
        format!(
            "otpauth://totp/{issuer}:{account}?secret={}&issuer={issuer}&algorithm=SHA1&digits=6&period={STEP_SECS}",
            self.0
        )
    }

    /// The time step for which `code` is right, within [`SKEW_STEPS`] of `at` (Unix seconds). Spaces are ignored;
    /// anything but six digits matches nothing. The caller must still [`claim_step`] it.
    pub fn matching_step(&self, code: &str, at: i64) -> Option<i64> {
        let code = compact(code)?;
        let secret = totp_rs::Secret::try_from_base32(&self.0).ok()?;
        let totp = totp_rs::Builder::new()
            .with_algorithm(totp_rs::Algorithm::SHA1)
            .with_digits(6)
            .with_skew(SKEW_STEPS)
            .with_step_duration(STEP_SECS.unsigned_abs())
            .with_secret(secret)
            .build()
            .ok()?;
        totp.check(&code, u64::try_from(at).ok()?).and_then(|step| i64::try_from(step).ok())
    }
}

/// The second factor of an account: pending until `confirmed_at` is set.
pub mod enrolment {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "auth_totp")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub user_id: i32,
        pub secret: TotpSecret,
        pub created_at: i64,
        /// Set by the first valid code; until then the account logs in with the password alone.
        pub confirmed_at: Option<i64>,
        /// The newest accepted time step. Codes of this step and of older ones are refused.
        pub last_step: Option<i64>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

pub mod recovery_code {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "auth_totp_recovery_codes")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        pub user_id: i32,
        /// SHA-256 hex of the code in its normal form. The code itself is never stored.
        pub code_hash: String,
        pub used_at: Option<i64>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

/// A login whose password was right and whose code is still missing. It is not
/// a session: nothing but the second login step accepts it.
pub mod challenge {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "auth_login_challenges")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        pub user_id: i32,
        /// SHA-256 hex of the presented `cl_…` form.
        #[sea_orm(unique)]
        pub token_hash: String,
        /// SHA-256 hex of the password hash that was verified: a password change ends the challenge.
        pub password_tag: String,
        pub created_at: i64,
        pub expires_at: i64,
    }

    impl Model {
        /// Whether `user` may still finish this login: the same, active account with the same password.
        pub fn is_for(&self, user: &user::Model) -> bool {
            self.user_id == user.id && user.is_active && self.password_tag == hash_token(&user.password_hash)
        }
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

// ----- enrolment ------------------------------------------------------------

/// The account's enrolment, pending or active.
pub async fn find(db: &impl ConnectionTrait, user_id: i32) -> Result<Option<enrolment::Model>, DbErr> {
    enrolment::Entity::find_by_id(user_id).one(db).await
}

/// The account's second factor, if it is enabled.
pub async fn find_active(db: &impl ConnectionTrait, user_id: i32) -> Result<Option<enrolment::Model>, DbErr> {
    Ok(find(db, user_id).await?.filter(|e| e.confirmed_at.is_some()))
}

/// Start an enrolment with a new secret, replacing a pending one. `None` if the
/// second factor is already enabled: an active secret is never overwritten.
pub async fn begin_enrolment(
    db: &impl ConnectionTrait,
    user_id: i32,
) -> Result<Option<enrolment::Model>, DbErr> {
    use enrolment::{Column, Entity};
    let model = enrolment::Model {
        user_id,
        secret: TotpSecret::generate(),
        created_at: now(),
        confirmed_at: None,
        last_step: None,
    };
    let row = enrolment::ActiveModel {
        user_id: Set(user_id),
        secret: Set(model.secret.clone()),
        created_at: Set(model.created_at),
        confirmed_at: Set(None),
        last_step: Set(None),
    };
    let written = Entity::insert(row)
        .on_conflict(
            OnConflict::column(Column::UserId)
                .update_columns([Column::Secret, Column::CreatedAt])
                .action_and_where(Expr::col((Entity, Column::ConfirmedAt)).is_null())
                .to_owned(),
        )
        .exec_without_returning(db)
        .await?;
    Ok((written == 1).then_some(model))
}

/// Enable a pending enrolment whose code was valid for `step`, and issue its
/// recovery codes: they exist in clear only in this return value. `None` if the
/// enrolment was replaced, enabled, removed or expired in the meantime. Run it
/// in a transaction.
pub async fn activate(
    db: &impl ConnectionTrait,
    pending: &enrolment::Model,
    step: i64,
) -> Result<Option<Vec<String>>, DbErr> {
    use enrolment::Column;
    let t = now();
    let updated = enrolment::Entity::update_many()
        .filter(Column::UserId.eq(pending.user_id))
        .filter(Column::Secret.eq(pending.secret.clone()))
        .filter(Column::ConfirmedAt.is_null())
        .filter(Column::CreatedAt.gt(t - ENROLMENT_TTL_SECS))
        .col_expr(Column::ConfirmedAt, Expr::value(t))
        .col_expr(Column::LastStep, Expr::value(step))
        .exec(db)
        .await?;
    if updated.rows_affected != 1 {
        return Ok(None);
    }
    delete_recovery_codes(db, pending.user_id).await?;
    let codes: Vec<String> = (0..RECOVERY_CODES).map(|_| random_base32::<RECOVERY_CODE_BYTES>()).collect();
    recovery_code::Entity::insert_many(codes.iter().map(|code| recovery_code::ActiveModel {
        user_id: Set(pending.user_id),
        code_hash: Set(hash_token(code)),
        ..Default::default()
    }))
    .exec_without_returning(db)
    .await?;
    Ok(Some(codes.iter().map(|c| grouped(c)).collect()))
}

/// Remove the account's second factor with its recovery codes and unfinished
/// logins. `false` if it was not enabled (a pending enrolment is left alone).
/// Run it in a transaction.
pub async fn remove(db: &impl ConnectionTrait, user_id: i32) -> Result<bool, DbErr> {
    let deleted = enrolment::Entity::delete_many()
        .filter(enrolment::Column::UserId.eq(user_id))
        .filter(enrolment::Column::ConfirmedAt.is_not_null())
        .exec(db)
        .await?;
    if deleted.rows_affected == 0 {
        return Ok(false);
    }
    delete_recovery_codes(db, user_id).await?;
    end_challenges(db, user_id).await?;
    Ok(true)
}

// ----- codes ----------------------------------------------------------------

/// Accept `step` for this enrolment, once: `false` if the same or a newer step
/// was accepted before, or the second factor was removed or replaced.
pub async fn claim_step(
    db: &impl ConnectionTrait,
    enrolled: &enrolment::Model,
    step: i64,
) -> Result<bool, DbErr> {
    use enrolment::Column;
    let updated = enrolment::Entity::update_many()
        .filter(Column::UserId.eq(enrolled.user_id))
        .filter(Column::Secret.eq(enrolled.secret.clone()))
        .filter(Column::ConfirmedAt.is_not_null())
        .filter(Column::LastStep.is_null().or(Column::LastStep.lt(step)))
        .col_expr(Column::LastStep, Expr::value(step))
        .exec(db)
        .await?;
    Ok(updated.rows_affected == 1)
}

/// Use up a recovery code. Case, spaces and hyphens do not matter. `false` for
/// anything that is not an unused code of this account.
pub async fn claim_recovery_code(db: &impl ConnectionTrait, user_id: i32, code: &str) -> Result<bool, DbErr> {
    use recovery_code::Column;
    let Some(code) = compact(code).map(|c| c.replace('-', "").to_ascii_uppercase()) else {
        return Ok(false);
    };
    if code.len() != RECOVERY_CODE_CHARS {
        return Ok(false);
    }
    let updated = recovery_code::Entity::update_many()
        .filter(Column::UserId.eq(user_id))
        .filter(Column::CodeHash.eq(hash_token(&code)))
        .filter(Column::UsedAt.is_null())
        .col_expr(Column::UsedAt, Expr::value(now()))
        .exec(db)
        .await?;
    Ok(updated.rows_affected == 1)
}

pub async fn unused_recovery_codes(db: &impl ConnectionTrait, user_id: i32) -> Result<u64, DbErr> {
    recovery_code::Entity::find()
        .filter(recovery_code::Column::UserId.eq(user_id))
        .filter(recovery_code::Column::UsedAt.is_null())
        .count(db)
        .await
}

async fn delete_recovery_codes(db: &impl ConnectionTrait, user_id: i32) -> Result<(), DbErr> {
    recovery_code::Entity::delete_many()
        .filter(recovery_code::Column::UserId.eq(user_id))
        .exec(db)
        .await
        .map(|_| ())
}

// ----- the state between password and code ------------------------------------

/// Remember that `user`'s password was just verified. Returns the presented
/// token (`cl_<secret>`), which exists in clear only here.
pub async fn create_challenge(db: &impl ConnectionTrait, user: &user::Model) -> Result<String, DbErr> {
    use challenge::Column;
    let t = now();
    // Opportunistic cleanup, as for sessions.
    challenge::Entity::delete_many().filter(Column::ExpiresAt.lte(t)).exec(db).await?;
    let presented = format!("cl_{}", crate::tokens::generate_secret());
    challenge::ActiveModel {
        user_id: Set(user.id),
        token_hash: Set(hash_token(&presented)),
        password_tag: Set(hash_token(&user.password_hash)),
        created_at: Set(t),
        expires_at: Set(t + CHALLENGE_TTL_SECS),
        ..Default::default()
    }
    .insert(db)
    .await?;
    Ok(presented)
}

/// The unexpired challenge a presented token belongs to.
pub async fn find_challenge(
    db: &impl ConnectionTrait,
    presented: &str,
) -> Result<Option<challenge::Model>, DbErr> {
    challenge::Entity::find()
        .filter(challenge::Column::TokenHash.eq(hash_token(presented)))
        .filter(challenge::Column::ExpiresAt.gt(now()))
        .one(db)
        .await
}

/// Use up a challenge: of concurrent calls exactly one gets `true`. In a
/// transaction that is rolled back (a wrong code), the challenge stays usable.
pub async fn claim_challenge(db: &impl ConnectionTrait, id: i32) -> Result<bool, DbErr> {
    let deleted = challenge::Entity::delete_many()
        .filter(challenge::Column::Id.eq(id))
        .filter(challenge::Column::ExpiresAt.gt(now()))
        .exec(db)
        .await?;
    Ok(deleted.rows_affected == 1)
}

/// End every unfinished login of an account, e.g. when it is deactivated.
pub async fn end_challenges(db: &impl ConnectionTrait, user_id: i32) -> Result<(), DbErr> {
    challenge::Entity::delete_many().filter(challenge::Column::UserId.eq(user_id)).exec(db).await.map(|_| ())
}

// ----- text -----------------------------------------------------------------

fn random_base32<const N: usize>() -> String {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).expect("OS random number generator unavailable");
    totp_rs::Secret::from(bytes.to_vec()).to_base32()
}

/// `ABCDEFGHIJKLMNOP` as `ABCD-EFGH-IJKL-MNOP`.
fn grouped(code: &str) -> String {
    let mut out = String::with_capacity(code.len() + code.len() / 4);
    for (i, c) in code.chars().enumerate() {
        if i > 0 && i % 4 == 0 {
            out.push('-');
        }
        out.push(c);
    }
    out
}

/// Client input without whitespace; `None` if it is longer than any code.
fn compact(input: &str) -> Option<String> {
    (input.len() <= MAX_INPUT_BYTES).then(|| input.split_whitespace().collect())
}

/// Everything but RFC 3986 unreserved characters, byte by byte.
fn percent_encode(s: &str) -> String {
    use std::fmt::Write;
    s.bytes().fold(String::with_capacity(s.len()), |mut out, b| {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "12345678901234567890", the SHA-1 secret of RFC 6238 appendix B.
    fn rfc_secret() -> TotpSecret {
        TotpSecret("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".into())
    }

    #[test]
    fn rfc_6238_vectors() {
        // The RFC lists eight digits; six-digit codes are their last six.
        for (at, code) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
            (20_000_000_000, "353130"),
        ] {
            assert_eq!(rfc_secret().matching_step(code, at), Some(at / STEP_SECS), "{code} at {at}");
        }
    }

    #[test]
    fn one_step_of_skew_and_no_more() {
        let step = 1_111_111_111 / STEP_SECS;
        for (offset, accepted) in [(-2, false), (-1, true), (0, true), (1, true), (2, false)] {
            let found = rfc_secret().matching_step("050471", (step + offset) * STEP_SECS);
            // The step of the code, not of the clock: that is what gets marked as used.
            assert_eq!(found, accepted.then_some(step), "offset {offset}");
        }
    }

    #[test]
    fn malformed_codes_match_nothing() {
        let at = 1_111_111_111;
        assert!(rfc_secret().matching_step(" 050 471\n", at).is_some(), "spacing is not an error");
        let huge = "0".repeat(1_000_000);
        for bad in [
            "",
            "05047",
            "0504711",
            "+50471",
            "-50471",
            "0x0471",
            "05047a",
            "٠٥٠٤٧١",
            "050471\0",
            "14050471",
            huge.as_str(),
        ] {
            assert_eq!(rfc_secret().matching_step(bad, at), None, "{:?}", bad.get(..20).unwrap_or(bad));
        }
        assert_eq!(rfc_secret().matching_step("050471", -1), None, "a clock before 1970");
        assert_eq!(TotpSecret("not base32!".into()).matching_step("050471", at), None);
    }

    #[test]
    fn secrets_are_160_bits_unique_and_never_in_debug_output() {
        let (a, b) = (TotpSecret::generate(), TotpSecret::generate());
        assert_eq!(a.as_base32().len(), 32);
        assert_ne!(a, b);
        let model = enrolment::Model {
            user_id: 1,
            secret: a.clone(),
            created_at: 0,
            confirmed_at: None,
            last_step: None,
        };
        let active: enrolment::ActiveModel = model.clone().into();
        for shown in [format!("{a:?}"), format!("{model:?}"), format!("{active:?}")] {
            assert!(!shown.contains(a.as_base32()), "{shown}");
        }
    }

    #[test]
    fn the_uri_is_escaped() {
        let uri = rfc_secret().otpauth_uri("My: site & co", "a+b@example.com");
        assert_eq!(
            uri,
            "otpauth://totp/My%20%20site%20%26%20co:a%2Bb%40example.com\
             ?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=My%20%20site%20%26%20co\
             &algorithm=SHA1&digits=6&period=30"
        );
    }

    #[test]
    fn recovery_codes_are_grouped() {
        assert_eq!(random_base32::<RECOVERY_CODE_BYTES>().len(), RECOVERY_CODE_CHARS);
        assert_eq!(grouped("ABCDEFGHIJKLMNOP"), "ABCD-EFGH-IJKL-MNOP");
    }
}
