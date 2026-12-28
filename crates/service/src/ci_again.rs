// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Runs a CI run again that has ended. It stays the same run, for the same
//! commit and with the same workflow file, and gets another attempt. The
//! earlier ones stay to be read, so that nobody hides a failure by trying
//! until it's gone.

use slath_ci::again::{Job, after_failure, failed_themselves};
use slath_core::authz::{Action, Subject};
use slath_db::ci_attempts::{self as attempts, NEWEST, NewAttempt};
use slath_db::ci_runs::{self as db, JobInfo};

use crate::Services;
use crate::ci_run_access::RunDetails;
use crate::ci_runs::{continue_later, tell_with_change};
use crate::error::{Result, ServiceError};
use crate::repos::RepoAccess;

/// Which jobs run again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Again {
    /// Those that didn't pass, and all that need one of them. If only some
    /// combinations of a matrix failed, the others count.
    Failed,
    All,
}

impl Again {
    /// As in the API and the database.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::All => "all",
        }
    }
}

/// Why a run gets no further attempt.
pub(crate) fn no_more(most: usize) -> String {
    format!("The run has had {most} attempts, which is the limit. A new commit starts a new run.")
}

/// What runs again if only failed jobs do.
pub(crate) struct Failed<'a> {
    pub keys: Vec<&'a str>,
    /// Those of them of which what passed of their matrix counts.
    pub keeping: Vec<&'a str>,
}

pub(crate) fn failed<'a>(jobs: impl Iterator<Item = &'a JobInfo>) -> Failed<'a> {
    let jobs = jobs.map(|job| Job {
        key: &job.key,
        needs: &job.needs,
        outcome: job.outcome.as_deref(),
    });
    let jobs: Vec<Job<'a>> = jobs.collect();
    let keys = after_failure(&jobs);
    let keeping = failed_themselves(&jobs, &keys);
    Failed { keys, keeping }
}

pub(crate) fn owned(keys: Vec<&str>) -> Vec<String> {
    keys.into_iter().map(str::to_owned).collect()
}

/// Gives the contexts of a run the variables of now, and says who has
/// started it again. The rest stays.
pub(crate) fn refresh(
    contexts: &mut serde_json::Value,
    variables: Vec<(String, String)>,
    actor: Option<String>,
) {
    let Some(contexts) = contexts.as_object_mut() else {
        return;
    };
    let variables = variables
        .into_iter()
        .map(|(name, value)| (name, value.into()));
    contexts.insert(
        "vars".to_owned(),
        serde_json::Value::Object(variables.collect()),
    );
    if let (Some(actor), Some(serde_json::Value::Object(github))) =
        (actor, contexts.get_mut("github"))
    {
        github.insert("triggering_actor".to_owned(), actor.into());
    }
}

impl Services {
    /// How to offer running a run again, the best way first. Just one if all
    /// of its jobs would run anyway, and none for an earlier attempt.
    pub fn ways_to_rerun(
        &self,
        (a, subject): (&RepoAccess, &Subject),
        details: &RunDetails,
    ) -> &'static [Again] {
        let RunDetails {
            run,
            attempts,
            jobs,
            ..
        } = details;
        let is_newest = attempts
            .last()
            .is_none_or(|last| last.attempt == run.attempt);
        let has_left = usize::try_from(run.attempt)
            .is_ok_and(|attempt| attempt < self.config.limits.ci_attempts_per_run);
        let is_possible = self.config.ci.enabled && run.finished_at.is_some() && !jobs.is_empty();
        if !is_possible || !is_newest || !has_left || !a.can(subject, Action::CiRerun) {
            return &[];
        }
        let failed = failed(jobs.iter().map(|(job, _)| job));
        let counts = jobs.iter().any(|(job, tasks)| {
            let of_matrix = failed.keeping.contains(&job.key.as_str());
            let mut tasks = tasks.iter();
            of_matrix && tasks.any(|task| task.has_matrix && task.state == "success")
        });
        let is_all = failed.keys.len() == jobs.len() && !counts;
        if failed.keys.is_empty() || is_all {
            &[Again::All]
        } else {
            &[Again::Failed, Again::All]
        }
    }

    /// Starts another attempt of a run. Whoever does so vouches for nothing:
    /// a run that isn't trusted anymore, or never was, needs an approval of
    /// its commit.
    pub async fn rerun_ci_run(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        (number, which): (i32, Again),
    ) -> Result<RunDetails> {
        let a = self.repo_access(subject, ns, repo, Action::CiRerun).await?;
        let Subject::User { id: by, .. } = subject else {
            return Err(ServiceError::Unauthenticated);
        };
        let refused = |why: String| Err(ServiceError::conflict(why));
        if !self.config.ci.enabled {
            return refused("CI is switched off on this instance.".to_owned());
        }
        let seen = self.visible_run(subject, a.repo.id, number.into()).await?;
        // This takes more connections, so not while the run is held.
        let standing = self.standing_now(seen.id).await?;
        let is_external = standing.is_external();
        let is_approved = seen.approved_at.is_some()
            || slath_db::ci_approvals::of_commit(&self.pool, a.repo.id, &seen.commit_oid)
                .await?
                .is_some();
        let vars = slath_db::ci_values::variables_for(&self.pool, a.repo.id, is_external).await?;
        let actor = self.ci_actor(Some(*by)).await?;

        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let run = db::lock(&mut tx, seen.id).await?;
        let mut run = run.ok_or(ServiceError::NotFound)?;
        let has_ended = matches!(
            run.state.as_str(),
            "success" | "failure" | "cancelled" | "error"
        );
        if !has_ended || run.attempt != seen.attempt {
            return refused("The run hasn't ended yet.".to_owned());
        }
        let most = self.config.limits.ci_attempts_per_run;
        if usize::try_from(run.attempt).unwrap_or(usize::MAX) >= most {
            return refused(no_more(most));
        }
        let jobs = db::job_infos(&mut *tx, run.id, NEWEST).await?;
        if jobs.is_empty() {
            return refused(
                "The workflow file has errors, and it's the same file again.".to_owned(),
            );
        }
        let (keys, keeping) = match which {
            Again::Failed => {
                let Failed { keys, keeping } = failed(jobs.iter());
                (owned(keys), owned(keeping))
            }
            Again::All => (jobs.into_iter().map(|job| job.key).collect(), Vec::new()),
        };
        if keys.is_empty() {
            return refused("No job of the run failed.".to_owned());
        }
        // A wrong variable is a reason to run again.
        refresh(&mut run.contexts, vars, Some(actor));
        // If it named secrets, they'd have been the reason to wait. That's
        // only known of a run that was isolated before.
        let isolated_for = standing.isolated_for();
        let isolated_for = isolated_for.filter(|_| !is_approved && seen.is_isolated);
        let may_run = !is_external || is_approved || isolated_for.is_some();
        let new = NewAttempt {
            by: *by,
            jobs: which.name(),
            keys: &keys,
            keeping: &keeping,
            contexts: &run.contexts,
            vouched_by: standing.vouched_by(),
            isolated_for,
            state: if may_run {
                "waiting"
            } else {
                "awaiting_approval"
            },
        };
        let attempt = attempts::begin(&mut tx, run.id, &new).await?;
        if may_run {
            continue_later(&mut tx, run.id).await?;
        }
        tell_with_change(&mut tx, run.without_change_of).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        self.ci_news.spread();
        let target = crate::audit::Target::repo(*a.repo.id.as_uuid());
        let what = serde_json::json!({
            "run": number, "attempt": attempt, "jobs": which.name(),
        });
        self.audit(subject, "ci.rerun", target, what).await;
        self.ci_run(subject, (ns, repo), number.into()).await
    }
}
