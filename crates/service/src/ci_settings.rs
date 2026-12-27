// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a repository's admins decide about CI.

use slath_core::authz::{Action, Subject};
use slath_db::ci_settings::{self as db, BotRuns, Change, Settings};

use crate::Services;
use crate::error::{Result, ServiceError};

/// Whose external runs start without approval.
pub const AUTO_APPROVE: [&str; 2] = ["none", "previous_contributors"];

impl Services {
    /// For whoever can read the repository.
    pub async fn ci_settings(&self, subject: &Subject, ns: &str, repo: &str) -> Result<Settings> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        let settings = db::get(&self.pool, a.repo.id).await?;
        settings.ok_or(ServiceError::NotFound)
    }

    /// Audited. If `.github/workflows` starts or stops to count, so do the
    /// schedules there. Runs that already wait for approval still do.
    pub async fn set_ci_settings(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        change: Change<'_>,
    ) -> Result<()> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoSettings)
            .await?;
        if let Some(whom) = change.auto_approve_external_for
            && !AUTO_APPROVE.contains(&whom)
        {
            let message = format!("Use one of: {}.", AUTO_APPROVE.join(", "));
            let field = "auto_approve_external_for";
            return Err(ServiceError::invalid(field, "invalid", message));
        }
        if let Some(trusts) = change.trust_bot_runs
            && BotRuns::parse(trusts).is_none()
        {
            let message = format!(
                "Use one of: {}.",
                BotRuns::ALL.map(BotRuns::as_str).join(", ")
            );
            return Err(ServiceError::invalid("trust_bot_runs", "invalid", message));
        }
        let id = a.repo.id;
        if db::set(&self.pool, id, change).await? {
            let mut data = serde_json::Map::new();
            if let Some(reads) = change.read_github_workflows {
                data.insert("read_github_workflows".to_owned(), reads.into());
            }
            if let Some(trusts) = change.trust_bot_runs {
                data.insert("trust_bot_runs".to_owned(), trusts.into());
            }
            if let Some(whom) = change.auto_approve_external_for {
                data.insert("auto_approve_external_for".to_owned(), whom.into());
            }
            self.audit(
                subject,
                "repo.ci_settings",
                crate::audit::Target::repo(*id.as_uuid()),
                data.into(),
            )
            .await;
            if change.read_github_workflows.is_some() {
                self.queue_schedules(id).await?;
            }
        }
        Ok(())
    }
}
