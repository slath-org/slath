// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Caches: what CI jobs keep for jobs of later runs. Whose entries a job
//! can read and where its own go follows from its run alone.

use slath_core::authz::{Action, Subject};
use slath_db::ci_caches::{self as db, Entry, Place};
use slath_db::runners::Runner;
use slath_runner_protocol as protocol;
use slath_runner_protocol::{Find, MAX_RESTORE_KEYS, Save, Saved, problem_with_key};
use uuid::Uuid;

use crate::Services;
use crate::audit::Target;
use crate::blobs::{BlobStore as _, BlobWriter, Staged, valid_sha256};
use crate::ci_files::Kind;
use crate::error::{Result, ServiceError};

impl Services {
    /// The caches of a repository, the last used first, and whether there
    /// are more. Only for those who can also delete them.
    pub async fn ci_caches(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        (offset, limit): (usize, usize),
    ) -> Result<(Vec<Entry>, bool)> {
        let a = self
            .repo_access(subject, ns, repo, Action::CiCancel)
            .await?;
        let number = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
        let part = (number(offset), number(limit.saturating_add(1)));
        let mut entries = db::list(&self.pool, a.repo.id, part).await?;
        let has_more = entries.len() > limit;
        entries.truncate(limit);
        Ok((entries, has_more))
    }

    /// Deletes one entry, for example since it's broken or has a secret in
    /// it, or all.
    pub async fn remove_ci_caches(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        only: Option<&str>,
    ) -> Result<()> {
        let a = self
            .repo_access(subject, ns, repo, Action::CiCancel)
            .await?;
        let only = only.map(parsed).transpose()?;
        let files = db::remove(&self.pool, a.repo.id, only).await?;
        if files.is_empty() {
            return only.map_or(Ok(()), |_| Err(ServiceError::NotFound));
        }
        let target = Target::new("ci_cache", only).in_repo(*a.repo.id.as_uuid());
        let details = serde_json::json!({ "count": files.len() });
        self.audit(subject, "ci.cache_removed", target, details)
            .await;
        self.remove_unneeded(Kind::Caches, files).await
    }

    /// The best entry for what a job asks for.
    pub async fn find_cache(
        &self,
        runner: &Runner,
        task: &str,
        find: &Find,
    ) -> Result<Option<protocol::Cache>> {
        let place = self.cache_place(&self.pool, runner, task).await?;
        if find.restore_keys.len() > MAX_RESTORE_KEYS {
            let why = format!("There can be at most {MAX_RESTORE_KEYS}.");
            return Err(ServiceError::invalid("restore_keys", "too_many", why));
        }
        check(&find.key, &find.version)?;
        let mut names = vec![find.key.clone()];
        for name in &find.restore_keys {
            check(name, &find.version)?;
            names.push(name.clone());
        }
        let found = db::find(&self.pool, &place, &names, &find.version).await?;
        Ok(found.map(|cache| protocol::Cache {
            id: cache.id.to_string(),
            key: cache.key,
            size: u64::try_from(cache.size).unwrap_or(0),
            sha256: cache.sha256,
        }))
    }

    /// The content of an entry, and its size.
    pub async fn task_cache(
        &self,
        runner: &Runner,
        (task, cache): (&str, &str),
    ) -> Result<(tokio::fs::File, i64)> {
        let place = self.cache_place(&self.pool, runner, task).await?;
        let cache = db::get(&self.pool, &place, parsed(cache)?).await?;
        let cache = cache.ok_or(ServiceError::NotFound)?;
        let file = self.ci_file(Kind::Caches, &cache.sha256).await?;
        db::touch(&self.pool, cache.id).await?;
        Ok((file, cache.size))
    }

    /// Whether a runner may save this, before the content is read. Nothing
    /// if there's one like it.
    pub async fn cache_writer(
        &self,
        runner: &Runner,
        task: &str,
        save: &Save,
        size: u64,
    ) -> Result<Option<BlobWriter>> {
        let place = self.cache_place(&self.pool, runner, task).await?;
        check(&save.key, &save.version)?;
        if !valid_sha256(&save.sha256) {
            let why = "It must be a SHA-256 in hexadecimal digits.";
            return Err(ServiceError::invalid("sha256", "invalid", why));
        }
        let most = self.config.limits.ci_cache_bytes.0;
        let most = most.min(self.config.ci.max_cache_bytes_per_repo.0);
        if size > most {
            let why = format!("A cache can have at most {} MiB.", most / (1024 * 1024));
            return Err(ServiceError::invalid("size", "too_large", why));
        }
        if db::exists(&self.pool, &place, &save.key, &save.version).await? {
            return Ok(None);
        }
        let writer = self.caches.writer(size).await;
        writer.map(Some).map_err(ServiceError::internal)
    }

    pub async fn store_cache(
        &self,
        runner: &Runner,
        task: &str,
        save: &Save,
        content: Staged,
    ) -> Result<Saved> {
        if content.sha256 != save.sha256 {
            let why = "It was damaged on the way: its SHA-256 is a different one.";
            return Err(ServiceError::invalid("sha256", "mismatch", why));
        }
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        // The job may have ended meanwhile.
        let place = self.cache_place(&mut *tx, runner, task).await?;
        db::lock_repo(&mut *tx, place.repo).await?;
        if db::exists(&mut *tx, &place, &save.key, &save.version).await? {
            return Ok(Saved { is_new: false });
        }
        let size = content.size_i64();
        let gone = self.make_room_for_cache(&mut tx, &place, size).await?;
        let file = (&*save.sha256, size);
        db::insert(&mut *tx, &place, (&save.key, &save.version), file).await?;
        slath_db::blobs::lock_blob(&mut tx, &save.sha256).await?;
        let stored = self.caches.persist(content).await;
        stored.map_err(ServiceError::internal)?;
        tx.commit().await.map_err(ServiceError::internal)?;
        self.remove_unneeded(Kind::Caches, gone).await?;
        Ok(Saved { is_new: true })
    }

    /// Makes room for one more entry, or says why there's none. Returns the
    /// files of what had to go.
    async fn make_room_for_cache(
        &self,
        tx: &mut sqlx::PgConnection,
        place: &Place,
        size: i64,
    ) -> Result<Vec<String>> {
        let most = i64::try_from(self.config.limits.ci_caches_per_repo).unwrap_or(i64::MAX);
        let room = self.config.ci.max_cache_bytes_per_repo.0;
        let room = i64::try_from(room).unwrap_or(i64::MAX);
        let missing = |(count, bytes): (i64, i64)| {
            let bytes = bytes.saturating_add(size).saturating_sub(room);
            (count.saturating_add(1).saturating_sub(most), bytes)
        };
        let is_enough = |(count, bytes)| count <= 0 && bytes <= 0;
        let needed = missing(db::used(&mut *tx, place.repo).await?);
        if is_enough(needed) {
            return Ok(Vec::new());
        }
        let gone = db::make_room(&mut *tx, place, needed).await?;
        if !is_enough(missing(db::used(&mut *tx, place.repo).await?)) {
            let why = "The repository has no room for it, and an external run can't push out \
                       what others have saved.";
            return Err(ServiceError::invalid("size", "no_room", why));
        }
        Ok(gone)
    }

    async fn cache_place(
        &self,
        exec: impl sqlx::PgExecutor<'_>,
        runner: &Runner,
        task: &str,
    ) -> Result<Place> {
        let place = db::place(exec, parsed(task)?, runner.id).await?;
        place.ok_or(ServiceError::NotFound)
    }

    /// Removes entries that nobody has used for long, and all files that
    /// nothing needs anymore.
    pub async fn purge_ci_caches(&self) -> Result<u64> {
        let days = self.config.ci.cache_retention_days;
        let days = i32::try_from(days).unwrap_or(i32::MAX);
        let count = db::purge(&self.pool, days).await?;
        self.sweep_ci_files(Kind::Caches).await?;
        Ok(count)
    }
}

fn check(key: &str, version: &str) -> Result<()> {
    if let Some(why) = problem_with_key(key) {
        return Err(ServiceError::invalid("key", "invalid", why));
    }
    if !valid_sha256(version) {
        let why = "It must be a SHA-256 in hexadecimal digits.";
        return Err(ServiceError::invalid("version", "invalid", why));
    }
    Ok(())
}

fn parsed(id: &str) -> Result<Uuid> {
    id.parse().map_err(|_| ServiceError::NotFound)
}
