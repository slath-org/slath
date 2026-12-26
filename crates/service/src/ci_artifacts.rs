// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Artifacts: what CI jobs keep for people and for later jobs of the run.

use std::collections::BTreeSet;
use std::time::{Duration, SystemTime};

use slath_core::authz::{Action, Subject, Visibility};
use slath_core::hidden_chars;
use slath_core::ids::RunId;
use slath_db::ci_artifacts::{self as db, Artifact, Holder, New, Picture};
use slath_db::runners::Runner;
use slath_runner_protocol as protocol;
use slath_runner_protocol::{Upload, problem_with_name};
use tokio::io::AsyncReadExt as _;
use uuid::Uuid;

use crate::Services;
use crate::attachments::clean_image;
use crate::blobs::{BlobStore, BlobWriter, Staged, WriteError, valid_sha256};
use crate::error::{Result, ServiceError};
use crate::image_meta::Format;

/// A file without a row may belong to an upload that isn't done yet.
const RECENTLY: Duration = Duration::from_secs(3600);

/// The content of an artifact, or the image that shows it.
#[derive(Debug)]
pub struct Content {
    pub artifact: Artifact,
    pub file: tokio::fs::File,
    pub visibility: Visibility,
}

/// An image that shows an artifact.
#[derive(Debug)]
pub struct Preview {
    /// Not at its start anymore.
    pub file: tokio::fs::File,
    pub content_type: &'static str,
    pub visibility: Visibility,
}

impl Services {
    /// The content of an artifact. It's as visible as its run.
    pub async fn ci_artifact(
        &self,
        subject: &Subject,
        repo: (&str, &str),
        (run, name): (i32, &str),
    ) -> Result<Content> {
        let (artifact, visibility) = self.one_artifact(subject, repo, (run, name)).await?;
        let file = self.artifact_file(&artifact.sha256).await?;
        Ok(Content {
            artifact,
            file,
            visibility,
        })
    }

    /// The image that shows an artifact, if it's one.
    pub async fn ci_artifact_preview(
        &self,
        subject: &Subject,
        repo: (&str, &str),
        (run, name): (i32, &str),
    ) -> Result<Preview> {
        let (artifact, visibility) = self.one_artifact(subject, repo, (run, name)).await?;
        let preview = artifact.preview.ok_or(ServiceError::NotFound)?;
        let mut file = self.artifact_file(&preview.sha256).await?;
        let mut head = [0; 16];
        let read = file.read(&mut head).await;
        let read = read.map_err(ServiceError::internal)?;
        let format = Format::detect(&head[..read]).ok_or(ServiceError::NotFound)?;
        Ok(Preview {
            file,
            content_type: format.content_type(),
            visibility,
        })
    }

    async fn one_artifact(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        (run, name): (i32, &str),
    ) -> Result<(Artifact, Visibility)> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        let run = self.visible_run(subject, a.repo.id, run).await?;
        let found = db::list(&self.pool, run.id, Some(name)).await?.pop();
        Ok((found.ok_or(ServiceError::NotFound)?, a.repo.visibility))
    }

    async fn artifact_file(&self, sha256: &str) -> Result<tokio::fs::File> {
        let file = self.artifacts.open(sha256).await;
        // It may just have made room for another one.
        file.map_err(ServiceError::internal)?
            .ok_or(ServiceError::NotFound)
    }

    /// Deletes an artifact at once, for example since it has a secret in it.
    pub async fn remove_ci_artifact(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        (run, name): (i32, &str),
    ) -> Result<()> {
        let a = self
            .repo_access(subject, ns, repo, Action::CiCancel)
            .await?;
        let (artifact, _) = self.one_artifact(subject, (ns, repo), (run, name)).await?;
        if db::remove(&self.pool, artifact.id).await? {
            self.audit(
                subject,
                "ci.artifact_removed",
                crate::audit::Target::new("ci_artifact", Some(artifact.id))
                    .in_repo(*a.repo.id.as_uuid()),
                serde_json::json!({ "run": run, "sha256": artifact.sha256 }),
            )
            .await;
        }
        let preview = artifact.preview.map(|picture| picture.sha256);
        let files = [Some(artifact.sha256), preview];
        self.remove_unneeded(files.into_iter().flatten()).await
    }

    /// The artifacts of the run that a runner works on.
    pub async fn task_artifacts(
        &self,
        runner: &Runner,
        task: &str,
    ) -> Result<Vec<protocol::Artifact>> {
        let holder = self.holder(runner, task).await?;
        let found = db::list(&self.pool, holder.run, None).await?;
        Ok(found.into_iter().map(told).collect())
    }

    /// The content of one of them, and its size.
    pub async fn task_artifact(
        &self,
        runner: &Runner,
        (task, artifact): (&str, &str),
    ) -> Result<(tokio::fs::File, i64)> {
        let holder = self.holder(runner, task).await?;
        let found = db::list(&self.pool, holder.run, None).await?;
        let found = found.into_iter().find(|a| a.id.to_string() == artifact);
        let found = found.ok_or(ServiceError::NotFound)?;
        Ok((self.artifact_file(&found.sha256).await?, found.size))
    }

    /// Whether a runner may upload this, before the content is read.
    pub async fn artifact_writer(
        &self,
        runner: &Runner,
        task: &str,
        upload: &Upload,
        size: u64,
    ) -> Result<BlobWriter> {
        self.holder(runner, task).await?;
        for (field, name) in [("name", Some(&upload.name)), ("file", upload.file.as_ref())] {
            let Some(name) = name else { continue };
            if let Some(why) = problem_with_name(name) {
                return Err(ServiceError::invalid(field, "invalid", why));
            }
            if hidden_chars::any(name) {
                let why = "Its name can't contain invisible characters.";
                return Err(ServiceError::invalid(field, "invalid", why));
            }
        }
        if !valid_sha256(&upload.sha256) {
            let why = "It must be a SHA-256 in hexadecimal digits.";
            return Err(ServiceError::invalid("sha256", "invalid", why));
        }
        let most = self.config.limits.ci_artifact_bytes.0;
        if size > most.min(self.config.ci.max_artifact_bytes_per_repo.0) {
            return Err(too_large(most));
        }
        let writer = self.artifacts.writer(size).await;
        writer.map_err(ServiceError::internal)
    }

    pub async fn store_artifact(
        &self,
        runner: &Runner,
        task: &str,
        upload: &Upload,
        content: Staged,
    ) -> Result<protocol::Artifact> {
        if content.sha256 != upload.sha256 {
            let why = "It was damaged on the way: its SHA-256 is a different one.";
            return Err(ServiceError::invalid("sha256", "mismatch", why));
        }
        let preview = match upload.file {
            Some(_) => self.preview(&content).await?,
            None => None,
        };
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        // It may have ended meanwhile.
        let by = db::holder(&mut *tx, parsed(task)?, runner.id).await?;
        let by = by.ok_or(ServiceError::NotFound)?;
        db::lock_repo(&mut *tx, by.repo).await?;
        // Those that have expired take no room and no names.
        db::purge(&mut *tx, Some(by.repo)).await?;

        let mut gone = Vec::new();
        if let Some(old) = db::list(&mut *tx, by.run, Some(&upload.name)).await?.pop() {
            // The runner didn't hear that it's done, and tries again.
            if old.sha256 == upload.sha256 && old.file == upload.file {
                return Ok(told(old));
            }
            if !upload.overwrite {
                let why = "The run has an artifact with this name already. \
                           `overwrite: true` replaces it.";
                return Err(ServiceError::invalid("name", "taken", why));
            }
            db::remove(&mut *tx, old.id).await?;
            gone.push(old.sha256);
            gone.extend(old.preview.map(|picture| picture.sha256));
        }
        gone.extend(self.make_room(&mut tx, by, content.size_i64()).await?);

        let days = self.config.ci.artifact_retention_days;
        let days = upload
            .days
            .map_or(days, |asked| asked.clamp(1, days.max(1)));
        let new = New {
            by,
            name: &upload.name,
            file: upload.file.as_deref(),
            sha256: &content.sha256.clone(),
            size: content.size_i64(),
            preview: preview.as_ref().map(|(_, picture)| picture),
            days: i32::try_from(days).unwrap_or(i32::MAX),
        };
        let id = db::insert(&mut *tx, &new).await?;
        let artifact = protocol::Artifact {
            id: id.to_string(),
            name: upload.name.clone(),
            file: upload.file.clone(),
            size: content.size,
            sha256: upload.sha256.clone(),
        };
        let mut files = vec![content];
        files.extend(preview.map(|(file, _)| file));
        // In a fixed order, so that two uploads don't wait for each other.
        files.sort_by(|a, b| a.sha256.cmp(&b.sha256));
        for file in files {
            slath_db::blobs::lock_blob(&mut tx, &file.sha256).await?;
            let stored = self.artifacts.persist(file).await;
            stored.map_err(ServiceError::internal)?;
        }
        tx.commit().await.map_err(ServiceError::internal)?;
        self.remove_unneeded(gone).await?;
        Ok(artifact)
    }

    /// Makes room for so many bytes, or says why there's none. Returns the
    /// files of what had to go.
    async fn make_room(
        &self,
        tx: &mut sqlx::PgConnection,
        by: Holder,
        size: i64,
    ) -> Result<Vec<String>> {
        let most = self.config.limits.ci_artifacts_per_run;
        let (count, used) = db::used(&mut *tx, by.repo, by.run).await?;
        if usize::try_from(count).unwrap_or(0) >= most {
            let why = format!("A run can have at most {most} artifacts.");
            return Err(ServiceError::invalid("name", "too_many", why));
        }
        let room = self.config.ci.max_artifact_bytes_per_repo.0;
        let room = i64::try_from(room).unwrap_or(i64::MAX);
        let missing = |used: i64| used.saturating_add(size).saturating_sub(room);
        if missing(used) <= 0 {
            return Ok(Vec::new());
        }
        let gone = db::make_room(&mut *tx, by.repo, missing(used), by.is_external).await?;
        let (_, used) = db::used(&mut *tx, by.repo, by.run).await?;
        if missing(used) > 0 {
            let why = "The repository has no room for more artifacts. Those of runs that \
                       haven't ended stay, and an external run can't push out others.";
            return Err(ServiceError::invalid("size", "no_room", why));
        }
        Ok(gone)
    }

    /// A copy of a still image without its metadata. Anything else, and an
    /// image that can't be read, has none.
    async fn preview(&self, content: &Staged) -> Result<Option<(Staged, Picture)>> {
        let is_shown = matches!(
            Format::detect(&content.head),
            Some(Format::Png | Format::Jpeg)
        );
        let limits = &self.config.limits;
        if !is_shown || content.size > limits.attachment_max_bytes.0 {
            return Ok(None);
        }
        let data = content.read().await.map_err(ServiceError::internal)?;
        let most = limits.image_max_pixels;
        let image = self.decode_image(move || clean_image(&data, most)).await?;
        let Ok(Some(image)) = image else {
            return Ok(None);
        };
        if image.animated {
            return Ok(None);
        }
        let writer = self.artifacts.writer(image.bytes.len() as u64).await;
        let mut writer = writer.map_err(ServiceError::internal)?;
        let written = writer.write(&image.bytes).await;
        written.map_err(ServiceError::internal)?;
        let file = writer.finish().await.map_err(ServiceError::internal)?;
        let pixels = |count: u32| i32::try_from(count).unwrap_or(i32::MAX);
        let picture = Picture {
            sha256: file.sha256.clone(),
            width: pixels(image.size.0),
            height: pixels(image.size.1),
        };
        Ok(Some((file, picture)))
    }

    async fn holder(&self, runner: &Runner, task: &str) -> Result<Holder> {
        let holder = db::holder(&self.pool, parsed(task)?, runner.id).await?;
        holder.ok_or(ServiceError::NotFound)
    }

    /// Removes artifacts that were to be kept only until now, and all files
    /// that nothing needs anymore, such as those of removed runs.
    pub async fn purge_ci_artifacts(&self) -> Result<u64> {
        let count = db::purge(&self.pool, None).await?;
        let files = self.artifacts.scan().await;
        let before = SystemTime::now().checked_sub(RECENTLY);
        let old = files.map_err(ServiceError::internal)?.into_iter();
        let old = old.filter(|(_, changed)| before.is_some_and(|before| *changed < before));
        let old: Vec<String> = old.map(|(sha256, _)| sha256).collect();
        for some in old.chunks(1000) {
            let unneeded = db::unneeded(&self.pool, some).await?;
            self.remove_unneeded(unneeded).await?;
        }
        Ok(count)
    }

    async fn remove_unneeded(&self, files: impl IntoIterator<Item = String>) -> Result<()> {
        let files: BTreeSet<String> = files.into_iter().collect();
        for file in files {
            // Another upload may be about to need it.
            let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
            slath_db::blobs::lock_blob(&mut tx, &file).await?;
            if !db::is_needed(&mut *tx, &file).await? {
                let removed = self.artifacts.remove(&file).await;
                removed.map_err(ServiceError::internal)?;
            }
            tx.commit().await.map_err(ServiceError::internal)?;
        }
        Ok(())
    }

    /// The artifacts of a run, for whoever may see it already.
    pub(crate) async fn artifacts_of(&self, run: RunId) -> Result<Vec<Artifact>> {
        Ok(db::list(&self.pool, run, None).await?)
    }
}

/// Why the content of an upload couldn't be stored.
pub fn write_problem(e: WriteError) -> ServiceError {
    match e {
        // The writer takes as much as was announced.
        WriteError::TooLarge => {
            let why = "It has more bytes than announced.";
            ServiceError::invalid("size", "mismatch", why)
        }
        WriteError::Io(e) => ServiceError::internal(e),
    }
}

fn too_large(most: u64) -> ServiceError {
    let most = most / (1024 * 1024);
    let why = format!("An artifact can have at most {most} MiB.");
    ServiceError::invalid("size", "too_large", why)
}

fn parsed(task: &str) -> Result<Uuid> {
    task.parse().map_err(|_| ServiceError::NotFound)
}

fn told(artifact: Artifact) -> protocol::Artifact {
    protocol::Artifact {
        id: artifact.id.to_string(),
        name: artifact.name,
        file: artifact.file,
        size: u64::try_from(artifact.size).unwrap_or(0),
        sha256: artifact.sha256,
    }
}
