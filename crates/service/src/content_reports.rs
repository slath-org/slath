// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Reporting content to the administrators of the instance.
//!
//! A report keeps what was reported as it was. Only site administrators see
//! reports: not whom they're about, and not the maintainers of the
//! repository. Private security reports are something else (`reports.rs`).

use serde_json::json;
use slath_core::authz::{Action, Subject, UserState};
use slath_core::ids::UserId;
use slath_db::content_reports::{self as db, Kind, Reason, Reported, Thing};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::Services;
use crate::audit::Target;
use crate::error::{Result, ServiceError};
use crate::orgs::clean_text;

pub const NOTE_MAX_CHARS: usize = 2000;

/// Something to report, and what the subject has said about it already.
#[derive(Debug)]
pub struct Reportable {
    pub thing: Thing,
    pub said: Option<(Reason, String)>,
}

/// Whoever is signed in.
fn reporter(subject: &Subject) -> Result<UserId> {
    match subject {
        Subject::User {
            id,
            state: UserState::Active,
            ..
        } => Ok(*id),
        _ => Err(ServiceError::Unauthenticated),
    }
}

impl Services {
    /// Something the subject can read, to report it.
    pub async fn reportable(&self, subject: &Subject, kind: Kind, id: Uuid) -> Result<Reportable> {
        let user = reporter(subject)?;
        let thing = db::thing(&self.pool, kind, id).await?;
        let thing = thing.ok_or(ServiceError::NotFound)?;
        if let Some(repo) = thing.repo {
            let a = self
                .repo_access_by_id(subject, repo, Action::RepoRead)
                .await?;
            if thing.is_hidden && !a.can(subject, Action::CommentModerate) {
                return Err(ServiceError::NotFound);
            }
        }
        let said = db::open_by(&self.pool, user, (kind, id)).await?;
        Ok(Reportable { thing, said })
    }

    /// Reports something, or changes what the subject has said about it.
    pub async fn report_content(
        &self,
        subject: &Subject,
        (kind, id): (Kind, Uuid),
        (reason, note): (&str, &str),
    ) -> Result<()> {
        let Reportable { thing, said } = self.reportable(subject, kind, id).await?;
        self.require_confirmed(subject).await?;
        let user = reporter(subject)?;
        let reason = Reason::parse(reason).ok_or_else(|| {
            ServiceError::invalid("reason", "required", "Choose what’s wrong with it.")
        })?;
        let note = clean_text(note, NOTE_MAX_CHARS, "note")?.unwrap_or_default();
        if reason == Reason::Other && note.is_empty() {
            let why = "Say in a few words what’s wrong with it.";
            return Err(ServiceError::invalid("note", "required", why));
        }
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        if said.is_none() {
            // One after the other, so that several at once can't all pass.
            slath_db::users::lock(&mut *tx, user).await?;
            let most = i64::from(self.config.limits.content_reports_per_day.max(1));
            crate::per_day::check(db::nth_newest_of(&mut *tx, user, most).await?)?;
        }
        db::put(&mut *tx, user, &thing, (reason, &note)).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        if let Err(e) = self.mail_about_content_reports().await {
            tracing::warn!(error = %e, "telling the administrators about reported content failed");
        }
        Ok(())
    }

    /// The reported things (site administrators), the newest first.
    pub async fn reported_content(
        &self,
        subject: &Subject,
        resolved: bool,
        (offset, limit): (usize, usize),
    ) -> Result<Vec<Reported>> {
        self.require_site_admin(subject)?;
        Ok(db::list(&self.pool, resolved, (offset as i64, limit as i64)).await?)
    }

    /// How many reported things wait for an administrator; `None` for
    /// everybody else.
    pub async fn open_content_reports(&self, subject: &Subject) -> Option<i64> {
        self.require_site_admin(subject).ok()?;
        let count = db::count_open(&self.pool).await;
        count
            .inspect_err(|e| tracing::warn!(error = %e, "counting reported content failed"))
            .ok()
    }

    /// Resolves everything that was said about the thing a report is about.
    /// The note goes to the audit log.
    pub async fn resolve_content_report(
        &self,
        subject: &Subject,
        id: Uuid,
        note: &str,
    ) -> Result<()> {
        self.require_site_admin(subject)?;
        let note = clean_text(note, NOTE_MAX_CHARS, "note")?;
        let by = reporter(subject)?;
        let done = db::resolve(&self.pool, id, by).await?;
        let done = done.ok_or(ServiceError::NotFound)?;
        self.audit(
            subject,
            "content_report.resolve",
            Target::new("content_report", Some(id)),
            json!({
                "kind": done.kind,
                "content_id": done.target.to_string(),
                "path": done.path,
                "reports": done.reports,
                "note": note,
            }),
        )
        .await;
        Ok(())
    }

    /// Tells the administrators about reports that they don't know of yet,
    /// at most once a day. The email names nothing of what was reported.
    async fn mail_about_content_reports(&self) -> Result<()> {
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let open = db::claim_email(&mut tx).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        if open == 0 {
            return Ok(());
        }
        let link = self.config.server.public_url.join("/-/admin/reported");
        let waiting = if open == 1 {
            "One reported thing waits".to_owned()
        } else {
            format!("{open} reported things wait")
        };
        for to in db::admin_addresses(&self.pool).await? {
            let email = crate::email::Email {
                to,
                subject: "Somebody reported content to you".to_owned(),
                text: format!(
                    "{waiting} for an administrator:\n\n{link}\n\n\
                     You get this email at most once a day.\n"
                ),
                ..crate::email::Email::default()
            };
            self.queue_email(&email).await?;
        }
        Ok(())
    }

    /// Deletes the reports that were resolved long ago, and tells the
    /// administrators of those that came in while no email was due. Forgets
    /// what new accounts have made, once it no longer counts. Run
    /// periodically.
    pub async fn sweep_content_reports(&self) -> Result<u64> {
        let days = i64::from(self.config.limits.content_report_days);
        let before = OffsetDateTime::now_utc() - Duration::days(days);
        let forgotten = db::forget_resolved(&self.pool, before).await?;
        self.mail_about_content_reports().await?;
        slath_db::new_accounts::forget(&self.pool).await?;
        Ok(forgotten)
    }
}
