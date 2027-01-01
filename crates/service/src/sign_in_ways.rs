// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What an account can sign in with. The last way stays: an account made
//! through a sign-in provider has no password, so unlinking its only
//! provider or removing its only passkey would lock its owner out. A
//! password reset by email doesn't count, since an instance may have no
//! email.

use slath_core::ids::UserId;

use crate::error::{Result, ServiceError};
use crate::sessions::Session;
use crate::{Services, oidc::LinkedIdentity};

/// The ways to sign in to one account that work on their own.
pub struct SignInWays {
    password: bool,
    /// `(issuer, subject)` at providers that are still configured.
    identities: Vec<(String, String)>,
    /// Passkeys that sign in without a username.
    passkeys: Vec<uuid::Uuid>,
}

impl SignInWays {
    /// Whether nothing would be left to sign in with after unlinking `i`.
    #[must_use]
    pub fn needs_identity(&self, i: &LinkedIdentity) -> bool {
        self.last_identity(&i.issuer, &i.subject)
    }

    fn last_identity(&self, issuer: &str, subject: &str) -> bool {
        !self.password
            && self.passkeys.is_empty()
            && !self
                .identities
                .iter()
                .any(|(i, s)| (i.as_str(), s.as_str()) != (issuer, subject))
    }

    /// Whether nothing would be left to sign in with after removing the
    /// passkey `id`.
    #[must_use]
    pub fn needs_passkey(&self, id: uuid::Uuid) -> bool {
        !self.password && self.identities.is_empty() && !self.passkeys.iter().any(|p| *p != id)
    }
}

/// Whether the browser said, when the passkey was made, that it can be
/// found without a username. A security key may only be good for the second
/// step, and not every browser says; then it doesn't count.
fn signs_in_alone(passkey: &serde_json::Value) -> bool {
    passkey
        .pointer("/cred/extensions/cred_props/Unsigned/rk")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

impl Services {
    /// What `session`'s account can sign in with.
    pub async fn sign_in_ways(&self, session: &Session) -> Result<SignInWays> {
        let mut conn = self.pool.acquire().await.map_err(ServiceError::internal)?;
        self.ways_of(&mut conn, session.user_id()).await
    }

    /// The providers, as `(key, display name)`, that confirm a sensitive
    /// action for an account without a password: signing in again counts.
    /// `None` if it has a password to confirm with.
    pub async fn confirming_providers(
        &self,
        session: &Session,
    ) -> Result<Option<Vec<(String, String)>>> {
        let ways = self.sign_in_ways(session).await?;
        if ways.password {
            return Ok(None);
        }
        let linked = |issuer: &str| ways.identities.iter().any(|(i, _)| i == issuer);
        let providers = self.config.auth.oidc.iter().filter(|p| linked(&p.issuer));
        Ok(Some(
            providers
                .map(|p| (p.key.clone(), p.display_name.clone()))
                .collect(),
        ))
    }

    async fn ways_of(&self, conn: &mut sqlx::PgConnection, user: UserId) -> Result<SignInWays> {
        let configured = |issuer: &str| self.config.auth.oidc.iter().any(|p| p.issuer == issuer);
        Ok(SignInWays {
            password: slath_db::users::password_hash(&mut *conn, user)
                .await?
                .is_some(),
            identities: slath_db::oidc::identities(&mut *conn, user)
                .await?
                .into_iter()
                .filter(|i| configured(&i.issuer))
                .map(|i| (i.issuer, i.subject))
                .collect(),
            passkeys: if self.passkeys_available() {
                slath_db::mfa::passkeys(&mut *conn, user)
                    .await?
                    .into_iter()
                    .filter(|p| signs_in_alone(&p.passkey))
                    .map(|p| p.id)
                    .collect()
            } else {
                Vec::new()
            },
        })
    }

    /// Unlinks an identity unless it's the last way to sign in. One
    /// transaction that holds the account, so of two removals at the same
    /// moment the second sees what the first left.
    pub(crate) async fn unlink_unless_last(
        &self,
        user: UserId,
        issuer: &str,
        subject: &str,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        slath_db::users::lock(&mut *tx, user).await?;
        let ways = self.ways_of(&mut tx, user).await?;
        if !slath_db::oidc::unlink(&mut *tx, user, issuer, subject).await? {
            return Err(ServiceError::NotFound);
        }
        if ways.last_identity(issuer, subject) {
            return Err(ServiceError::conflict(
                "You might not be able to sign in without this provider. Set a password first, then unlink it."
                    .to_owned(),
            ));
        }
        tx.commit().await.map_err(ServiceError::internal)
    }

    /// Removes a passkey unless it's the last way to sign in; see
    /// [`Self::unlink_unless_last`].
    pub(crate) async fn delete_passkey_unless_last(
        &self,
        user: UserId,
        id: uuid::Uuid,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        slath_db::users::lock(&mut *tx, user).await?;
        let ways = self.ways_of(&mut tx, user).await?;
        if !slath_db::mfa::delete_passkey(&mut *tx, user, id).await? {
            return Err(ServiceError::NotFound);
        }
        if ways.needs_passkey(id) {
            return Err(ServiceError::conflict(
                "You might not be able to sign in without this passkey. Set a password first, then remove it."
                    .to_owned(),
            ));
        }
        tx.commit().await.map_err(ServiceError::internal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_passkey_known_to_work_alone_counts() {
        let key = |props: serde_json::Value| serde_json::json!({"cred": {"extensions": {"cred_props": props}}});
        assert!(signs_in_alone(&key(
            serde_json::json!({"Unsigned": {"rk": true}})
        )));
        for other in [
            serde_json::json!({"Unsigned": {"rk": false}}),
            serde_json::json!({"Unsigned": {"rk": null}}),
            serde_json::json!("Ignored"),
            serde_json::Value::Null,
        ] {
            assert!(!signs_in_alone(&key(other)));
        }
    }

    #[test]
    fn the_last_way_is_needed() {
        let (a, b) = (uuid::Uuid::from_u128(1), uuid::Uuid::from_u128(2));
        let ways = |password, identities: &[&str], passkeys: &[uuid::Uuid]| SignInWays {
            password,
            identities: identities
                .iter()
                .map(|s| ("https://id.example.org".to_owned(), (*s).to_owned()))
                .collect(),
            passkeys: passkeys.to_vec(),
        };
        let last = |w: &SignInWays, s| w.last_identity("https://id.example.org", s);
        assert!(last(&ways(false, &["x"], &[]), "x"));
        assert!(!last(&ways(true, &["x"], &[]), "x"));
        assert!(!last(&ways(false, &["x", "y"], &[]), "x"));
        assert!(!last(&ways(false, &["x"], &[a]), "x"));
        assert!(ways(false, &[], &[a]).needs_passkey(a));
        assert!(!ways(true, &[], &[a]).needs_passkey(a));
        assert!(!ways(false, &["x"], &[a]).needs_passkey(a));
        assert!(!ways(false, &[], &[a, b]).needs_passkey(a));
        // Nothing counts: whatever is there may be all that works.
        assert!(last(&ways(false, &[], &[]), "x"));
        assert!(ways(false, &[], &[]).needs_passkey(a));
    }
}
