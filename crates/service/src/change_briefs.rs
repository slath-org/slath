// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Change briefs: what the author of a change version says about it (what
//! it's for, how it does it, how it was checked, and what's missing),
//! shown next to the code as its author's claim.
//!
//! A brief belongs to a change and one of its versions' commits, so a
//! revision that keeps a change's commit keeps its brief. Writing again
//! adds an edit; a version's brief is its newest edit. Everyone who can
//! read the merge request reads its briefs; its author and those who may
//! push its source branch write them, while it's open. Every text is
//! scanned for secrets before anything is stored. The schema is in
//! [`crate::brief_schema`].

use std::collections::{HashMap, HashSet};

use slath_core::authz::{Subject, UserKind};
use slath_db::change_briefs::{Brief, NewBrief};
use slath_db::merge_requests::MergeRequest;

use crate::Services;
use crate::brief_schema::{Coverage, Item, Upload, coverage, stored_items};
use crate::error::{FieldError, Result, ServiceError};
use crate::mr_changes::ChangeInfo;
use crate::repos::RepoAccess;

pub use crate::brief_schema::SCHEMA;

/// An earlier brief seen from a version (or revision) without its own:
/// its items, carried ones at their new places, and which ones carry.
#[derive(Debug, Clone)]
pub struct Carried {
    /// The earlier version's number (`None` for a revision's brief), and
    /// the revision it's in.
    pub from_version: Option<usize>,
    pub from_revision: i32,
    pub items: Vec<Item>,
    pub carries: Vec<bool>,
}

/// A brief as its readers see it.
#[derive(Debug, Clone)]
pub struct ChangeBrief {
    pub brief: Brief,
    pub items: Vec<Item>,
    pub author: Option<String>,
    pub author_is_bot: bool,
    /// The number of the change's first version with this commit (change
    /// briefs).
    pub version: Option<usize>,
    /// Which changed hunks its items point at, when one of them points at
    /// the code: the author's claim, never a requirement.
    pub coverage: Option<Coverage>,
    /// What its items' images are, by attachment ID.
    pub media: HashMap<uuid::Uuid, MediaInfo>,
}

/// An image of a brief as its readers see it.
#[derive(Debug, Clone)]
pub struct MediaInfo {
    pub content_type: String,
    /// The digest of its bytes (of the bytes it had, once removed).
    pub sha256: String,
    /// Who uploaded it: the brief's author when it was saved.
    pub uploader: Option<String>,
    pub uploader_id: Option<slath_core::ids::UserId>,
    pub uploader_is_bot: bool,
    /// Its bytes through the API (token or session), and on the pages.
    pub api_url: String,
    pub url: String,
    /// When it was removed, and by whom while their account exists.
    pub removed: Option<(time::OffsetDateTime, Option<String>)>,
}

/// Where a brief being saved belongs: a change's version (the change's
/// row ID and the version's commit) or a revision, with the revision
/// whose briefs its images count toward.
#[derive(Debug, Clone, Copy)]
enum Slot<'a> {
    Version(uuid::Uuid, &'a str, i32),
    Revision(i32),
}

/// The diff a brief describes: its base (none for a root) and head.
type Range = (Option<String>, String);

fn oid(s: &str) -> Result<slath_git::ObjectId> {
    slath_git::ObjectId::parse(s).map_err(ServiceError::internal)
}

impl Services {
    /// The change `id` names (display ID, a prefix of at least 8
    /// characters, or a version's commit) with its row ID.
    async fn brief_change(&self, m: &MergeRequest, id: &str) -> Result<(uuid::Uuid, ChangeInfo)> {
        let info = self.mr_change(m, id).await?;
        let row = slath_db::mr_changes::changes(&self.pool, m.id)
            .await?
            .into_iter()
            .find(|c| c.display_id == info.display_id)
            .ok_or(ServiceError::NotFound)?;
        Ok((row.id, info))
    }

    /// Whether `subject` may write briefs of `m` now: it's open, and they
    /// are its author or may push to the repository (the rule for
    /// rebinding its commits, so token scopes and archiving apply).
    #[must_use]
    pub fn may_write_brief(subject: &Subject, a: &RepoAccess, m: &MergeRequest) -> bool {
        m.state == "open" && Self::can_rebind(subject, a, m)
    }

    /// Parses `body` for `subject` writing a brief of `m`: the permission,
    /// the state, the size, and the schema.
    fn brief_upload(
        subject: &Subject,
        a: &RepoAccess,
        m: &MergeRequest,
        limit: u64,
        body: &[u8],
    ) -> Result<Upload> {
        if !matches!(subject, Subject::User { .. }) {
            return Err(ServiceError::Unauthenticated);
        }
        if !Self::can_rebind(subject, a, m) {
            return Err(ServiceError::Forbidden);
        }
        if m.state != "open" {
            return Err(crate::conflicts::not_open_as(
                m,
                "This merge request isn't open, so its briefs can't change.",
            ));
        }
        if body.len() as u64 > limit {
            return Err(ServiceError::invalid(
                "body",
                "too_large",
                format!("Send a brief of at most {} KiB.", limit / 1024),
            ));
        }
        Upload::parse(body)
    }

    /// Checks `upload`'s anchors against `range` and its texts for
    /// secrets, and stores it as a new edit.
    async fn store_brief(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        mut upload: Upload,
        range: &Range,
        new: NewBrief<'_>,
    ) -> Result<Brief> {
        if upload.items.iter().any(|i| !i.anchors.is_empty()) {
            let base = range.0.as_deref().map(oid).transpose()?;
            let (diff, _, _) = self
                .parsed_diff(a.repo.id, base.as_ref(), &oid(&range.1)?)
                .await?;
            upload.locate(&diff)?;
        }
        self.refuse_secrets(upload.texts())?;
        let items = serde_json::to_value(&upload.items).map_err(ServiceError::internal)?;
        let origin = self.origin_of(subject, &a.repo).await?;
        slath_db::change_briefs::insert(
            &self.pool,
            &NewBrief {
                origin: origin.as_str(),
                items: &items,
                ..new
            },
        )
        .await
        .map_err(Into::into)
    }

    /// Writes a brief (`body` is its JSON) for a version of a change.
    pub async fn write_change_brief(
        &self,
        subject: &Subject,
        (ns, repo, number): (&str, &str, i32),
        change: &str,
        body: &[u8],
    ) -> Result<ChangeBrief> {
        let (a, m) = self.mr(subject, ns, repo, number).await?;
        let (change_id, info) = self.brief_change(&m, change).await?;
        let upload =
            Self::brief_upload(subject, &a, &m, self.config.limits.brief_max_bytes.0, body)?;
        if upload.revision.is_some() {
            return Err(ServiceError::invalid(
                "/revision",
                "invalid",
                "A change's brief is for a version: send commit, not revision.",
            ));
        }
        let v = match &upload.commit {
            None => info.versions.last().ok_or(ServiceError::NotFound)?,
            Some(c) => info
                .versions
                .iter()
                .find(|v| &v.commit_oid == c)
                .ok_or_else(|| {
                    ServiceError::invalid(
                        "/commit",
                        "commit",
                        "Name the commit of one of this change's versions.",
                    )
                })?,
        };
        let Subject::User { id: author, .. } = subject else {
            return Err(ServiceError::Unauthenticated);
        };
        let commit = v.commit_oid.clone();
        self.check_media(
            subject,
            &a,
            &m,
            &upload,
            Slot::Version(change_id, &commit, v.revision),
        )
        .await?;
        // Anchors point into this version's own diff (parent to commit).
        let range = (v.parent_oid.clone(), commit.clone());
        let new = NewBrief {
            mr_id: m.id,
            change_id: Some(change_id),
            revision_seq: None,
            commit_oid: &commit,
            author_id: *author,
            origin: "",
            items: &serde_json::Value::Null,
        };
        let brief = self.store_brief(subject, &a, upload, &range, new).await?;
        let mut view = [self.brief_view(Some(&info), brief).await?];
        self.add_coverage(&m, Some(&info), &mut view).await?;
        self.add_media(&m, &mut view).await?;
        let [view] = view;
        Ok(view)
    }

    /// Writes a merge request's brief (`body` is its JSON) for a revision
    /// (its current one without `revision`): the behavioral view across
    /// its changes, whose anchors point into the revision's diff.
    pub async fn write_mr_brief(
        &self,
        subject: &Subject,
        (ns, repo, number): (&str, &str, i32),
        body: &[u8],
    ) -> Result<ChangeBrief> {
        let (a, m) = self.mr(subject, ns, repo, number).await?;
        let upload =
            Self::brief_upload(subject, &a, &m, self.config.limits.brief_max_bytes.0, body)?;
        if upload.commit.is_some() {
            return Err(ServiceError::invalid(
                "/commit",
                "invalid",
                "A merge request's brief is for a revision: send revision, not commit.",
            ));
        }
        let seq = upload.revision.unwrap_or(m.revisions);
        if seq < 1 || seq > m.revisions {
            return Err(ServiceError::invalid(
                "/revision",
                "invalid",
                "Name one of this merge request's revisions.",
            ));
        }
        let Subject::User { id: author, .. } = subject else {
            return Err(ServiceError::Unauthenticated);
        };
        self.check_media(subject, &a, &m, &upload, Slot::Revision(seq))
            .await?;
        let range = self.revision_diff(&m, seq).await?;
        let new = NewBrief {
            mr_id: m.id,
            change_id: None,
            revision_seq: Some(seq),
            commit_oid: &range.1,
            author_id: *author,
            origin: "",
            items: &serde_json::Value::Null,
        };
        let brief = self.store_brief(subject, &a, upload, &range, new).await?;
        let mut view = [self.brief_view(None, brief).await?];
        self.add_coverage(&m, None, &mut view).await?;
        self.add_media(&m, &mut view).await?;
        let [view] = view;
        Ok(view)
    }

    async fn brief_view(&self, info: Option<&ChangeInfo>, brief: Brief) -> Result<ChangeBrief> {
        let author = match brief.author_id {
            Some(id) => slath_db::users::get(&self.pool, id).await?,
            None => None,
        };
        Ok(ChangeBrief {
            version: info.and_then(|info| {
                info.versions
                    .iter()
                    .find(|v| v.commit_oid == brief.commit_oid)
                    .map(|v| v.number)
            }),
            author_is_bot: author.as_ref().is_some_and(|u| u.kind == UserKind::Bot),
            author: author.map(|u| u.name),
            items: stored_items(&brief.items),
            coverage: None,
            media: HashMap::new(),
            brief,
        })
    }

    /// Checks the images of `upload`, saved by `subject` into `slot`:
    /// the repository's `claim_media` lets them show images; each one is
    /// a still PNG, JPEG, WebP, or GIF attachment of the repository that
    /// they uploaded and that wasn't removed; and an item, and the briefs
    /// of the slot's revision together, stay within their limits.
    async fn check_media(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        m: &MergeRequest,
        upload: &Upload,
        slot: Slot<'_>,
    ) -> Result<()> {
        if upload.items.iter().all(|i| i.media.is_empty()) {
            return Ok(());
        }
        let Subject::User { id: me, kind, .. } = subject else {
            return Err(ServiceError::Unauthenticated);
        };
        let refused = match a.repo.claim_media.as_str() {
            "everyone" => None,
            "people" if *kind != UserKind::Bot => None,
            "people" => Some("This repository doesn't take images in bots' briefs."),
            _ => Some("This repository doesn't take images in briefs."),
        };
        let limit = self.config.limits.brief_item_media;
        let mut errors = Vec::new();
        for (i, item) in upload.items.iter().enumerate() {
            if item.media.is_empty() {
                continue;
            }
            if let Some(msg) = refused {
                errors.push(FieldError::new(&format!("/items/{i}/media"), "media", msg));
            } else if item.media.len() > limit {
                errors.push(FieldError::new(
                    &format!("/items/{i}/media"),
                    "too_many",
                    format!("Show at most {limit} images with one item."),
                ));
            }
        }
        if !errors.is_empty() {
            return Err(ServiceError::Invalid(errors));
        }
        let ids: Vec<uuid::Uuid> = upload
            .items
            .iter()
            .flat_map(|i| {
                i.media
                    .iter()
                    .filter_map(crate::brief_schema::Media::attachment)
            })
            .collect();
        let found: HashMap<uuid::Uuid, slath_db::blobs::Attachment> =
            slath_db::blobs::attachments(&self.pool, a.repo.id, &ids)
                .await?
                .into_iter()
                .map(|x| (x.id, x))
                .collect();
        for (i, item) in upload.items.iter().enumerate() {
            for (j, media) in item.media.iter().enumerate() {
                let Some(id) = media.attachment() else {
                    continue;
                };
                let msg = match found.get(&id) {
                    None => Some(("attachment", "This isn't an attachment of this repository.")),
                    Some(x) if x.uploader_id != Some(*me) => Some((
                        "attachment",
                        "Show images you uploaded yourself: a brief is its author's claim.",
                    )),
                    Some(x) if x.removed.is_some() => Some(("removed", "This image was removed.")),
                    Some(x) if !x.content_type.starts_with("image/") => {
                        Some(("format", "Show a PNG, JPEG, WebP, or GIF image."))
                    }
                    Some(x) if x.animated => Some((
                        "animated",
                        "Show a still image: animated ones aren't shown in briefs.",
                    )),
                    Some(_) => None,
                };
                if let Some((code, msg)) = msg {
                    errors.push(FieldError::new(
                        &format!("/items/{i}/media/{j}/id"),
                        code,
                        msg,
                    ));
                }
            }
        }
        if !errors.is_empty() {
            return Err(ServiceError::Invalid(errors));
        }
        let mut all: HashSet<uuid::Uuid> = ids.into_iter().collect();
        all.extend(self.revision_media(m, slot).await?);
        let max = self.config.limits.brief_revision_media;
        if all.len() > max {
            return Err(ServiceError::invalid(
                "/items",
                "too_many",
                format!(
                    "The briefs of one revision show at most {max} images together; this one \
                     would make {}.",
                    all.len()
                ),
            ));
        }
        Ok(())
    }

    /// The images the other briefs of `slot`'s revision show: its own
    /// brief and those of the change versions it contains (each change's
    /// newest version pushed up to then), each by its newest edit.
    async fn revision_media(
        &self,
        m: &MergeRequest,
        slot: Slot<'_>,
    ) -> Result<HashSet<uuid::Uuid>> {
        let seq = match slot {
            Slot::Version(_, _, r) | Slot::Revision(r) => r,
        };
        let mut contained: HashMap<uuid::Uuid, (i32, String)> = HashMap::new();
        for v in slath_db::mr_changes::versions(&self.pool, m.id).await? {
            let Some(change) = v.change_id else { continue };
            if v.revision_seq > seq {
                continue;
            }
            let newer = contained
                .get(&change)
                .is_none_or(|(r, _)| *r <= v.revision_seq);
            if newer {
                contained.insert(change, (v.revision_seq, v.commit_oid));
            }
        }
        // Newest edit of each brief (rows are oldest first).
        let mut newest: HashMap<(Option<uuid::Uuid>, Option<i32>, String), Brief> = HashMap::new();
        for b in slath_db::change_briefs::for_mr(&self.pool, m.id).await? {
            newest.insert((b.change_id, b.revision_seq, b.commit_oid.clone()), b);
        }
        let mut out = HashSet::new();
        for ((change, revision, commit), b) in newest {
            let counts = match (change, revision) {
                (Some(c), _) => {
                    contained.get(&c).is_some_and(|(_, oid)| *oid == commit)
                        && !matches!(slot, Slot::Version(sc, sv, _) if sc == c && sv == commit)
                }
                (None, Some(r)) => r == seq && !matches!(slot, Slot::Revision(_)),
                (None, None) => false,
            };
            if counts {
                out.extend(stored_items(&b.items).iter().flat_map(|i| {
                    i.media
                        .iter()
                        .filter_map(crate::brief_schema::Media::attachment)
                }));
            }
        }
        Ok(out)
    }

    /// Looks up the images of `briefs` (one query for all of them).
    async fn add_media(&self, m: &MergeRequest, briefs: &mut [ChangeBrief]) -> Result<()> {
        let ids: Vec<uuid::Uuid> = briefs
            .iter()
            .flat_map(|b| b.items.iter())
            .flat_map(|i| {
                i.media
                    .iter()
                    .filter_map(crate::brief_schema::Media::attachment)
            })
            .collect();
        if ids.is_empty() {
            return Ok(());
        }
        let repo = slath_db::repos::get(&self.pool, m.repo_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        let mut users: HashMap<slath_core::ids::UserId, Option<slath_db::users::User>> =
            HashMap::new();
        let mut found = HashMap::new();
        for x in slath_db::blobs::attachments(&self.pool, repo.id, &ids).await? {
            for id in [x.uploader_id, x.removed.as_ref().and_then(|r| r.by)]
                .into_iter()
                .flatten()
            {
                if let std::collections::hash_map::Entry::Vacant(e) = users.entry(id) {
                    e.insert(slath_db::users::get(&self.pool, id).await?);
                }
            }
            let user = |id: Option<slath_core::ids::UserId>| {
                id.and_then(|id| users.get(&id).cloned().flatten())
            };
            let uploader = user(x.uploader_id);
            found.insert(
                x.id,
                MediaInfo {
                    content_type: x.content_type.clone(),
                    sha256: x
                        .blob_sha256
                        .clone()
                        .or_else(|| x.removed.as_ref().map(|r| r.sha256.clone()))
                        .unwrap_or_default(),
                    uploader_is_bot: uploader.as_ref().is_some_and(|u| u.kind == UserKind::Bot),
                    uploader: uploader.map(|u| u.name),
                    uploader_id: x.uploader_id,
                    api_url: format!(
                        "/api/v1/repos/{}/{}/attachments/{}",
                        repo.namespace, repo.name, x.id
                    ),
                    url: crate::attachments::attachment_path(&repo.namespace, &repo.name, &x),
                    removed: x
                        .removed
                        .as_ref()
                        .map(|r| (r.at, user(r.by).map(|u| u.name))),
                },
            );
        }
        for b in briefs {
            for media in b.items.iter().flat_map(|i| i.media.iter()) {
                if let Some(id) = media.attachment()
                    && let Some(info) = found.get(&id)
                {
                    b.media.insert(id, info.clone());
                }
            }
        }
        Ok(())
    }

    /// The diff brief edit `b` describes: its version's (parent to commit,
    /// from `info`) or its revision's (merge base to head).
    async fn brief_range(
        &self,
        m: &MergeRequest,
        info: Option<&ChangeInfo>,
        b: &Brief,
    ) -> Result<Option<Range>> {
        if let Some(seq) = b.revision_seq {
            return Ok(Some(self.revision_diff(m, seq).await?));
        }
        Ok(info
            .and_then(|i| i.versions.iter().find(|v| v.commit_oid == b.commit_oid))
            .map(|v| (v.parent_oid.clone(), v.commit_oid.clone())))
    }

    /// The coverage of each of `briefs` whose items point at the code,
    /// over the diff it describes (each diff read once).
    async fn add_coverage(
        &self,
        m: &MergeRequest,
        info: Option<&ChangeInfo>,
        briefs: &mut [ChangeBrief],
    ) -> Result<()> {
        let mut diffs = std::collections::HashMap::new();
        for b in briefs.iter_mut() {
            if b.items.iter().all(|i| i.anchors.is_empty()) {
                continue;
            }
            let Some(range) = self.brief_range(m, info, &b.brief).await? else {
                continue;
            };
            if !diffs.contains_key(&range) {
                let base = range.0.as_deref().map(oid).transpose()?;
                let d = self
                    .diff_with_inventory(m.repo_id, base.as_ref(), &oid(&range.1)?)
                    .await?;
                diffs.insert(range.clone(), d);
            }
            if let Some((diff, inv)) = diffs.get(&range) {
                b.coverage = Some(coverage(diff, inv, &b.items));
            }
        }
        Ok(())
    }

    /// Which of `items`, written for the diff `from`, carry to the diff
    /// `to`, with their anchors moved there. An item carries when it
    /// points at the code and every anchor survives: a file still in the
    /// new diff, and lines that map there (as threads' lines do) and are
    /// shown in it with the same SHA-256.
    async fn carry_items(
        &self,
        m: &MergeRequest,
        mut items: Vec<Item>,
        from: &Range,
        to: &Range,
    ) -> Result<(Vec<Item>, Vec<bool>)> {
        let base = to.0.as_deref().map(oid).transpose()?;
        let (diff, _, _) = self
            .parsed_diff(m.repo_id, base.as_ref(), &oid(&to.1)?)
            .await?;
        let dir = self.repo_path(m.repo_id);
        let mut carries = Vec::with_capacity(items.len());
        for item in &mut items {
            let mut ok = !item.anchors.is_empty();
            for a in &mut item.anchors {
                if !ok {
                    break;
                }
                let Some(lines) = a.lines() else {
                    ok = diff.files.iter().any(|f| f.path() == a.path.as_bytes());
                    continue;
                };
                let (old, new) = match a.side() {
                    crate::brief_schema::Side::New => (Some(from.1.as_str()), Some(to.1.as_str())),
                    crate::brief_schema::Side::Old => (from.0.as_deref(), to.0.as_deref()),
                };
                let (Some(old), Some(new)) = (old, new) else {
                    ok = false;
                    continue;
                };
                let mapped = slath_git::linemap::carry(
                    &self.runner,
                    &dir,
                    (&oid(old)?, &oid(new)?),
                    a.path.as_bytes(),
                    lines,
                )
                .await
                .map_err(ServiceError::internal)?;
                let Some((path, s, e)) = mapped else {
                    ok = false;
                    continue;
                };
                let mut moved = crate::brief_schema::Anchor {
                    path: String::from_utf8_lossy(&path).into_owned(),
                    start: Some(s),
                    end: (e != s).then_some(e),
                    line_hash: None,
                    ..a.clone()
                };
                ok = crate::brief_schema::locate(&diff, &mut moved).is_ok()
                    && moved.line_hash == a.line_hash;
                if ok {
                    *a = moved;
                }
            }
            carries.push(ok);
        }
        Ok((items, carries))
    }

    /// For version `commit` of `change` without a brief of its own: the
    /// brief of the newest earlier version with one, and which of its
    /// items carry forward ([`Services::carry_items`]).
    pub async fn carried_brief(
        &self,
        m: &MergeRequest,
        change: &str,
        commit: &str,
    ) -> Result<Option<Carried>> {
        let (change_id, info) = self.brief_change(m, change).await?;
        let Some(at) = info.versions.iter().position(|v| v.commit_oid == commit) else {
            return Ok(None);
        };
        let briefs = slath_db::change_briefs::list(&self.pool, change_id, None, 1000).await?;
        if briefs.iter().any(|b| b.commit_oid == commit) {
            return Ok(None);
        }
        // The newest earlier version with a brief, and its newest edit.
        let Some((from, brief)) = info.versions[..at].iter().rev().find_map(|v| {
            briefs
                .iter()
                .find(|b| b.commit_oid == v.commit_oid)
                .map(|b| (v, b.clone()))
        }) else {
            return Ok(None);
        };
        let to = &info.versions[at];
        let (items, carries) = self
            .carry_items(
                m,
                stored_items(&brief.items),
                &(from.parent_oid.clone(), from.commit_oid.clone()),
                &(to.parent_oid.clone(), to.commit_oid.clone()),
            )
            .await?;
        Ok(Some(Carried {
            from_version: Some(from.number),
            from_revision: from.revision,
            items,
            carries,
        }))
    }

    /// For revision `seq` of `m` without a brief of its own: the brief of
    /// the newest earlier revision with one, and which of its items carry
    /// forward.
    pub async fn carried_mr_brief(&self, m: &MergeRequest, seq: i32) -> Result<Option<Carried>> {
        let briefs =
            slath_db::change_briefs::list_for_revisions(&self.pool, m.id, None, 1000).await?;
        if briefs.iter().any(|b| b.revision_seq == Some(seq)) {
            return Ok(None);
        }
        // The newest earlier revision with a brief, and its newest edit
        // (the list is newest first).
        let Some(from_seq) = briefs
            .iter()
            .filter_map(|b| b.revision_seq)
            .filter(|r| *r < seq)
            .max()
        else {
            return Ok(None);
        };
        let Some(brief) = briefs.iter().find(|b| b.revision_seq == Some(from_seq)) else {
            return Ok(None);
        };
        let from = self.revision_diff(m, from_seq).await?;
        let to = self.revision_diff(m, seq).await?;
        let (items, carries) = self
            .carry_items(m, stored_items(&brief.items), &from, &to)
            .await?;
        Ok(Some(Carried {
            from_version: None,
            from_revision: from_seq,
            items,
            carries,
        }))
    }

    /// The places a brief can point at, in its notation: those of the
    /// latest version's diff of `change`, or of the current revision's
    /// diff for the merge request's own brief.
    pub async fn brief_diff_places(
        &self,
        m: &MergeRequest,
        change: Option<&str>,
    ) -> Result<Vec<String>> {
        let range = match change {
            Some(c) => {
                let (_, info) = self.brief_change(m, c).await?;
                let v = info.versions.last().ok_or(ServiceError::NotFound)?;
                (v.parent_oid.clone(), v.commit_oid.clone())
            }
            None => self.revision_diff(m, m.revisions).await?,
        };
        let base = range.0.as_deref().map(oid).transpose()?;
        let (diff, _, _) = self
            .parsed_diff(m.repo_id, base.as_ref(), &oid(&range.1)?)
            .await?;
        Ok(crate::brief_schema::places(&diff))
    }

    /// A change's briefs, newest first, for everyone who can read the
    /// merge request; with `commit`, only that version's.
    pub async fn change_briefs(
        &self,
        subject: &Subject,
        (ns, repo, number): (&str, &str, i32),
        change: &str,
        commit: Option<&str>,
        want: usize,
    ) -> Result<Vec<ChangeBrief>> {
        let (_, m) = self.mr(subject, ns, repo, number).await?;
        self.mr_change_briefs(&m, change, commit, want).await
    }

    /// The same for a merge request the caller may read.
    pub async fn mr_change_briefs(
        &self,
        m: &MergeRequest,
        change: &str,
        commit: Option<&str>,
        want: usize,
    ) -> Result<Vec<ChangeBrief>> {
        let (change_id, info) = self.brief_change(m, change).await?;
        let rows = slath_db::change_briefs::list(
            &self.pool,
            change_id,
            commit,
            i64::try_from(want).unwrap_or(i64::MAX),
        )
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for b in rows {
            out.push(self.brief_view(Some(&info), b).await?);
        }
        self.add_coverage(m, Some(&info), &mut out).await?;
        self.add_media(m, &mut out).await?;
        Ok(out)
    }

    /// A merge request's revision briefs, newest first, for everyone who
    /// can read it; with `revision`, only that revision's.
    pub async fn mr_briefs(
        &self,
        subject: &Subject,
        (ns, repo, number): (&str, &str, i32),
        revision: Option<i32>,
        want: usize,
    ) -> Result<Vec<ChangeBrief>> {
        let (_, m) = self.mr(subject, ns, repo, number).await?;
        self.mr_revision_briefs(&m, revision, want).await
    }

    /// The same for a merge request the caller may read.
    pub async fn mr_revision_briefs(
        &self,
        m: &MergeRequest,
        revision: Option<i32>,
        want: usize,
    ) -> Result<Vec<ChangeBrief>> {
        let rows = slath_db::change_briefs::list_for_revisions(
            &self.pool,
            m.id,
            revision,
            i64::try_from(want).unwrap_or(i64::MAX),
        )
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for b in rows {
            out.push(self.brief_view(None, b).await?);
        }
        self.add_coverage(m, None, &mut out).await?;
        self.add_media(m, &mut out).await?;
        Ok(out)
    }
}
