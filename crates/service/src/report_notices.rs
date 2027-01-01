// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Who hears about private reports, and how.
//!
//! The inbox shows the title of a report, since only its owner reads it. An
//! email passes through servers that nobody here controls, so it says only
//! that there's something new, and where. Both check that the person still
//! sees the report. It never goes to webhooks or to those who only watch the
//! repository.

use serde_json::{Value, json};
use slath_core::authz::{Action, Role, Subject};
use slath_core::ids::{RepoId, ReportId, UserId};
use slath_db::jobs::LeasedJob;
use slath_db::notifications::Notification;
use slath_db::reports::Report;
use slath_db::worker::JobError;

use crate::Services;
use crate::email::{Email, ReadCheck};
use crate::notifications::InboxItem;
use crate::repos::RepoAccess;

/// Why somebody hears about a report. It gets through where somebody has
/// silenced the repository.
const REASON: &str = "security_report";

fn retry(e: impl std::fmt::Display) -> JobError {
    JobError::Retry(e.to_string())
}

impl Services {
    /// Queues the notices about something that `actor` did.
    pub(crate) async fn notify_report(&self, actor: UserId, a: &RepoAccess, id: ReportId) {
        self.queue_fanout(json!({
            "kind": "report",
            "repo_id": a.repo.id.to_string(),
            "report_id": id.to_string(),
            "actor_id": actor.to_string(),
        }))
        .await;
    }

    pub(crate) async fn run_report_fanout(&self, job: &LeasedJob) -> Result<(), JobError> {
        let id = |key: &str| {
            let value = job.payload.get(key).and_then(Value::as_str);
            let parsed = value.and_then(|v| v.parse::<uuid::Uuid>().ok());
            parsed.ok_or_else(|| JobError::Permanent(format!("payload has no valid {key}")))
        };
        let repo = RepoId::from_uuid(id("repo_id")?);
        let report = ReportId::from_uuid(id("report_id")?);
        let actor = UserId::from_uuid(id("actor_id")?);
        let blocked_by = self.people_who_blocked(Some(actor)).await.map_err(retry)?;
        for user in self.report_audience(repo, report).await? {
            if user != actor && !blocked_by.contains(&user) {
                self.tell_about_report(user, repo, report).await?;
            }
        }
        Ok(())
    }

    /// The reporter, the maintainers, and the people who were added.
    async fn report_audience(&self, repo: RepoId, id: ReportId) -> Result<Vec<UserId>, JobError> {
        let (Some(repo), Some(report)) = (
            slath_db::repos::get(&self.pool, repo)
                .await
                .map_err(retry)?,
            slath_db::reports::get(&self.pool, repo, id)
                .await
                .map_err(retry)?,
        ) else {
            return Ok(Vec::new());
        };
        let people = slath_db::reports::people(&self.pool, id)
            .await
            .map_err(retry)?;
        let mut all: Vec<UserId> = people.into_iter().map(|p| p.id).collect();
        all.extend(report.reporter_id);
        let writers = slath_db::repos::writer_candidates(&self.pool, repo.id).await;
        for user in writers.map_err(retry)? {
            if self.granted_role(&repo, user).await.map_err(retry)? >= Some(Role::Maintain) {
                all.push(user);
            }
        }
        all.sort_unstable();
        all.dedup();
        Ok(all)
    }

    async fn tell_about_report(
        &self,
        user: UserId,
        repo: RepoId,
        id: ReportId,
    ) -> Result<(), JobError> {
        let Some((a, _)) = self.report_for(user, repo, id).await else {
            return Ok(());
        };
        let found = slath_db::notifications::recipient(&self.pool, user).await;
        let Some(to) = found.map_err(retry)? else {
            return Ok(());
        };
        let bump =
            slath_db::notifications::bump(&self.pool, user, repo, "report", *id.as_uuid(), REASON);
        bump.await.map_err(retry)?;
        if !(self.email_enabled() && to.email_verified && to.email_notifications) {
            return Ok(());
        }
        let Some(address) = to.email else {
            return Ok(());
        };
        let name = format!("{}/{}", a.repo.namespace, a.repo.name);
        let page = self
            .config
            .server
            .public_url
            .join(&format!("/{name}/reports/{id}"));
        let email = Email {
            to: address,
            subject: format!("[{name}] Private security report"),
            text: format!(
                "There’s something new in a private security report of {name}.\n\n\
                 Read it on Slath: {page}\n\n\
                 This message doesn’t say what, since emails can be read on their way.\n"
            ),
            html: None,
            thread: Some(format!("report/{id}")),
            list_id: None,
            unsubscribe: None,
            read_check: Some(ReadCheck {
                user: *user.as_uuid(),
                repo: *repo.as_uuid(),
                merge_request: false,
                report: Some(*id.as_uuid()),
            }),
        };
        self.queue_email(&email).await.map_err(retry)?;
        Ok(())
    }

    /// A row of the inbox about a report, if the subject still sees it. A
    /// token without the scope for reports doesn't.
    pub(crate) async fn report_in_inbox(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        n: Notification,
    ) -> Option<InboxItem> {
        if !a.can(subject, Action::ReportRead) {
            return None;
        }
        let id = ReportId::from_uuid(n.subject_id);
        let report = self.report_in(subject, a, id).await.ok()?.report;
        Some(InboxItem {
            repo: format!("{}/{}", a.repo.namespace, a.repo.name),
            number: None,
            title: report.title,
            origin: report.origin,
            state: report.state,
            notification: n,
        })
    }

    pub async fn mark_report_read(&self, subject: &Subject, id: ReportId) {
        if let Subject::User { id: user, .. } = subject {
            let _ = slath_db::notifications::mark_thread_read(
                &self.pool,
                *user,
                "report",
                *id.as_uuid(),
            )
            .await;
        }
    }

    /// A report as somebody sees it now, if they do and it isn't published.
    pub(crate) async fn report_for(
        &self,
        user: UserId,
        repo: RepoId,
        id: ReportId,
    ) -> Option<(RepoAccess, Report)> {
        let (them, a) = self.reader_of_reports(user, repo).await?;
        let seen = self.report_in(&them, &a, id).await.ok()?;
        (seen.report.state != "published").then_some((a, seen.report))
    }
}
