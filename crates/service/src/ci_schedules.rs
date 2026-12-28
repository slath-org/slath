// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Starting CI workflows on a schedule. They run the default branch.

use slath_ci::github::{Place, Scheduled};
use slath_ci::schedule::next_due;
use slath_ci::start::starts;
use slath_core::authz::RepoState;
use slath_core::ids::RepoId;
use slath_db::ci_schedules::{self as db, Schedule};
use slath_db::jobs::{LeasedJob, NewJob};
use slath_db::repos::Repo;
use slath_db::worker::JobError;
use slath_git::ObjectId;
use slath_git::args::RefName;
use slath_workflow::cron::Cron;
use slath_workflow::event::Event;
use slath_workflow::expr::Object;
use time::OffsetDateTime;

use crate::Services;
use crate::ci_runs::{Trigger, WORKFLOW_TRIGGER};
use crate::error::{Result, ServiceError};

/// Schedules that are put off in one transaction.
const BATCH: i64 = 200;

impl Services {
    /// Has every workflow started whose time has come. What was due several
    /// times, since the server was off, starts once. Run periodically;
    /// returns how many there were.
    pub async fn start_due_schedules(&self) -> Result<usize> {
        let mut count = 0;
        if !self.config.ci.enabled {
            return Ok(count);
        }
        loop {
            let now = OffsetDateTime::now_utc();
            let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
            let due = db::due(&mut tx, now, BATCH).await?;
            if due.is_empty() {
                return Ok(count);
            }
            for schedule in &due {
                if schedule.is_active {
                    slath_db::jobs::enqueue(&mut *tx, &job_of(schedule)).await?;
                    count += 1;
                }
                let cron = Cron::parse(&schedule.cron).ok();
                let next = cron.and_then(|cron| next_due(&cron, now));
                db::set_next(&mut tx, schedule, next).await?;
            }
            tx.commit().await.map_err(ServiceError::internal)?;
        }
    }

    /// Reads the schedules again soon, after another branch has become the
    /// default one.
    pub(crate) async fn queue_schedules(&self, repo: RepoId) -> Result<()> {
        if self.config.ci.enabled {
            let payload = serde_json::json!({"repo_id": repo.to_string(), "schedules": true});
            let job = NewJob::new("default", WORKFLOW_TRIGGER, payload);
            slath_db::jobs::enqueue(&self.pool, &job).await?;
        }
        Ok(())
    }

    /// Reads the schedules from the files that the default branch has now.
    pub(crate) async fn read_schedules(&self, repo: &Repo) -> Result<()> {
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        db::lock(&mut tx, repo.id).await?;
        let files = match self.default_head(repo).await? {
            Some((_, commit)) => self.workflow_files(repo, &commit).await?,
            None => Vec::new(),
        };
        let options = self.workflow_options();
        let read = move || {
            let now = OffsetDateTime::now_utc();
            let mut found = Vec::new();
            for file in files {
                let Ok(text) = &file.text else { continue };
                // One with errors can't start, and its push says so.
                let Ok(workflow) = slath_ci::start::workflow(text, &options) else {
                    continue;
                };
                for cron in workflow.on.schedule {
                    if let Some(next) = next_due(&cron, now) {
                        found.push((file.path.clone(), cron.text, next));
                    }
                }
            }
            found
        };
        let found = self.render_document(read).await?;
        db::replace(&mut tx, repo.id, &found).await?;
        tx.commit().await.map_err(ServiceError::internal)
    }

    /// The default branch's full name and commit, unless it's missing.
    async fn default_head(&self, repo: &Repo) -> Result<Option<(RefName, ObjectId)>> {
        let name = RefName::branch(repo.default_branch.as_bytes());
        let name = name.map_err(ServiceError::internal)?;
        let head = self.branch_head(repo.id, &name).await?;
        Ok(head.map(|head| (name, head)))
    }

    /// The `workflow.trigger` job of schedules.
    pub(crate) async fn run_schedule_trigger(
        &self,
        job: &LeasedJob,
    ) -> std::result::Result<(), JobError> {
        let text = |key| job.payload.get(key).and_then(serde_json::Value::as_str);
        let repo: Option<RepoId> = text("repo_id").and_then(|id| id.parse().ok());
        let repo = repo.ok_or_else(|| JobError::Permanent("the payload isn't valid".to_owned()))?;
        let due_at = job.payload.get("due_at").and_then(|at| at.as_i64());
        let due_at = due_at.and_then(|at| OffsetDateTime::from_unix_timestamp(at).ok());
        let work = async {
            let repo = slath_db::repos::get(&self.pool, repo).await?;
            let Some(repo) = repo.filter(|repo| repo.state == RepoState::Active) else {
                return Ok(());
            };
            match (text("workflow"), text("cron"), due_at) {
                (Some(path), Some(cron), Some(at)) => {
                    self.start_for_schedule(&repo, (path, cron), at).await
                }
                _ => self.read_schedules(&repo).await,
            }
        };
        work.await
            .map_err(|e: ServiceError| JobError::Retry(e.to_string()))
    }

    async fn start_for_schedule(
        &self,
        repo: &Repo,
        (path, cron): (&str, &str),
        at: OffsetDateTime,
    ) -> Result<()> {
        let Some((name, commit)) = self.default_head(repo).await? else {
            return Ok(());
        };
        // Nobody waits for a run on a schedule, so if there's no runner,
        // nobody approves it, or it takes long, they would pile up.
        if db::is_running(&self.pool, repo.id, path, commit.as_str()).await? {
            return Ok(());
        }
        let files = self.workflow_files(repo, &commit).await?;
        let affected = self.affected(repo, &files, None).await?;
        let options = self.workflow_options();
        let wanted = cron.to_owned();
        let find = move || starts(files, &options, &Event::Schedule { cron: &wanted });
        let mut started = self.render_document(find).await?.into_iter();
        let start = started.find(|start| start.path == path && start.workflow.is_ok());
        let Some(start) = start else {
            return Ok(());
        };
        let source = (repo.id, name.as_bytes());
        let standing = self.standing_of_head(repo, source, commit.as_str()).await?;
        let server = self.web_base();
        let id = repo.id.to_string();
        let github = Scheduled {
            place: Place {
                server: &server,
                owner: &repo.namespace,
                repository: &repo.name,
                id: &id,
                default_branch: &repo.default_branch,
                actor: "",
            },
            full_ref: &format!("refs/heads/{}", repo.default_branch),
            commit: commit.as_str(),
            workflow: path,
            cron,
        }
        .context();
        let trigger = Trigger {
            repo,
            key: format!("schedule:{}:{cron}", at.unix_timestamp()),
            event: "schedule",
            commit: &commit,
            ref_name: name.as_bytes(),
            at,
            actor: None,
            mr: None,
            standing,
            is_by_known_author: false,
            github,
            inputs: Object::default(),
            changed_tests: None,
            affected,
        };
        self.start_run(&trigger, start).await?;
        Ok(())
    }
}

fn job_of(schedule: &Schedule) -> NewJob {
    let (repo, path, cron) = (schedule.repo_id, &schedule.workflow_path, &schedule.cron);
    let at = schedule.next_at.unix_timestamp();
    let payload = serde_json::json!({
        "repo_id": repo.to_string(),
        "schedules": true,
        "workflow": path,
        "cron": cron,
        "due_at": at,
    });
    NewJob::new("default", WORKFLOW_TRIGGER, payload).dedupe_key(format!(
        "{WORKFLOW_TRIGGER}:schedule:{repo}:{at}:{path}:{cron}"
    ))
}
