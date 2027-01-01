// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Private reports of security problems.
//!
//! Only the reporter, the maintainers, and people they add know of a report.
//! For everyone else it's the same as one that doesn't exist, whatever they
//! may do with the repository otherwise. That includes the credentials of
//! those who may see it: a token needs a scope that no other one covers.
//! Once a report is published, it's an issue like any other.

use serde_json::json;
use slath_core::authz::{Action, Role, Subject, UserKind};
use slath_core::ids::{RepoId, ReportId, UserId};
use slath_db::reports::{self as db, Comment, Event, File, Person, Report, Text, Whose};
use uuid::Uuid;

use crate::attachments::{MetadataWarning, percent_encode};
use crate::audit::Target;
use crate::blobs::{BlobStore, Staged};
use crate::error::{Result, ServiceError};
use crate::issues::{check_title, issue_from};
use crate::notifications::user_subject;
use crate::repos::RepoAccess;
use crate::{ConflictCode, Services};

/// Why a report is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Fixed,
    NotAProblem,
    Duplicate,
    /// By the reporter.
    Withdrawn,
}

impl Reason {
    pub const ALL: [Self; 4] = [
        Self::Fixed,
        Self::NotAProblem,
        Self::Duplicate,
        Self::Withdrawn,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fixed => "fixed",
            Self::NotAProblem => "not_a_problem",
            Self::Duplicate => "duplicate",
            Self::Withdrawn => "withdrawn",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|reason| reason.as_str() == s)
    }
}

/// A report, and what the subject may do with it.
#[derive(Debug, Clone)]
pub struct Seen {
    pub report: Report,
    /// Change its texts, and close it.
    pub can_edit: bool,
    pub can_comment: bool,
    /// Add people, close it for any reason, and publish it.
    pub can_manage: bool,
}

/// Everything about a report.
#[derive(Debug, Clone)]
pub struct Whole {
    pub people: Vec<Person>,
    pub comments: Vec<Comment>,
    pub events: Vec<Event>,
    pub files: Vec<File>,
}

/// Refuses in the same way whether there's no such report, or only none for
/// this subject.
fn hidden(e: ServiceError) -> ServiceError {
    match e {
        ServiceError::Forbidden | ServiceError::Unauthenticated => ServiceError::NotFound,
        e => e,
    }
}

fn account(subject: &Subject) -> Option<(UserId, UserKind)> {
    match subject {
        Subject::User { id, kind, .. } => Some((*id, *kind)),
        _ => None,
    }
}

/// Whether the subject sees every report of a repository: maintainers do,
/// also where nothing can be changed any more. Bots never do.
fn sees_all(subject: &Subject, a: &RepoAccess) -> bool {
    account(subject).is_some_and(|(_, kind)| kind == UserKind::Human)
        && a.ctx.role >= Some(Role::Maintain)
        && a.can(subject, Action::ReportRead)
}

fn manages(subject: &Subject, a: &RepoAccess) -> bool {
    sees_all(subject, a) && a.can(subject, Action::ReportManage)
}

impl Services {
    /// Lets people file private reports in a repository, or no longer.
    pub async fn set_private_reports(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        on: bool,
    ) -> Result<()> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoSettings)
            .await?;
        if db::turn(&self.pool, a.repo.id, on).await? {
            let what = if on {
                "reports.enabled"
            } else {
                "reports.disabled"
            };
            let target = Target::new("repository", Some(*a.repo.id.as_uuid()));
            self.audit(
                subject,
                what,
                target.in_repo(*a.repo.id.as_uuid()),
                json!({}),
            )
            .await;
        }
        Ok(())
    }

    /// Reports that the subject sees, and how many of those are open and
    /// how many aren't.
    pub async fn reports(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        is_open: bool,
        part: (i64, i64),
    ) -> Result<(RepoAccess, Vec<Report>, (i64, i64))> {
        let a = self
            .repo_access(subject, ns, repo, Action::ReportRead)
            .await
            .map_err(hidden)?;
        let whose = whose(subject, &a).ok_or(ServiceError::NotFound)?;
        let counts = db::counts(&self.pool, a.repo.id, whose).await?;
        let reports = db::list(&self.pool, a.repo.id, whose, is_open, part).await?;
        Ok((a, reports, counts))
    }

    /// How many reports the subject sees that are open, if they see any.
    pub async fn open_reports(&self, subject: &Subject, a: &RepoAccess) -> Result<Option<i64>> {
        let Some(whose) = whose(subject, a) else {
            return Ok(None);
        };
        let (open, rest) = db::counts(&self.pool, a.repo.id, whose).await?;
        Ok((open + rest > 0).then_some(open))
    }

    /// One report, for those who may know of it.
    pub async fn report(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        id: ReportId,
    ) -> Result<(RepoAccess, Seen)> {
        let a = self
            .repo_access(subject, ns, repo, Action::ReportRead)
            .await
            .map_err(hidden)?;
        let seen = self.report_in(subject, &a, id).await?;
        Ok((a, seen))
    }

    /// The same where the caller has checked who may read any report.
    pub(crate) async fn report_in(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        id: ReportId,
    ) -> Result<Seen> {
        let (user, _) = account(subject).ok_or(ServiceError::NotFound)?;
        let report = db::get(&self.pool, a.repo.id, id).await?;
        let report = report.ok_or(ServiceError::NotFound)?;
        let is_own = report.reporter_id == Some(user);
        if !is_own && !sees_all(subject, a) && !db::is_added(&self.pool, id, user).await? {
            return Err(ServiceError::NotFound);
        }
        let is_there = report.state != "published";
        let can_comment = is_there && a.can(subject, Action::ReportComment);
        let can_manage = is_there && manages(subject, a);
        Ok(Seen {
            can_edit: can_manage || (is_own && can_comment),
            can_comment,
            can_manage,
            report,
        })
    }

    /// The people, comments, events, and files of a report that the subject
    /// has got from [`Self::report`].
    pub async fn whole_report(&self, seen: &Seen) -> Result<Whole> {
        let id = seen.report.id;
        let (people, comments, events, files) = tokio::try_join!(
            db::people(&self.pool, id),
            db::comments(&self.pool, id),
            db::events(&self.pool, id),
            db::files(&self.pool, id)
        )?;
        Ok(Whole {
            people,
            comments,
            events,
            files,
        })
    }

    /// Whether the subject can file a report here now, before they write one.
    pub async fn can_report(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
    ) -> Result<RepoAccess> {
        let a = self
            .repo_access(subject, ns, repo, Action::ReportCreate)
            .await?;
        if !a.repo.private_reports {
            return Err(ServiceError::NotFound);
        }
        Ok(a)
    }

    pub async fn create_report(
        &self,
        subject: &Subject,
        of: (&str, &str),
        (title, body): (&str, &str),
    ) -> Result<Report> {
        let a = self.can_report(subject, of).await?;
        self.require_confirmed(subject).await?;
        let (user, _) = account(subject).ok_or(ServiceError::Unauthenticated)?;
        let title = check_title(title)?;
        self.check_body("body", body)?;
        let text = Text {
            title: &title,
            body,
            origin: self.origin_of(subject, &a.repo).await?,
        };
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        self.check_reports_of_a_day(&mut tx, user).await?;
        let id = db::insert(&mut *tx, a.repo.id, user, text).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        let report = db::get(&self.pool, a.repo.id, id).await?;
        let report = report.ok_or(ServiceError::NotFound)?;
        self.notify_report(user, &a, id).await;
        Ok(report)
    }

    /// The next one of the same account waits until the transaction ends.
    async fn check_reports_of_a_day(
        &self,
        tx: &mut sqlx::PgConnection,
        user: UserId,
    ) -> Result<()> {
        let most = i64::from(self.config.limits.reports_per_day.max(1));
        slath_db::users::lock(&mut *tx, user).await?;
        crate::per_day::check(db::nth_newest_of(tx, user, most).await?)
    }

    pub async fn edit_report(
        &self,
        subject: &Subject,
        of: (&str, &str),
        id: ReportId,
        (title, body): (Option<&str>, Option<&str>),
    ) -> Result<()> {
        let (a, seen) = self.changeable(subject, of, id).await?;
        if !seen.can_edit {
            return Err(a.refusal());
        }
        let (user, _) = account(subject).ok_or(ServiceError::Unauthenticated)?;
        let old = &seen.report;
        let title = check_title(title.unwrap_or(&old.title))?;
        let body = body.unwrap_or(&old.body);
        if title == old.title && body == old.body {
            return Ok(());
        }
        self.check_body("body", body)?;
        let text = Text {
            title: &title,
            body,
            origin: self.origin_of(subject, &a.repo).await?,
        };
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        still_there(&mut tx, id).await?;
        db::set_text(&mut *tx, id, text).await?;
        if title != old.title {
            let data = json!({"from": old.title, "to": title});
            db::insert_event(&mut *tx, id, user, "renamed", &data).await?;
        }
        tx.commit().await.map_err(ServiceError::internal)
    }

    pub async fn comment_on_report(
        &self,
        subject: &Subject,
        of: (&str, &str),
        id: ReportId,
        body: &str,
    ) -> Result<Uuid> {
        let (a, seen) = self.changeable(subject, of, id).await?;
        if !seen.can_comment {
            return Err(a.refusal());
        }
        self.require_confirmed(subject).await?;
        let (user, _) = account(subject).ok_or(ServiceError::Unauthenticated)?;
        self.check_comment(body)?;
        let origin = self.origin_of(subject, &a.repo).await?;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        still_there(&mut tx, id).await?;
        let comment = db::insert_comment(&mut *tx, id, user, body, origin).await?;
        db::touch(&mut *tx, id).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        self.notify_report(user, &a, id).await;
        Ok(comment)
    }

    /// Whether the subject may change this comment: it's there, and theirs.
    pub async fn own_report_comment(
        &self,
        subject: &Subject,
        of: (&str, &str),
        (id, comment): (ReportId, Uuid),
    ) -> Result<(RepoAccess, UserId)> {
        let (a, seen) = self.changeable(subject, of, id).await?;
        let (user, _) = account(subject).ok_or(ServiceError::Unauthenticated)?;
        let comments = db::comments(&self.pool, id).await?;
        let found = comments.iter().find(|c| c.id == comment);
        let found = found.ok_or(ServiceError::NotFound)?;
        if !seen.can_comment || found.author_id != Some(user) {
            return Err(a.refusal());
        }
        Ok((a, user))
    }

    /// Replaces the text of a comment of one's own, or deletes the comment
    /// without one.
    pub async fn change_report_comment(
        &self,
        subject: &Subject,
        of: (&str, &str),
        (id, comment): (ReportId, Uuid),
        body: Option<&str>,
    ) -> Result<()> {
        let (a, user) = self.own_report_comment(subject, of, (id, comment)).await?;
        let text = match body {
            Some(body) => {
                self.check_comment(body)?;
                Some((body, self.origin_of(subject, &a.repo).await?))
            }
            None => None,
        };
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        still_there(&mut tx, id).await?;
        let done = match text {
            Some((body, origin)) => {
                db::edit_comment(&mut *tx, (id, comment), user, body, origin).await?
            }
            None => db::delete_comment(&mut *tx, (id, comment), user).await?,
        };
        if !done {
            return Err(ServiceError::NotFound);
        }
        db::touch(&mut *tx, id).await?;
        tx.commit().await.map_err(ServiceError::internal)
    }

    /// Checks that the subject may add files to a report, before any of an
    /// upload is read.
    pub async fn report_upload_access(
        &self,
        subject: &Subject,
        of: (&str, &str),
        id: ReportId,
    ) -> Result<()> {
        let (a, seen) = self.changeable(subject, of, id).await?;
        self.require_confirmed(subject).await?;
        if seen.can_comment {
            Ok(())
        } else {
            Err(a.refusal())
        }
    }

    /// Adds a file to a report, which only those get who see the report.
    /// Returns the warnings about an image's metadata, too.
    pub async fn add_report_file(
        &self,
        subject: &Subject,
        of: (&str, &str),
        id: ReportId,
        (name, staged): (&str, Staged),
    ) -> Result<(File, Vec<MetadataWarning>)> {
        self.report_upload_access(subject, of, id).await?;
        let (a, _) = self.report(subject, of, id).await?;
        let (user, _) = account(subject).ok_or(ServiceError::Unauthenticated)?;
        let ready = self.prepare_file(&a.repo, name, staged).await?;
        let size = ready.staged.size_i64();
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        still_there(&mut tx, id).await?;
        let file = File {
            id: Uuid::now_v7(),
            sha256: self.store_blob(&mut tx, ready.staged).await?,
            filename: ready.filename,
            content_type: ready.content_type.to_owned(),
            size,
            is_animated: ready.animated,
        };
        db::insert_file(&mut *tx, id, user, &file).await?;
        db::touch(&mut *tx, id).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        Ok((file, ready.warnings))
    }

    pub async fn report_file(
        &self,
        subject: &Subject,
        of: (&str, &str),
        (id, file): (ReportId, Uuid),
    ) -> Result<(File, tokio::fs::File)> {
        self.report(subject, of, id).await?;
        let files = db::files(&self.pool, id).await?;
        let found = files.into_iter().find(|f| f.id == file);
        let found = found.ok_or(ServiceError::NotFound)?;
        let opened = self.blobs.open(&found.sha256).await;
        let content = opened.map_err(ServiceError::internal)?;
        let content =
            content.ok_or_else(|| ServiceError::internal("a report's file is missing"))?;
        Ok((found, content))
    }

    /// Closes a report for a reason, or opens it again without one. The
    /// reporter can only withdraw it, and take that back.
    pub async fn close_report(
        &self,
        subject: &Subject,
        of: (&str, &str),
        id: ReportId,
        reason: Option<Reason>,
    ) -> Result<()> {
        let (a, seen) = self.changeable(subject, of, id).await?;
        let is_withdrawal = match reason {
            Some(reason) => reason == Reason::Withdrawn,
            None => seen.report.state_reason.as_deref() == Some(Reason::Withdrawn.as_str()),
        };
        let (user, _) = account(subject).ok_or(ServiceError::Unauthenticated)?;
        let is_own = seen.report.reporter_id == Some(user);
        // Nobody else can withdraw what somebody has reported.
        let may = if is_withdrawal {
            seen.can_edit && (is_own || reason.is_none())
        } else {
            seen.can_manage
        };
        if !may {
            return Err(a.refusal());
        }
        let reason = reason.map(Reason::as_str);
        if seen.report.state_reason.as_deref() == reason {
            return Ok(());
        }
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        still_there(&mut tx, id).await?;
        db::set_closed(&mut *tx, id, reason).await?;
        let (kind, data) = match reason {
            Some(reason) => ("closed", json!({ "reason": reason })),
            None => ("reopened", json!({})),
        };
        db::insert_event(&mut *tx, id, user, kind, &data).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        self.notify_report(user, &a, id).await;
        Ok(())
    }

    /// Lets somebody see a report, who can read the repository already.
    pub async fn add_to_report(
        &self,
        subject: &Subject,
        of: (&str, &str),
        id: ReportId,
        name: &str,
    ) -> Result<()> {
        let (a, by) = self.managed(subject, of, id).await?;
        let nobody = || {
            let why = "Nobody with this name can read the repository.";
            ServiceError::invalid("name", "not_found", why)
        };
        let name = name.trim().trim_start_matches('@');
        let found = slath_db::users::get_by_name(&self.pool, name).await?;
        let user = found.ok_or_else(nobody)?;
        if !self.can_be_told(user.id, a.repo.id).await {
            return Err(nobody());
        }
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        still_there(&mut tx, id).await?;
        if !db::add_person(&mut *tx, id, user.id, by).await? {
            return Ok(());
        }
        let data = json!({ "name": user.name });
        db::insert_event(&mut *tx, id, by, "person_added", &data).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        self.audit_report(subject, &a, id, "report.person_added", user.id)
            .await;
        self.notify_report(by, &a, id).await;
        Ok(())
    }

    /// Whether somebody could read a report once they're added.
    async fn can_be_told(&self, user: UserId, repo: RepoId) -> bool {
        self.reader_of_reports(user, repo).await.is_some()
    }

    pub(crate) async fn reader_of_reports(
        &self,
        user: UserId,
        repo: RepoId,
    ) -> Option<(Subject, RepoAccess)> {
        let account = slath_db::users::get(&self.pool, user).await.ok()??;
        let them = user_subject(user, &account);
        let a = self
            .repo_access_by_id(&them, repo, Action::ReportRead)
            .await;
        Some((them, a.ok()?))
    }

    pub async fn remove_from_report(
        &self,
        subject: &Subject,
        of: (&str, &str),
        id: ReportId,
        name: &str,
    ) -> Result<()> {
        let (a, by) = self.managed(subject, of, id).await?;
        let people = db::people(&self.pool, id).await?;
        let person = people.iter().find(|p| p.name.eq_ignore_ascii_case(name));
        let person = person.ok_or(ServiceError::NotFound)?;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        still_there(&mut tx, id).await?;
        if !db::remove_person(&mut *tx, id, person.id).await? {
            return Ok(());
        }
        let data = json!({ "name": person.name });
        db::insert_event(&mut *tx, id, by, "person_removed", &data).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        self.audit_report(subject, &a, id, "report.person_removed", person.id)
            .await;
        Ok(())
    }

    /// Makes an issue of a report that everybody sees who can read the
    /// repository. Returns its number. Nobody can take that back, so it takes
    /// the version that the subject has looked at.
    pub async fn publish_report(
        &self,
        subject: &Subject,
        of: (&str, &str),
        id: ReportId,
        expected: i32,
    ) -> Result<i32> {
        let (a, by) = self.managed(subject, of, id).await?;
        if !slath_db::repos::issues_enabled(&self.pool, a.repo.id).await? {
            let why = "This repository has no issues. Turn them on in its settings, \
                       since that’s what a report becomes.";
            return Err(ServiceError::conflict(why.to_owned()));
        }
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        // The number first: nobody else waits for a report while they hold it.
        let number = slath_db::issues::next_number(&mut tx, a.repo.id).await?;
        if still_there(&mut tx, id).await? != expected {
            let why = "Somebody has changed this report or added to it since you looked. \
                       Look at it again before you publish it.";
            return Err(ServiceError::coded(ConflictCode::ReportChanged, why));
        }
        db::publish(&mut tx, a.repo.id, id, number, by).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        let target = Target::new("report", Some(*id.as_uuid())).in_repo(*a.repo.id.as_uuid());
        self.audit(
            subject,
            "report.published",
            target,
            json!({ "issue": number }),
        )
        .await;
        if let Some(issue) = slath_db::issues::get(&self.pool, a.repo.id, number).await? {
            // Until now, what its texts name didn't say so.
            let comments = slath_db::issues::comments(&self.pool, "issue", issue.id).await?;
            let texts = comments.iter().map(|comment| &comment.body);
            for text in std::iter::once(&issue.body).chain(texts) {
                self.record_references(subject, &a, issue_from(&issue), text)
                    .await;
            }
            self.notify_item(subject, &a, &issue, crate::notifications::Activity::Opened)
                .await;
        }
        Ok(number)
    }

    /// A report that can still be changed.
    async fn changeable(
        &self,
        subject: &Subject,
        of: (&str, &str),
        id: ReportId,
    ) -> Result<(RepoAccess, Seen)> {
        let (a, seen) = self.report(subject, of, id).await?;
        if seen.report.state == "published" {
            return Err(published());
        }
        Ok((a, seen))
    }

    /// The same for those who add people and publish.
    async fn managed(
        &self,
        subject: &Subject,
        of: (&str, &str),
        id: ReportId,
    ) -> Result<(RepoAccess, UserId)> {
        let (a, seen) = self.changeable(subject, of, id).await?;
        let (user, _) = account(subject).ok_or(ServiceError::Unauthenticated)?;
        if seen.can_manage {
            Ok((a, user))
        } else {
            Err(a.refusal())
        }
    }

    async fn audit_report(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        id: ReportId,
        what: &str,
        person: UserId,
    ) {
        let target = Target::new("report", Some(*id.as_uuid())).in_repo(*a.repo.id.as_uuid());
        self.audit(subject, what, target, json!({ "user": person.to_string() }))
            .await;
    }
}

/// Where a report's file is.
#[must_use]
pub fn report_file_path((ns, repo): (&str, &str), id: ReportId, file: &File) -> String {
    let name = percent_encode(&file.filename);
    format!("/{ns}/{repo}/reports/{id}/files/{}/{name}", file.id)
}

/// Which reports of a repository the subject sees.
fn whose(subject: &Subject, a: &RepoAccess) -> Option<Whose> {
    let (user, _) = account(subject)?;
    if sees_all(subject, a) {
        Some(Whose::All)
    } else {
        a.can(subject, Action::ReportRead)
            .then_some(Whose::Of(user))
    }
}

fn published() -> ServiceError {
    let why = "This report has been published. It goes on as an issue.";
    ServiceError::coded(ConflictCode::NotOpen, why)
}

/// Keeps a report from being published while something is added to it, and
/// returns its version.
async fn still_there(tx: &mut sqlx::PgConnection, id: ReportId) -> Result<i32> {
    match db::lock(tx, id).await? {
        None => Err(ServiceError::NotFound),
        Some((state, _)) if state == "published" => Err(published()),
        Some((_, version)) => Ok(version),
    }
}
