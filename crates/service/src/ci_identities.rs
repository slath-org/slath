// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Identities of CI jobs: signed tokens with which a job proves to another
//! service what it is. The instance's keys for them renew themselves
//! whenever someone needs them.

use serde::Serialize;
use slath_auth::identity::{self, SigningKey};
use slath_auth::token::{self, CredentialKind};
use slath_core::Secret;
use slath_db::ci_identities::{self as db, Job, Key};
use slath_db::ci_tasks::Assigned;
use slath_runner_protocol as protocol;
use uuid::Uuid;

use crate::Services;
use crate::bot_workflows;
use crate::error::{FieldError, Result, ServiceError};

const TABLE: &str = "ci_identity_keys";

/// Where a job asks for an identity.
pub const PATH: &str = "/api/runner/v1/identity";

/// In seconds. A job that needs one later asks again.
const LIFETIME: i64 = 5 * 60;

const LONGEST_AUDIENCE: usize = 255;

const REFUSED: &str = "This job asks for an identity (`id-token: write`). Only code that people with write access have pushed gets one, so steps that need it fail.";

/// What an identity says. The names are those of GitHub, so that rules
/// written for it need only another issuer.
#[derive(Serialize)]
struct Claims<'a> {
    iss: &'a str,
    sub: String,
    aud: &'a str,
    iat: i64,
    nbf: i64,
    exp: i64,
    jti: Uuid,
    repository: &'a str,
    repository_id: Uuid,
    repository_owner: &'a str,
    repository_owner_id: Uuid,
    repository_visibility: &'a str,
    r#ref: &'a str,
    ref_type: &'a str,
    sha: &'a str,
    head_ref: &'a str,
    base_ref: &'a str,
    event_name: &'a str,
    workflow: &'a str,
    workflow_ref: &'a str,
    workflow_sha: &'a str,
    job_workflow_ref: &'a str,
    job_workflow_sha: &'a str,
    run_id: Uuid,
    // Numbers are texts, as on GitHub.
    run_number: String,
    run_attempt: String,
    run_url: String,
    job: &'a str,
    job_id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    actor: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    actor_id: Option<Uuid>,
    trust: &'a str,
    runner_environment: &'a str,
}

/// The names of [`Claims`], for whoever sets up a service.
pub const CLAIMS: &[&str] = &[
    "iss",
    "sub",
    "aud",
    "iat",
    "nbf",
    "exp",
    "jti",
    "repository",
    "repository_id",
    "repository_owner",
    "repository_owner_id",
    "repository_visibility",
    "ref",
    "ref_type",
    "sha",
    "head_ref",
    "base_ref",
    "event_name",
    "workflow",
    "workflow_ref",
    "workflow_sha",
    "job_workflow_ref",
    "job_workflow_sha",
    "run_id",
    "run_number",
    "run_attempt",
    "run_url",
    "job",
    "job_id",
    "actor",
    "actor_id",
    "trust",
    "runner_environment",
];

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

    /// How a job that a runner takes now can ask for identities, or why it
    /// can't. Nothing if its workflow doesn't want that.
    ///
    /// Bots' code gets none, also where the repository trusts it with
    /// secrets: those are chosen for a purpose, but an identity opens
    /// whatever trusts the repository.
    pub(crate) async fn way_to_identities(
        &self,
        tx: &mut sqlx::PgConnection,
        id: Uuid,
        job: &Assigned,
    ) -> Result<Option<protocol::Identity>> {
        if !job.wants_identity {
            return Ok(None);
        }
        if job.trust != "trusted" || !job.is_of_people {
            let why = REFUSED.to_owned();
            return Ok(Some(protocol::Identity::Refused { why }));
        }
        let token = token::new_credential(CredentialKind::IdentityRequest);
        let token = token.map_err(ServiceError::internal)?;
        db::allow(tx, id, &token::storage_hash(token.expose())).await?;
        Ok(Some(protocol::Identity::Given {
            // Clients add `&audience=…` without looking for a `?`.
            url: format!("{}{PATH}?v=1", self.config.server.public_url.origin()),
            token: protocol::Secret::new(token.expose().as_str()),
        }))
    }

    /// A signed identity for the job that asks with this token, for a
    /// service that knows itself as `audience`. Nothing if the token isn't
    /// valid (anymore).
    pub async fn give_identity(
        &self,
        token: &str,
        audience: Option<&str>,
    ) -> Result<Option<Secret<String>>> {
        if token::token_kind(token) != Some(CredentialKind::IdentityRequest) {
            return Ok(None);
        }
        let hash = token::storage_hash(token);
        let Some(job) = db::asking(&self.pool, &hash).await? else {
            return Ok(None);
        };
        let issuer = self.config.server.public_url.origin();
        let owner = format!("{issuer}/{}", job.owner);
        let audience = audience.unwrap_or(&owner);
        let is_visible = audience.bytes().all(|b| b.is_ascii_graphic());
        if audience.is_empty() || audience.len() > LONGEST_AUDIENCE || !is_visible {
            let why = format!("Use 1 to {LONGEST_AUDIENCE} visible ASCII characters.");
            let error = FieldError::new("audience", "invalid", why);
            return Err(ServiceError::Invalid(vec![error]));
        }
        // An agent reads what others have written. Whatever that talks it
        // into, it can't sign in elsewhere as the repository.
        if job.is_on_order && !audience.starts_with(bot_workflows::AUDIENCE) {
            let why = "This job works on a work order, so it only gets identities for claiming.";
            return Err(ServiceError::invalid("audience", "work_order", why));
        }
        // It's written down whom it's for.
        if self.maintenance().is_on() {
            return Err(ServiceError::Unavailable);
        }
        let key = self.identity_signer().await?;
        let id = Uuid::now_v7();
        let most = self.config.limits.ci_identities_per_job;
        if !db::keep(&self.pool, (id, job.id), audience, i64::from(most)).await? {
            let why = format!("This job has got {most} identities, and one job gets no more.");
            return Err(ServiceError::Invalid(vec![FieldError::new(
                "audience", "limit", why,
            )]));
        }
        let signed = sign(&key, &job, (issuer, audience), (id, now()));
        signed.map(Some)
    }

    /// The key that signs now.
    pub(crate) async fn identity_signer(&self) -> Result<SigningKey> {
        let keys = self.current_identity_keys().await?;
        let signs = identity::duty(&made(&keys), now()).signs;
        let Some(key) = signs.and_then(|at| keys.get(at)) else {
            return Err(ServiceError::Internal("there is no key".to_owned()));
        };
        let private = db::private_key(&self.pool, key.id).await?;
        let (value, key_id) = private.ok_or_else(|| {
            // Someone has replaced the keys just now.
            ServiceError::Internal("the key is gone".to_owned())
        })?;
        let id = key.id.to_string();
        let private = self.open(&value, &key_id, TABLE, "value_enc", &id)?;
        SigningKey::read(&id, &private).map_err(ServiceError::internal)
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

fn sign(
    key: &SigningKey,
    job: &Job,
    (issuer, audience): (&str, &str),
    (id, now): (Uuid, i64),
) -> Result<Secret<String>> {
    // Names of refs can have any bytes. Something similar in its place could
    // be the name of another one.
    let Ok(full_ref) = str::from_utf8(&job.ref_name) else {
        let why = "The name of the branch or tag isn't UTF-8.";
        let error = FieldError::new("ref", "invalid", why);
        return Err(ServiceError::Invalid(vec![error]));
    };
    let (owner, repo) = (&job.owner, &job.repo);
    let repository = format!("{owner}/{repo}");
    // A name that's given up can belong to someone else later, an ID can't.
    let place = format!("repo:{owner}@{}/{repo}@{}", job.owner_id, job.repo_id);
    let subject = match job.is_of_merge_request {
        true => format!("{place}:pull_request"),
        false => format!("{place}:ref:{full_ref}"),
    };
    let workflow = format!("{repository}/{}@{full_ref}", job.workflow_path);
    let github = |name: &str| job.github[name].as_str().unwrap_or_default();
    let claims = Claims {
        iss: issuer,
        sub: subject,
        aud: audience,
        iat: now,
        nbf: now,
        exp: now + LIFETIME,
        jti: id,
        repository: &repository,
        repository_id: job.repo_id,
        repository_owner: owner,
        repository_owner_id: job.owner_id,
        repository_visibility: &job.visibility,
        r#ref: full_ref,
        ref_type: github("ref_type"),
        sha: &job.commit_oid,
        head_ref: github("head_ref"),
        base_ref: github("base_ref"),
        event_name: github("event_name"),
        workflow: &job.workflow_name,
        workflow_ref: &workflow,
        workflow_sha: &job.commit_oid,
        // There are no reusable workflows, so it's always the same one.
        job_workflow_ref: &workflow,
        job_workflow_sha: &job.commit_oid,
        run_id: job.run_id,
        run_number: job.run_number.to_string(),
        run_attempt: job.run_attempt.to_string(),
        run_url: format!("{issuer}/{repository}/runs/{}", job.run_number),
        job: &job.key,
        job_id: job.id,
        actor: job.actor.as_deref(),
        actor_id: job.actor_id,
        trust: "trusted",
        runner_environment: "self-hosted",
    };
    key.sign(&claims).map_err(ServiceError::internal)
}

fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

fn made(keys: &[Key]) -> Vec<i64> {
    keys.iter()
        .map(|key| key.created_at.unix_timestamp())
        .collect()
}
