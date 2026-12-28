// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Releases: a tag with notes and files.
//!
//! A release begins as a draft, which only those see who can write. Once
//! it's published, its tag, commit, and files stay as they are, so that
//! whoever installs a file by its address or digest can rely on it. If one
//! has to go, the release is withdrawn: its files are removed, but it stays
//! listed, and its tag never gets another one.
//!
//! Bots may prepare a release, but publishing is for people, and for CI
//! jobs that run nothing but the code of people.

use slath_core::authz::{Action, Subject};
use slath_core::hidden_chars;
use slath_core::ids::{ReleaseId, UserId};
use slath_db::releases::{self as db, Asset, NewRelease, Release, Texts};
use slath_git::args::RefName;
use slath_git::browse::{TagTarget, find_tag};

use crate::Services;
use crate::accountable::person;
use crate::audit::Target;
use crate::blobs::{BlobStore, BlobWriter, Staged, valid_sha256};
use crate::error::{Result, ServiceError};
use crate::issues::check_title;
use crate::repos::RepoAccess;

/// Characters in the name of a file.
const MAX_NAME: usize = 200;

/// What a new release says.
#[derive(Debug, Clone)]
pub struct ReleaseInput {
    pub tag: String,
    /// The name of the tag if it's empty.
    pub title: String,
    pub notes: String,
    pub is_prerelease: bool,
}

/// What to change of a release.
#[derive(Debug, Clone, Default)]
pub struct ReleaseChange {
    pub title: Option<String>,
    pub notes: Option<String>,
    pub is_prerelease: Option<bool>,
}

/// Which release.
#[derive(Debug, Clone, Copy)]
pub enum Which<'a> {
    Id(ReleaseId),
    Tag(&'a str),
}

/// A release with its files.
#[derive(Debug, Clone)]
pub struct Released {
    pub release: Release,
    pub assets: Vec<Asset>,
}

/// A file to add.
#[derive(Debug, Clone)]
pub struct AssetInput {
    pub name: String,
    /// What it has to be, if the caller knows.
    pub sha256: Option<String>,
}

/// Who does something with a release: a person or bot, or the job of a run
/// with this number.
#[derive(Debug, Clone, Copy, Default)]
struct Who {
    user: Option<UserId>,
    run: Option<i32>,
}

impl Services {
    /// Who the subject is, if they may do this. Whether their role allows it
    /// has been checked: here it's about people, bots, and jobs.
    async fn who_releases(&self, subject: &Subject, action: Action) -> Result<Who> {
        match subject {
            Subject::Job { id, .. } => match db::job(&self.pool, *id).await? {
                Some((run, true)) => Ok(Who {
                    run: Some(run),
                    ..Who::default()
                }),
                _ => Err(ServiceError::Forbidden),
            },
            Subject::User { id, .. } if action == Action::ReleaseWrite => Ok(Who {
                user: Some(*id),
                ..Who::default()
            }),
            _ => Ok(Who {
                user: Some(person(subject)?),
                ..Who::default()
            }),
        }
    }

    async fn release_access(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        action: Action,
    ) -> Result<(RepoAccess, Who)> {
        let a = self.repo_access(subject, ns, repo, action).await?;
        let who = self.who_releases(subject, action).await?;
        Ok((a, who))
    }

    /// Whether the subject sees drafts.
    pub async fn sees_drafts(&self, subject: &Subject, a: &RepoAccess) -> Result<bool> {
        if !a.can(subject, Action::ReleaseWrite) {
            return Ok(false);
        }
        match self.who_releases(subject, Action::ReleaseWrite).await {
            Ok(_) => Ok(true),
            Err(ServiceError::Forbidden) => Ok(false),
            Err(e) => Err(e),
        }
    }

    async fn with_assets(&self, releases: Vec<Release>) -> Result<Vec<Released>> {
        let ids: Vec<ReleaseId> = releases.iter().map(|release| release.id).collect();
        let mut assets = db::assets(&self.pool, &ids).await?;
        let with = releases.into_iter().map(|release| {
            let is_its = |asset: &mut Asset| asset.release == release.id;
            let assets = assets.extract_if(.., is_its).collect();
            Released { release, assets }
        });
        Ok(with.collect())
    }

    async fn with_its_assets(&self, release: Release) -> Result<Released> {
        let assets = db::assets(&self.pool, &[release.id]).await?;
        Ok(Released { release, assets })
    }

    /// Releases of a repository, the newest first: drafts, or all others.
    pub async fn releases(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        drafts: bool,
        (offset, limit): (usize, usize),
    ) -> Result<Vec<Released>> {
        let action = if drafts {
            Action::ReleaseWrite
        } else {
            Action::RepoRead
        };
        let a = self.repo_access(subject, ns, repo, action).await?;
        if drafts {
            self.who_releases(subject, action).await?;
        }
        let count = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
        let part = (count(offset), count(limit));
        let releases = db::page(&self.pool, a.repo.id, drafts, part).await?;
        self.with_assets(releases).await
    }

    /// One release. A draft isn't there for those who can't write.
    pub async fn release(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        which: Which<'_>,
    ) -> Result<(RepoAccess, Released)> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        let release = match which {
            Which::Id(id) => db::get(&self.pool, a.repo.id, id).await?,
            Which::Tag(tag) => db::of_tag(&self.pool, a.repo.id, tag).await?,
        };
        let release = release.ok_or(ServiceError::NotFound)?;
        if release.state == "draft" && !self.sees_drafts(subject, &a).await? {
            return Err(ServiceError::NotFound);
        }
        Ok((a, self.with_its_assets(release).await?))
    }

    /// Creates a draft for a tag that's there.
    pub async fn create_release(
        &self,
        subject: &Subject,
        of: (&str, &str),
        new: &ReleaseInput,
    ) -> Result<Released> {
        let (a, who) = self
            .release_access(subject, of, Action::ReleaseWrite)
            .await?;
        self.require_confirmed(subject).await?;
        let target = self.tag_target(&a, &new.tag).await?.ok_or_else(|| {
            let why = "There's no such tag that leads to a commit. Push it first.";
            ServiceError::invalid("tag", "not_found", why)
        })?;
        let title = match new.title.trim() {
            "" => new.tag.as_str(),
            title => title,
        };
        let title = check_title(title)?;
        self.check_body("notes", &new.notes)?;
        let id = ReleaseId::new();
        let release = NewRelease {
            id,
            repo: a.repo.id,
            tag: &new.tag,
            tag_oid: target.object.as_str(),
            commit_oid: target.commit.as_str(),
            title: &title,
            notes: &new.notes,
            origin: self.origin_of(subject, &a.repo).await?,
            is_prerelease: new.is_prerelease,
            author: who.user,
        };
        if !db::insert(&self.pool, &release).await? {
            let why = "This tag has a release already, and never gets another one. \
                       It may be a draft, or withdrawn.";
            return Err(ServiceError::invalid("tag", "taken", why));
        }
        let release = db::get(&self.pool, a.repo.id, id).await?;
        let release = release.ok_or(ServiceError::NotFound)?;
        self.with_its_assets(release).await
    }

    /// Where a tag leads now.
    pub async fn tag_target(&self, a: &RepoAccess, tag: &str) -> Result<Option<TagTarget>> {
        let Ok(name) = RefName::parse(format!("refs/tags/{tag}").into_bytes()) else {
            return Ok(None);
        };
        let dir = self.repo_path(a.repo.id);
        let found = find_tag(&self.runner, &dir, &name).await;
        found.map_err(ServiceError::internal)
    }

    /// Changes the texts of a release. Once it's published, that's a
    /// correction, and the release says when it was.
    pub async fn update_release(
        &self,
        subject: &Subject,
        of: (&str, &str),
        id: ReleaseId,
        change: &ReleaseChange,
    ) -> Result<Released> {
        let (a, mut who) = self
            .release_access(subject, of, Action::ReleaseWrite)
            .await?;
        let origin = self.origin_of(subject, &a.repo).await?;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let (state, _) = db::lock(&mut *tx, a.repo.id, id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        let old = db::get(&mut *tx, a.repo.id, id).await?;
        let old = old.ok_or(ServiceError::NotFound)?;
        let is_draft = state == "draft";
        if state == "withdrawn" {
            return Err(is_withdrawn());
        }
        if !is_draft {
            self.authorize(subject, &a, Action::ReleasePublish)?;
            who = match subject {
                Subject::Job { .. } => who,
                _ => Who {
                    user: Some(person(subject)?),
                    ..who
                },
            };
        }
        let is_prerelease = change.is_prerelease.unwrap_or(old.is_prerelease);
        if !is_draft && is_prerelease != old.is_prerelease {
            let why = "Whether it's a prerelease can't change once it's published.";
            return Err(ServiceError::invalid("prerelease", "published", why));
        }
        let title = match &change.title {
            Some(title) => check_title(title)?,
            None => old.title.clone(),
        };
        let notes = change.notes.as_ref().unwrap_or(&old.notes);
        self.check_body("notes", notes)?;
        let is_same = (&title, notes, is_prerelease) == (&old.title, &old.notes, old.is_prerelease);
        if !is_same {
            let new = Texts {
                title: &title,
                notes,
                origin,
                is_prerelease,
            };
            db::update(&mut *tx, id, &new, who.user).await?;
        }
        tx.commit().await.map_err(ServiceError::internal)?;
        if !is_same && !is_draft {
            let what = serde_json::json!({ "tag": old.tag, "run": who.run });
            self.audit_release(subject, &a, (id, "release.corrected"), what)
                .await;
        }
        let new = db::get(&self.pool, a.repo.id, id).await?;
        self.with_its_assets(new.ok_or(ServiceError::NotFound)?)
            .await
    }

    /// Deletes a draft.
    pub async fn delete_draft(
        &self,
        subject: &Subject,
        of: (&str, &str),
        id: ReleaseId,
    ) -> Result<()> {
        let (a, _) = self
            .release_access(subject, of, Action::ReleaseWrite)
            .await?;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let found = db::lock(&mut *tx, a.repo.id, id).await?;
        needs_draft(&found.ok_or(ServiceError::NotFound)?.0)?;
        db::delete_draft(&mut *tx, id).await?;
        tx.commit().await.map_err(ServiceError::internal)
    }

    /// Whether the file of `size` bytes can be added to the draft, before
    /// its content is read.
    pub async fn asset_writer(
        &self,
        subject: &Subject,
        of: (&str, &str),
        id: ReleaseId,
        (new, size): (&AssetInput, u64),
    ) -> Result<BlobWriter> {
        let (a, _) = self
            .release_access(subject, of, Action::ReleaseWrite)
            .await?;
        let release = db::get(&self.pool, a.repo.id, id).await?;
        needs_draft(&release.ok_or(ServiceError::NotFound)?.state)?;
        if let Some(why) = problem_with_name(&new.name) {
            return Err(ServiceError::invalid("name", "invalid", why));
        }
        if new.sha256.as_ref().is_some_and(|sha| !valid_sha256(sha)) {
            let why = "It must be a SHA-256 in hexadecimal digits, in lower case.";
            return Err(ServiceError::invalid("sha256", "invalid", why));
        }
        if size == 0 {
            return Err(is_empty());
        }
        let most = self.config.limits.release_asset_bytes.0;
        if size > most {
            return Err(too_large(most));
        }
        let writer = self.blobs.writer(size).await;
        writer.map_err(ServiceError::internal)
    }

    /// Adds a file to a draft. The same file once more changes nothing, so
    /// it's safe to try again.
    pub async fn add_asset(
        &self,
        subject: &Subject,
        of: (&str, &str),
        id: ReleaseId,
        (new, content): (&AssetInput, Staged),
    ) -> Result<Asset> {
        let sha256 = content.sha256.clone();
        if new.sha256.as_ref().is_some_and(|sha| *sha != sha256) {
            let why = "It was damaged on the way: its SHA-256 is a different one.";
            return Err(ServiceError::invalid("sha256", "mismatch", why));
        }
        // It may have taken a while.
        let (a, _) = self
            .release_access(subject, of, Action::ReleaseWrite)
            .await?;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let found = db::lock(&mut *tx, a.repo.id, id).await?;
        needs_draft(&found.ok_or(ServiceError::NotFound)?.0)?;
        let assets = db::assets(&mut *tx, &[id]).await?;
        let folded = new.name.to_lowercase();
        if let Some(old) = assets.iter().find(|old| old.name.to_lowercase() == folded) {
            if old.name == new.name && old.sha256 == sha256 {
                return Ok(old.clone());
            }
            let why = "The release has a file with this name already. Remove that one first.";
            return Err(ServiceError::invalid("name", "taken", why));
        }
        let most = self.config.limits.release_assets;
        if assets.len() >= most {
            let why = format!("A release can have at most {most} files.");
            return Err(ServiceError::invalid("name", "too_many", why));
        }
        let size = content.size_i64();
        self.store_blob(&mut tx, content).await?;
        if !db::add_asset(&mut tx, id, (&new.name, &sha256, size)).await? {
            let why = "The release has a file with a name like this already.";
            return Err(ServiceError::invalid("name", "taken", why));
        }
        tx.commit().await.map_err(ServiceError::internal)?;
        Ok(Asset {
            release: id,
            name: new.name.clone(),
            sha256,
            size,
            is_kept: true,
        })
    }

    /// Removes a file from a draft.
    pub async fn remove_asset(
        &self,
        subject: &Subject,
        of: (&str, &str),
        id: ReleaseId,
        name: &str,
    ) -> Result<()> {
        let (a, _) = self
            .release_access(subject, of, Action::ReleaseWrite)
            .await?;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let found = db::lock(&mut *tx, a.repo.id, id).await?;
        needs_draft(&found.ok_or(ServiceError::NotFound)?.0)?;
        if !db::remove_asset(&mut tx, id, name).await? {
            return Err(ServiceError::NotFound);
        }
        tx.commit().await.map_err(ServiceError::internal)
    }

    async fn audit_release(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        (id, action): (ReleaseId, &str),
        what: serde_json::Value,
    ) {
        let target = Target::new("release", Some(*id.as_uuid()));
        let target = target.in_repo(*a.repo.id.as_uuid());
        self.audit(subject, action, target, what).await;
    }
}

fn is_empty() -> ServiceError {
    ServiceError::invalid("size", "empty", "The file is empty.")
}

fn too_large(most: u64) -> ServiceError {
    let most = most / (1024 * 1024);
    let why = format!("A file of a release can have at most {most} MiB.");
    ServiceError::invalid("size", "too_large", why)
}

fn needs_draft(state: &str) -> Result<()> {
    match state {
        "draft" => Ok(()),
        "withdrawn" => Err(is_withdrawn()),
        _ => {
            let why = "The release is published, and stays as it is.";
            Err(ServiceError::conflict(why.to_owned()))
        }
    }
}

fn is_withdrawn() -> ServiceError {
    ServiceError::conflict("The release is withdrawn.".to_owned())
}

/// What's wrong with the name of a file, which is a part of its address and
/// has to work as a name on any system.
fn problem_with_name(name: &str) -> Option<&'static str> {
    let is_bad = |c: char| c.is_control() || "\":<>|*?\\/".contains(c);
    if name.trim() != name || name.is_empty() {
        Some("It needs a name, without spaces around it.")
    } else if name.chars().count() > MAX_NAME {
        Some("Its name can have at most 200 characters.")
    } else if name.starts_with('.') {
        Some("Its name can't begin with a dot.")
    } else if name.contains(is_bad) || hidden_chars::any(name) {
        Some("Its name can't contain invisible characters or any of \" : < > | * ? \\ /")
    } else {
        None
    }
}
