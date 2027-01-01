// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Handing out CI jobs. A runner's request waits until there's a job for
//! it, so that jobs start at once and nobody has to ask again and again.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use slath_auth::token::{self, CredentialKind};
use slath_core::authz::{Scope, Subject};
use slath_core::ids::RunId;
use slath_db::ci_tasks::{self as db, Assigned, NextJob, TokenJob};
use slath_db::runners::Runner;
use slath_runner_protocol::{Limits, NextTask, Offer, Secret, Task, Trust};
use slath_workflow::expr::{Object, Value};
use slath_workflow::settings::{Access, Permissions};
use sqlx::postgres::PgTransaction;
use tokio::time::{Instant, timeout_at};
use uuid::Uuid;

use crate::Services;
use crate::ci_runs::continue_later;
use crate::ci_trust::Standing;
use crate::error::{Result, ServiceError};

/// How often it looks although nobody has said that there's news, for
/// example since another process queued the job.
const LOOK: Duration = Duration::from_secs(10);

/// The longest it waits after looking in vain before it looks again.
const LONGEST_REST: Duration = Duration::from_secs(1);

const NOT_TRUSTED: &str = "Code of whoever pushed this doesn’t run here by itself anymore, so it didn’t start. Run it again to ask for an approval.";

/// Tells waiting runners that there may be a job for them.
#[derive(Debug, Default)]
pub struct News {
    notify: tokio::sync::Notify,
    is_closing: AtomicBool,
}

impl News {
    /// A job is waiting for a runner, or there's room for another one.
    pub(crate) fn spread(&self) {
        self.notify.notify_waiters();
    }

    /// Lets the waiting runners go, so that the server can stop.
    pub fn close(&self) {
        self.is_closing.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }
}

impl Services {
    /// A job for this runner as soon as there is one, or nothing after a
    /// while.
    pub async fn next_task(&self, runner: &Runner, request: &NextTask) -> Result<Offer> {
        let is_next_to_server = self.is_this_machine(request.machine.as_deref());
        let offer = |task| Offer {
            task,
            is_next_to_server,
        };
        // It only checks its credential, and may not be running.
        if request.free == 0 {
            return Ok(offer(None));
        }
        let version: String = request.version.chars().take(50).collect();
        slath_db::ci_tasks::seen(&self.pool, runner.id, &version, is_next_to_server).await?;
        let end = Instant::now() + self.config.limits.ci_task_wait.get();
        loop {
            // From here on no news is missed.
            let news = self.ci_news.notify.notified();
            tokio::pin!(news);
            news.as_mut().enable();
            if self.ci_news.is_closing.load(Ordering::SeqCst) {
                return Ok(offer(None));
            }
            let start = Instant::now();
            // Somebody is looking at the page for it.
            if let Some(test) = self.take_test(runner).await? {
                return Ok(offer(Some(test)));
            }
            if let Some(task) = self.assign(runner).await? {
                return Ok(offer(Some(task)));
            }
            // Where it takes long, since many jobs wait for other runners,
            // it's done less often. News that comes meanwhile isn't lost.
            let rest = (start.elapsed() * 10).min(LONGEST_REST);
            tokio::time::sleep_until(end.min(Instant::now() + rest)).await;
            let look = end.min(Instant::now() + LOOK);
            if timeout_at(look, news).await.is_err() && look == end {
                return Ok(offer(None));
            }
        }
    }

    /// The job with this token, for as long as it runs. An external one can
    /// only read, whatever its workflow says, and one with the code of a
    /// fork can't write to the repository.
    pub(crate) async fn authenticate_job(&self, raw: &str) -> Result<Option<Subject>> {
        let hash = token::storage_hash(raw);
        let job = db::by_token(&self.pool, &hash).await?;
        Ok(job.map(as_subject))
    }

    /// The job that a runner works on, with what the token of the job may do.
    pub(crate) async fn job_of_task(&self, runner: &Runner, task: &str) -> Result<Subject> {
        let task = Uuid::parse_str(task).map_err(|_| ServiceError::NotFound)?;
        let job = db::by_task(&self.pool, task, runner.id).await?;
        job.map(as_subject).ok_or(ServiceError::NotFound)
    }

    /// The next job for the runner. The transaction keeps other runners from
    /// getting one.
    async fn pick(&self, runner: &Runner) -> Result<Option<(PgTransaction<'static>, Uuid)>> {
        let most = i64::from(self.config.ci.max_concurrent_per_repo);
        // Runs without an approval that may still run, and how.
        let mut allowed: Vec<(RunId, bool)> = Vec::new();
        loop {
            // Mostly there's nothing, and then no other runner has to wait.
            let Some(next) = db::next_job(&self.pool, runner.id, most).await? else {
                return Ok(None);
            };
            if next.is_over_budget {
                self.stop_over_budget().await?;
                continue;
            }
            // This takes more connections, so not while others wait for the
            // lock with theirs.
            let is_allowed = |allowed: &[(RunId, bool)], next: NextJob| {
                let needs_no_look = !(next.is_trusted || next.is_isolated);
                let is_known = needs_no_look || allowed.contains(&(next.run_id, next.is_trusted));
                is_known && !next.is_over_budget
            };
            if !is_allowed(&allowed, next) {
                let may_run = match self.standing_now(next.run_id).await? {
                    Standing::Trusted(_) => true,
                    Standing::Isolated(_) => next.is_isolated,
                    Standing::External => false,
                };
                if !may_run {
                    self.refuse_jobs(next.run_id).await?;
                    continue;
                }
                allowed.push((next.run_id, next.is_trusted));
            }
            let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
            db::lock_assignment(&mut *tx).await?;
            match db::next_job(&mut *tx, runner.id, most).await? {
                None => return Ok(None),
                Some(next) if is_allowed(&allowed, next) => return Ok(Some((tx, next.id))),
                // Another runner was faster, and this is a job of a run that
                // hasn't been looked at.
                Some(_) => tx.rollback().await.map_err(ServiceError::internal)?,
            }
        }
    }

    /// Stops the jobs of work orders that have used up their time for CI, and
    /// says so on each run. The order goes on, and whoever wants to know what
    /// its checks say starts a run again: that doesn't count. Run
    /// periodically, since nothing else ends what runners already have.
    pub async fn stop_over_budget(&self) -> Result<()> {
        for over in db::over_budget(&self.pool).await? {
            let why = format!(
                "Work order {} has used its {} minutes of CI.",
                crate::work_orders::branch_prefix(over.order_number).trim_end_matches('/'),
                over.max_minutes
            );
            let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
            slath_db::ci_runs::lock(&mut tx, over.run).await?;
            db::stop_for_budget(&mut *tx, over.run, over.order, &why).await?;
            let run = format!("/runs/{}", over.run_number);
            slath_db::work_orders::note_stopped_run(&mut *tx, over.order, &run).await?;
            continue_later(&mut tx, over.run).await?;
            tx.commit().await.map_err(ServiceError::internal)?;
        }
        Ok(())
    }

    /// Ends the jobs of a run that wait for a runner, since it isn't trusted
    /// anymore. Everyone who can read the run sees the reason, so it doesn't
    /// say who has left.
    async fn refuse_jobs(&self, run: RunId) -> Result<()> {
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        slath_db::ci_runs::lock(&mut tx, run).await?;
        db::refuse(&mut *tx, run, NOT_TRUSTED).await?;
        continue_later(&mut tx, run).await?;
        tx.commit().await.map_err(ServiceError::internal)
    }

    async fn assign(&self, runner: &Runner) -> Result<Option<Task>> {
        let task = Uuid::now_v7();
        let token =
            token::new_credential(CredentialKind::JobToken).map_err(ServiceError::internal)?;
        let hash = token::storage_hash(token.expose());
        let Some((mut tx, id)) = self.pick(runner).await? else {
            return Ok(None);
        };
        if !db::assign(&mut *tx, id, runner.id, task, &hash).await? {
            return Ok(None);
        }
        let job = db::assigned(&mut *tx, id).await?;
        if job.said_needs_trust {
            // A new runner takes such code after all: its check says so.
            continue_later(&mut tx, job.run_id).await?;
        }
        let trust = match job.trust.as_str() {
            "trusted" => Trust::Trusted,
            _ => Trust::External,
        };
        let secrets = match trust {
            Trust::External => BTreeMap::new(),
            Trust::Trusted => {
                match self
                    .secrets_for_job(&mut tx, job.repo_id, &job.payload)
                    .await?
                {
                    Ok(secrets) => secrets,
                    // Without it the job would do something else.
                    Err(name) => {
                        let why = format!("The secret {name} can’t be read. Set it again.");
                        let nothing = serde_json::json!({});
                        db::finish(&mut tx, id, "error", Some(&why), &nothing).await?;
                        continue_later(&mut tx, job.run_id).await?;
                        tx.commit().await.map_err(ServiceError::internal)?;
                        self.ci_news.spread();
                        return Ok(None);
                    }
                }
            }
        };
        let identity = self.way_to_identities(&mut tx, id, &job).await?;
        let limits = &self.config.limits;
        let limits = Limits {
            seconds: u64::try_from(job.timeout_minutes).unwrap_or(0) * 60,
            log_bytes: limits.ci_log_bytes.0,
            output_bytes: limits.ci_output_bytes.0,
            report_bytes: limits.ci_report_bytes.0,
        };
        let task = Task {
            id: task.to_string(),
            trust,
            job: serde_json::from_value(job.payload.clone()).map_err(ServiceError::internal)?,
            contexts: contexts(job)?,
            secrets,
            token: Secret::new(token.expose().as_str()),
            identity,
            limits,
            script_inputs: self.workflow_options().script_inputs,
        };
        tx.commit().await.map_err(ServiceError::internal)?;
        Ok(Some(task))
    }
}

fn as_subject(job: TokenJob) -> Subject {
    let mut scopes = crate::tokens::parse_scopes(&job.scopes);
    scopes.retain(|scope| match scope {
        Scope::RepoRead => true,
        Scope::RepoWrite => job.is_trusted && !job.is_from_fork,
        _ => job.is_trusted,
    });
    Subject::Job {
        id: job.id,
        repo_id: job.repo_id,
        is_trusted: job.is_trusted,
        scopes,
    }
}

/// The scopes that a workflow's `permissions` stand for.
pub(crate) fn token_scopes(permissions: Permissions) -> Vec<String> {
    let Permissions {
        contents,
        statuses,
        issues,
        merge_requests,
        // It's for other services, so it says nothing about this one.
        id_token: _,
    } = permissions;
    let scopes = [
        (contents != Access::None, Scope::RepoRead),
        (contents == Access::Write, Scope::RepoWrite),
        (statuses == Access::Write, Scope::StatusesWrite),
        (issues == Access::Write, Scope::IssuesWrite),
        (merge_requests == Access::Write, Scope::MrsWrite),
    ];
    let given = scopes.iter().filter(|(is_given, _)| *is_given);
    given.map(|(_, scope)| scope.to_string()).collect()
}

/// What the expressions of a job's steps can read, as far as the server
/// knows it.
fn contexts(job: Assigned) -> Result<BTreeMap<String, Value>> {
    let mut contexts = crate::ci_runs::contexts_of(
        job.contexts,
        &job.workflow_name,
        job.run_id,
        (job.run_number, job.run_attempt),
    )?;
    for name in ["github", "slath"] {
        if let Some(Value::Object(of_run)) = contexts.get(name) {
            let mut of_job = Object::clone(of_run);
            of_job.insert("job", job.key.as_str().into());
            contexts.insert(name.to_owned(), of_job.into());
        }
    }
    let of_job = [
        ("needs", Some(job.needs)),
        ("matrix", job.matrix),
        ("strategy", Some(job.strategy)),
    ];
    for (name, value) in of_job {
        let value = value.unwrap_or(serde_json::Value::Null);
        let value = serde_json::from_value(value).map_err(ServiceError::internal)?;
        contexts.insert(name.to_owned(), value);
    }
    Ok(contexts)
}
