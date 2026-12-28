// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Identities of CI jobs: signed tokens with which a job proves to another
//! service what it is. The instance's keys for them renew themselves
//! whenever someone needs them.

use slath_auth::identity::{self, SigningKey};
use slath_db::ci_identities::{self as db, Key};
use uuid::Uuid;

use crate::Services;
use crate::error::{Result, ServiceError};

const TABLE: &str = "ci_identity_keys";

/// A key that isn't stored yet.
struct NewKey {
    id: Uuid,
    public: serde_json::Value,
    private: slath_auth::crypto::Sealed,
}

impl Services {
    /// The public keys for checking identities, as JSON Web Keys.
    pub async fn identity_keys(&self) -> Result<Vec<serde_json::Value>> {
        let keys = self.current_identity_keys().await?;
        Ok(keys.into_iter().map(|key| key.public_key).collect())
    }

    /// Deletes all keys and makes a new one, for when someone else may know
    /// them. What they have signed isn't valid anymore once services read
    /// the list again.
    pub async fn replace_identity_keys(&self) -> Result<String> {
        let new = self.new_identity_key().await?;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        db::lock(&mut *tx).await?;
        let known: Vec<Uuid> = db::keys(&mut *tx).await?.iter().map(|key| key.id).collect();
        db::delete_keys(&mut *tx, &known).await?;
        let private = (new.private.ciphertext.as_slice(), &*new.private.key_id);
        db::add_key(&mut *tx, new.id, &new.public, private).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        Ok(new.id.to_string())
    }

    /// The keys there are, after a new one was made and old ones were
    /// deleted, if it's time for that.
    async fn current_identity_keys(&self) -> Result<Vec<Key>> {
        let keys = db::keys(&self.pool).await?;
        let duty = identity::duty(&made(&keys), now());
        let is_due = duty.is_new_due || !duty.is_over.is_empty();
        if !is_due || self.maintenance().is_on() {
            return Ok(keys);
        }
        match self.renew_identity_keys(duty.is_new_due).await {
            Ok(keys) => Ok(keys),
            // Those there are still work.
            Err(e) if !keys.is_empty() => {
                tracing::warn!(error = %e, "renewing the keys for identities of CI jobs failed");
                Ok(keys)
            }
            Err(e) => Err(e),
        }
    }

    async fn renew_identity_keys(&self, is_new_due: bool) -> Result<Vec<Key>> {
        let new = match is_new_due {
            true => Some(self.new_identity_key().await?),
            false => None,
        };
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        db::lock(&mut *tx).await?;
        // Someone else may have been faster.
        let keys = db::keys(&mut *tx).await?;
        let duty = identity::duty(&made(&keys), now());
        let is_over = duty.is_over.iter().filter_map(|at| keys.get(*at));
        let is_over: Vec<Uuid> = is_over.map(|key| key.id).collect();
        db::delete_keys(&mut *tx, &is_over).await?;
        if let (true, Some(new)) = (duty.is_new_due, new) {
            let private = (new.private.ciphertext.as_slice(), &*new.private.key_id);
            db::add_key(&mut *tx, new.id, &new.public, private).await?;
        }
        let keys = db::keys(&mut *tx).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        Ok(keys)
    }

    async fn new_identity_key(&self) -> Result<NewKey> {
        let private = tokio::task::spawn_blocking(identity::new_key).await;
        let private = private
            .map_err(ServiceError::internal)?
            .map_err(ServiceError::internal)?;
        let id = Uuid::now_v7();
        let name = id.to_string();
        let key = SigningKey::read(&name, &private).map_err(ServiceError::internal)?;
        let public = serde_json::to_value(key.public()).map_err(ServiceError::internal)?;
        let private = self.seal(private.expose(), TABLE, "value_enc", &name);
        Ok(NewKey {
            id,
            public,
            private: private.await?,
        })
    }
}

fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

fn made(keys: &[Key]) -> Vec<i64> {
    keys.iter()
        .map(|key| key.created_at.unix_timestamp())
        .collect()
}
