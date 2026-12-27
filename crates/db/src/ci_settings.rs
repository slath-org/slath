// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a repository decides about CI.

use slath_core::ids::RepoId;
use sqlx::PgExecutor;

use crate::DbError;

/// Whether workflows are also read from `.github/workflows`.
pub async fn reads_github_workflows(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
) -> Result<bool, DbError> {
    let reads = sqlx::query_scalar!(
        "SELECT read_github_workflows FROM repositories WHERE id = $1",
        repo.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(reads.unwrap_or(false))
}

/// What code runs like that a repository's bots push.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotRuns {
    /// Like code from outside: a person approves it.
    Never,
    /// By itself, but without secrets and only on runners for one job.
    Isolated,
    /// Like what people with write access push.
    Always,
}

impl BotRuns {
    pub const ALL: [Self; 3] = [Self::Never, Self::Isolated, Self::Always];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Never => "never",
            Self::Isolated => "isolated",
            Self::Always => "always",
        }
    }

    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|one| one.as_str() == name)
    }
}

pub async fn bot_runs(exec: impl PgExecutor<'_>, repo: RepoId) -> Result<BotRuns, DbError> {
    let name = sqlx::query_scalar!(
        "SELECT trust_bot_runs FROM repositories WHERE id = $1",
        repo.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    let known = name.and_then(|name| BotRuns::parse(&name));
    Ok(known.unwrap_or(BotRuns::Never))
}

/// A repository's settings of CI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub read_github_workflows: bool,
    /// The name of a [`BotRuns`].
    pub trust_bot_runs: String,
    /// `none` or `previous_contributors`.
    pub auto_approve_external_for: String,
}

/// What to change; the rest stays.
#[derive(Debug, Clone, Copy, Default)]
pub struct Change<'a> {
    pub read_github_workflows: Option<bool>,
    pub trust_bot_runs: Option<&'a str>,
    pub auto_approve_external_for: Option<&'a str>,
}

pub async fn get(exec: impl PgExecutor<'_>, repo: RepoId) -> Result<Option<Settings>, DbError> {
    Ok(sqlx::query_as!(
        Settings,
        "SELECT read_github_workflows, trust_bot_runs, auto_approve_external_for
         FROM repositories WHERE id = $1",
        repo.as_uuid()
    )
    .fetch_optional(exec)
    .await?)
}

/// Whether anything is different now.
pub async fn set(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    change: Change<'_>,
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "UPDATE repositories r SET read_github_workflows = n.reads, trust_bot_runs = n.trusts,
             auto_approve_external_for = n.approves, updated_at = now()
         FROM (SELECT id, coalesce($2, read_github_workflows) AS reads,
                   coalesce($3, trust_bot_runs) AS trusts,
                   coalesce($4, auto_approve_external_for) AS approves
               FROM repositories WHERE id = $1) n
         WHERE r.id = n.id AND (r.read_github_workflows, r.trust_bot_runs, r.auto_approve_external_for)
             IS DISTINCT FROM (n.reads, n.trusts, n.approves)",
        repo.as_uuid(),
        change.read_github_workflows,
        change.trust_bot_runs,
        change.auto_approve_external_for
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() > 0)
}
