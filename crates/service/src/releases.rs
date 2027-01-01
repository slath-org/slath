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

use std::collections::{BTreeSet, HashMap};

use slath_core::authz::{Action, Subject};
use slath_core::hidden_chars;
use slath_core::ids::{ReleaseId, UserId};
use slath_db::releases::{self as db, Asset, Entry, NewRelease, Release, Texts};
use slath_db::repos::Repo;
use slath_git::ObjectId;
use slath_git::args::RefName;
use slath_git::browse::{TagTarget, find_tag};
use slath_git::refs::{RefUpdateError, release_pin, update_cas};

use crate::accountable::person;
use crate::attachments::percent_encode;
use crate::audit::Target;
use crate::blobs::{BlobStore, BlobWriter, Staged, valid_sha256};
use crate::error::{Result, ServiceError};
use crate::issues::check_title;
use crate::repos::RepoAccess;
use crate::{ConflictCode, Services};

/// Characters in the name of a file.
const MAX_NAME: usize = 200;
/// The newest releases that are in a feed.
const FEED: i64 = 100;
/// Characters in the reason for withdrawing a release.
const MAX_REASON: usize = 1000;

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
    /// The one of a tag, unless it's a draft.
    Published(&'a str),
    /// The newest one that isn't a prerelease.
    Latest,
}

/// What somebody has seen of a draft that they publish.
#[derive(Debug, Clone, Copy)]
pub enum Seen<'a> {
    /// The names and digests of its files.
    Files(&'a [(String, String)]),
    /// Its version.
    Version(i32),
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

/// The content of a file.
#[derive(Debug)]
pub enum AssetContent {
    There { file: tokio::fs::File, asset: Asset },
    Withdrawn,
}

/// The address of a release's page.
#[must_use]
pub fn release_path(repo: &Repo, tag: &str) -> String {
    let tag: Vec<String> = tag.split('/').map(percent_encode).collect();
    format!(
        "/{}/{}/releases/tag/{}",
        repo.namespace,
        repo.name,
        tag.join("/")
    )
}

/// The address of a file, which never gives another one.
#[must_use]
pub fn asset_path(repo: &Repo, tag: &str, name: &str) -> String {
    let tag: Vec<String> = tag.split('/').map(percent_encode).collect();
    format!(
        "/{}/{}/releases/download/{}/{}",
        repo.namespace,
        repo.name,
        tag.join("/"),
        percent_encode(name)
    )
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
            Err(ServiceError::Forbidden | ServiceError::Blocked) => Ok(false),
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
            Which::Published(tag) => {
                let found = db::of_tag(&self.pool, a.repo.id, tag).await?;
                found.filter(|release| release.state != "draft")
            }
            Which::Latest => db::latest(&self.pool, a.repo.id).await?,
        };
        let release = release.ok_or(ServiceError::NotFound)?;
        if release.state == "draft" && !self.sees_drafts(subject, &a).await? {
            return Err(ServiceError::NotFound);
        }
        Ok((a, self.with_its_assets(release).await?))
    }

    /// The newest published release that isn't a prerelease, without its
    /// notes and files.
    pub async fn newest_release(&self, a: &RepoAccess) -> Result<Option<Entry>> {
        let mut found = db::feed(&self.pool, a.repo.id, false, 1).await?;
        Ok(found.pop())
    }

    /// Which of these tags have a release that the subject sees: its state.
    pub async fn release_states(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        tags: &[String],
    ) -> Result<HashMap<String, String>> {
        let mut found = db::states(&self.pool, a.repo.id, tags).await?;
        if !self.sees_drafts(subject, a).await? {
            found.retain(|(_, state)| state != "draft");
        }
        Ok(found.into_iter().collect())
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
            let why = "There’s no such tag that leads to a commit. Push it first.";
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
            let why = "Whether it’s a prerelease can’t change once it’s published.";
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

    /// Whether the file can be added to the draft, before its content is
    /// read. Its size is only known if the caller has been told.
    pub async fn asset_writer(
        &self,
        subject: &Subject,
        of: (&str, &str),
        id: ReleaseId,
        (new, size): (&AssetInput, Option<u64>),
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
        if size == Some(0) {
            return Err(is_empty());
        }
        let most = self.config.limits.release_asset_bytes.0;
        let size = size.unwrap_or(most);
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
        if content.size == 0 {
            return Err(is_empty());
        }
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

    /// The content of a file.
    pub async fn asset_content(
        &self,
        subject: &Subject,
        of: (&str, &str),
        which: Which<'_>,
        name: &str,
    ) -> Result<(RepoAccess, AssetContent)> {
        let (a, found) = self.release(subject, of, which).await?;
        let mut assets = found.assets.into_iter();
        let asset = assets.find(|asset| asset.name == name);
        let asset = asset.ok_or(ServiceError::NotFound)?;
        if !asset.is_kept {
            return Ok((a, AssetContent::Withdrawn));
        }
        let file = self.blobs.open(&asset.sha256).await;
        let file = file.map_err(ServiceError::internal)?;
        let file = file.ok_or_else(|| ServiceError::internal("the file of a release is gone"))?;
        Ok((a, AssetContent::There { file, asset }))
    }

    /// The newest published releases and their files, for programs that look
    /// for updates.
    pub async fn release_feed(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        prereleases: bool,
    ) -> Result<(RepoAccess, Vec<(Entry, Vec<Asset>)>)> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        let entries = db::feed(&self.pool, a.repo.id, prereleases, FEED).await?;
        let ids: Vec<ReleaseId> = entries.iter().map(|entry| entry.id).collect();
        let mut assets = db::assets(&self.pool, &ids).await?;
        let with = entries.into_iter().map(|entry| {
            let its = assets.extract_if(.., |asset| asset.release == entry.id);
            let its = its.collect();
            (entry, its)
        });
        let with = with.collect();
        Ok((a, with))
    }

    /// Publishes a draft, if it's what the caller has seen.
    pub async fn publish_release(
        &self,
        subject: &Subject,
        of: (&str, &str),
        id: ReleaseId,
        seen: Seen<'_>,
    ) -> Result<Released> {
        let (a, who) = self
            .release_access(subject, of, Action::ReleasePublish)
            .await?;
        self.require_confirmed(subject).await?;
        let draft = db::get(&self.pool, a.repo.id, id).await?;
        let draft = draft.ok_or(ServiceError::NotFound)?;
        needs_draft(&draft.state)?;
        let tag = self.tag_target(&a, &draft.tag).await?;
        let Some(tag) = tag.filter(|tag| tag.object.as_str() == draft.tag_oid) else {
            return Err(ServiceError::coded(
                ConflictCode::TagMoved,
                "The tag is gone or points elsewhere since this draft was made. \
                 Put it back, or make a new draft.",
            ));
        };
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let (state, version) = db::lock(&mut *tx, a.repo.id, id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        needs_draft(&state)?;
        let assets = db::assets(&mut *tx, &[id]).await?;
        if !is_as_seen(seen, version, &assets) {
            return Err(ServiceError::coded(
                ConflictCode::AssetsDiffer,
                "The draft has changed since you looked. Look at it again before you publish it.",
            ));
        }
        db::publish(&mut *tx, id, who.user, who.run).await?;
        self.pin_release(&a, id, &tag.object).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        let files: Vec<_> = assets
            .iter()
            .map(|asset| serde_json::json!({ "name": asset.name, "sha256": asset.sha256 }))
            .collect();
        let what = serde_json::json!({
            "tag": draft.tag, "commit": draft.commit_oid, "files": files, "run": who.run,
        });
        self.audit_release(subject, &a, (id, "release.published"), what)
            .await;
        let release = db::get(&self.pool, a.repo.id, id).await?;
        let release = release.ok_or(ServiceError::NotFound)?;
        Ok(Released { release, assets })
    }

    /// Creates a release without files and publishes it. If its tag moves
    /// just then, it stays a draft.
    pub async fn release_at_once(
        &self,
        subject: &Subject,
        of: (&str, &str),
        new: &ReleaseInput,
    ) -> Result<Released> {
        self.release_access(subject, of, Action::ReleasePublish)
            .await?;
        let made = self.create_release(subject, of, new).await?;
        self.publish_release(subject, of, made.release.id, Seen::Files(&[]))
            .await
    }

    /// Keeps what the tag points to, also when somebody deletes the tag. If
    /// it was done before, publishing has failed after that.
    async fn pin_release(&self, a: &RepoAccess, id: ReleaseId, object: &ObjectId) -> Result<()> {
        let dir = self.repo_path(a.repo.id);
        let pin = release_pin(id);
        match update_cas(&self.runner, &dir, &pin, Some(object), None).await {
            Err(RefUpdateError::Conflict { current }) if current.as_ref() == Some(object) => Ok(()),
            done => done.map_err(ServiceError::internal),
        }
    }

    /// Withdraws a published release, which removes its files.
    pub async fn withdraw_release(
        &self,
        subject: &Subject,
        of: (&str, &str),
        id: ReleaseId,
        reason: &str,
    ) -> Result<Released> {
        let (a, _) = self
            .release_access(subject, of, Action::ReleaseWithdraw)
            .await?;
        let by = person(subject)?;
        let reason = reason.trim();
        if reason.is_empty() {
            let why = "Say why, for those who use it.";
            return Err(ServiceError::invalid("reason", "required", why));
        }
        if reason.chars().count() > MAX_REASON || reason.chars().any(char::is_control) {
            let why = format!("Use at most {MAX_REASON} characters, without line breaks.");
            return Err(ServiceError::invalid("reason", "invalid", why));
        }
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let (state, _) = db::lock(&mut *tx, a.repo.id, id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        match state.as_str() {
            "published" => {}
            "withdrawn" => return Err(is_withdrawn()),
            _ => {
                let why = "It’s a draft, which can be deleted.";
                return Err(ServiceError::conflict(why.to_owned()));
            }
        }
        let assets = db::assets(&mut *tx, &[id]).await?;
        db::withdraw(&mut tx, id, by, reason).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        let files: BTreeSet<String> = assets.into_iter().map(|asset| asset.sha256).collect();
        for sha in files {
            self.drop_unused(&sha).await?;
        }
        let release = db::get(&self.pool, a.repo.id, id).await?;
        let release = release.ok_or(ServiceError::NotFound)?;
        let what = serde_json::json!({ "tag": release.tag, "reason": reason });
        self.audit_release(subject, &a, (id, "release.withdrawn"), what)
            .await;
        self.with_its_assets(release).await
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

/// Why a file with more bytes than this is refused.
#[must_use]
pub fn too_large(most: u64) -> ServiceError {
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

fn is_as_seen(seen: Seen<'_>, version: i32, assets: &[Asset]) -> bool {
    match seen {
        Seen::Version(seen) => seen == version,
        Seen::Files(files) => {
            let seen: BTreeSet<(&str, String)> = files
                .iter()
                .map(|(name, sha)| (name.as_str(), sha.to_ascii_lowercase()))
                .collect();
            let there = assets
                .iter()
                .map(|asset| (asset.name.as_str(), asset.sha256.clone()));
            seen == there.collect()
        }
    }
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
        Some("Its name can’t begin with a dot.")
    } else if name.contains(is_bad) || hidden_chars::any(name) {
        Some("Its name can’t contain invisible characters or any of \" : < > | * ? \\ /")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str, sha256: &str) -> Asset {
        Asset {
            release: ReleaseId::new(),
            name: name.to_owned(),
            sha256: sha256.to_owned(),
            size: 1,
            is_kept: true,
        }
    }

    #[test]
    fn conf_release_01_names_work_on_any_system() {
        for good in ["slath-0.5.0.tar.gz", "SHA256SUMS", "Größe 1.txt", "a"] {
            assert_eq!(problem_with_name(good), None, "{good}");
        }
        for bad in [
            "",
            " a",
            "a ",
            ".",
            "..",
            ".env",
            "a/b",
            "a\\b",
            "a\nb",
            "a:b",
            "a\u{202e}b",
        ] {
            assert!(problem_with_name(bad).is_some(), "{bad:?}");
        }
        assert!(problem_with_name(&"ä".repeat(MAX_NAME)).is_none());
        assert!(problem_with_name(&"a".repeat(MAX_NAME + 1)).is_some());
    }

    #[test]
    fn conf_release_01_only_what_was_seen_is_published() {
        let there = [asset("a", "0a"), asset("b", "0b")];
        let files = |files: &[(&str, &str)]| -> Vec<(String, String)> {
            let files = files.iter();
            files
                .map(|(n, s)| ((*n).to_owned(), (*s).to_owned()))
                .collect()
        };
        for (seen, is_it) in [
            (files(&[("b", "0B"), ("a", "0a")]), true),
            (files(&[("a", "0a")]), false),
            (files(&[("a", "0a"), ("b", "0c")]), false),
            (files(&[("a", "0a"), ("b", "0b"), ("c", "0c")]), false),
            (files(&[]), false),
        ] {
            assert_eq!(is_as_seen(Seen::Files(&seen), 3, &there), is_it, "{seen:?}");
        }
        assert!(is_as_seen(Seen::Files(&[]), 3, &[]));
        assert!(is_as_seen(Seen::Version(3), 3, &there));
        assert!(!is_as_seen(Seen::Version(2), 3, &there));
    }
}
