// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a repository's admins decide about CI.

use slath_core::authz::{Action, Subject};

use crate::Services;
use crate::error::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CiSettings {
    /// Whether workflows are also read from `.github/workflows`.
    pub read_github_workflows: bool,
}

impl Services {
    /// For whoever can read the repository.
    pub async fn ci_settings(&self, subject: &Subject, ns: &str, repo: &str) -> Result<CiSettings> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        let reads = slath_db::ci_settings::reads_github_workflows(&self.pool, a.repo.id).await?;
        Ok(CiSettings {
            read_github_workflows: reads,
        })
    }

    /// Audited. Schedules in the directory start or stop to count.
    pub async fn set_read_github_workflows(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        reads: bool,
    ) -> Result<()> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoSettings)
            .await?;
        let id = a.repo.id;
        if slath_db::ci_settings::set_reads_github_workflows(&self.pool, id, reads).await? {
            self.audit(
                subject,
                "repo.ci_settings",
                crate::audit::Target::repo(*id.as_uuid()),
                serde_json::json!({"read_github_workflows": reads}),
            )
            .await;
            self.queue_schedules(id).await?;
        }
        Ok(())
    }
}
