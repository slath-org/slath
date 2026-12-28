// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Commit statuses: reports on a commit by an authenticated reporter
//! (evidence class "reported": Slath knows who reported it, not that the
//! check ran), and which reports satisfy a merge request's required checks
//! (spec/07 commit statuses, spec/05 verdicts and requirements).

use std::fmt::Write as _;

use slath_core::authz::{Action, Subject};
use slath_core::ids::RepoId;
use slath_db::merge_requests::MergeRequest;
use slath_db::statuses::{Annotation, NewStatus, Reporter, Status};
use slath_git::ObjectId;

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::mr_reviews::Requirement;
use crate::protections::{Effective, RequiredCheck};

/// At most this many statuses per commit and context.
pub const MAX_PER_CONTEXT: i64 = 1000;

/// A status as reported.
#[derive(Debug, Clone, Default)]
pub struct StatusInput {
    pub state: String,
    pub context: String,
    pub description: Option<String>,
    pub target_url: Option<String>,
    pub annotations: Vec<AnnotationInput>,
    /// None if it says nothing about them.
    pub affected_targets: Option<Vec<String>>,
}

/// A line annotation as reported; every field is checked.
#[derive(Debug, Clone, Default)]
pub struct AnnotationInput {
    pub path: String,
    pub line_start: Option<i32>,
    pub line_end: Option<i32>,
    pub severity: String,
    pub category: Option<String>,
    pub message: String,
}

/// The neutral categories of findings.
pub const CATEGORIES: [&str; 8] = [
    "correctness",
    "security",
    "tests",
    "dependencies",
    "scope",
    "maintainability",
    "docs",
    "other",
];

/// The most characters the name of a target may have.
const MAX_TARGET: usize = 200;

/// The names of targets, each once.
fn check_targets(targets: &[String], max: usize) -> Result<Vec<String>> {
    let refuse = |field: &str, code, message: String| {
        Err(ServiceError::invalid(
            &format!("affected_targets{field}"),
            code,
            message,
        ))
    };
    if targets.len() > max {
        let message = format!("Report at most {max} targets per status (limits.status_targets).");
        return refuse("", "too_many", message);
    }
    let mut names: Vec<String> = Vec::with_capacity(targets.len());
    let mut seen = std::collections::HashSet::new();
    for (i, name) in targets.iter().enumerate() {
        let is_short = (1..=MAX_TARGET).contains(&name.chars().count());
        if !is_short || name.trim() != name || name.chars().any(char::is_control) {
            let message = format!(
                "Use 1 to {MAX_TARGET} characters, without control characters and without \
                 spaces around them."
            );
            return refuse(&format!("[{i}]"), "invalid", message);
        }
        if seen.insert(name) {
            names.push(name.clone());
        }
    }
    Ok(names)
}

/// The most lines one annotation may span.
const MAX_LINES: i32 = 500;

/// Checks one annotation's fields (not yet whether its lines exist).
fn check_annotation(i: usize, a: &AnnotationInput, max_bytes: usize) -> Result<Annotation> {
    let bad = |field: &str, msg: &str| {
        ServiceError::invalid(&format!("annotations[{i}].{field}"), "invalid", msg)
    };
    if a.path.is_empty()
        || a.path.len() > 4096
        || a.path.starts_with('/')
        || a.path.chars().any(char::is_control)
        || a.path
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..")
    {
        return Err(bad(
            "path",
            "Name a file of the commit, relative to its root.",
        ));
    }
    let start = a
        .line_start
        .ok_or_else(|| bad("line_start", "Give the first line (from 1)."))?;
    let end = a.line_end.unwrap_or(start);
    if start < 1 {
        return Err(bad("line_start", "Lines start at 1."));
    }
    if end < start || end - start >= MAX_LINES {
        return Err(bad(
            "line_end",
            &format!("Use a line at or after line_start, at most {MAX_LINES} lines in all."),
        ));
    }
    if !matches!(a.severity.as_str(), "notice" | "warning" | "failure") {
        return Err(bad("severity", "Use notice, warning, or failure."));
    }
    let category = a.category.as_deref().unwrap_or("other");
    if !CATEGORIES.contains(&category) {
        return Err(bad(
            "category",
            &format!("Use one of: {}.", CATEGORIES.join(", ")),
        ));
    }
    let message = a.message.trim();
    if message.is_empty()
        || message.len() > max_bytes
        || message
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(bad(
            "message",
            &format!(
                "Write up to {max_bytes} bytes of plain text, without control characters other than newlines and tabs."
            ),
        ));
    }
    Ok(Annotation {
        path: a.path.clone(),
        line_start: start,
        line_end: end,
        severity: a.severity.clone(),
        category: category.to_owned(),
        message: message.to_owned(),
    })
}

fn check_url(u: &str) -> Result<()> {
    let bad = || {
        ServiceError::invalid(
            "target_url",
            "invalid",
            "Use an https:// URL (http:// only for localhost).",
        )
    };
    let url = url::Url::parse(u).map_err(|_| bad())?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    match url.scheme() {
        "https" => {}
        "http" if local => {}
        _ => return Err(bad()),
    }
    if u.len() > 2048 {
        return Err(bad());
    }
    Ok(())
}

/// An annotation as the API and webhooks show it.
#[must_use]
pub fn annotation_json(a: &Annotation) -> serde_json::Value {
    serde_json::json!({
        "path": a.path,
        "line_start": a.line_start,
        "line_end": a.line_end,
        "severity": a.severity,
        "category": a.category,
        "message": a.message,
    })
}

/// The status of each context, newest first: the latest one. Where Slath's
/// own CI has reported, only that counts, so nobody can hide its result.
#[must_use]
pub fn latest_per_context(all: &[Status]) -> Vec<Status> {
    let mut out: Vec<Status> = Vec::new();
    for s in all {
        if out.iter().all(|o| o.context != s.context) {
            out.push(of_ci(all, &s.context).unwrap_or(s).clone());
        }
    }
    out
}

/// Whether a status in this state can meet a required check.
pub(crate) fn can_pass(state: &str) -> bool {
    matches!(state, "success" | "skipped")
}

/// Whether a status says how a check went, or that it still runs. The
/// others need nobody's attention.
#[must_use]
pub fn has_verdict(s: &Status) -> bool {
    !matches!(s.state.as_str(), "skipped" | "neutral")
}

/// What Slath's own CI says about a context. A push and a merge request can
/// both run it on the same commit: the latest result of each counts, and of
/// these the worst, so a success doesn't hide a failure of the other. That
/// it was skipped only counts if it never ran: the same commit can be
/// pushed to a branch for which it isn't meant.
fn of_ci<'a>(all: &'a [Status], context: &str) -> Option<&'a Status> {
    let of_ci = |s: &&Status| s.is_ci && s.context == context;
    let ran = |s: &&Status| s.state != "skipped";
    let has_run = all.iter().filter(of_ci).any(|s| ran(&s));
    let mut latest: Vec<&Status> = Vec::new();
    for s in all.iter().filter(of_ci).filter(|s| !has_run || ran(s)) {
        if latest.iter().all(|l| l.ci_event != s.ci_event) {
            latest.push(s);
        }
    }
    let badness = |s: &&Status| match s.state.as_str() {
        "skipped" if !s.after_failure => 0,
        "skipped" | "success" => 1,
        "pending" => 2,
        _ => 3,
    };
    // Of equally bad ones, the newest.
    latest.into_iter().rev().max_by_key(badness)
}

/// The statuses that can meet a required check, newest first. Once Slath's
/// own CI has reported it, those of others can't, unless the rule names
/// who has to report it, and Slath isn't among them.
pub(crate) fn candidates<'a>(all: &'a [Status], check: &RequiredCheck) -> Vec<&'a Status> {
    match of_ci(all, &check.context) {
        Some(status) if check.is_for_slath() => vec![status],
        _ => all.iter().filter(|s| s.context == check.context).collect(),
    }
}

/// Who reported a status, in a sentence.
fn reporter_name(s: &Status) -> &str {
    if s.is_ci {
        return "Slath";
    }
    if s.is_by_job {
        return "a CI job";
    }
    s.reporter.as_deref().unwrap_or("a deleted user")
}

/// A status by the merge request's author doesn't count.
const OWN: &str = "the author can't report their own checks";
/// The rule says who has to report the check.
const NOT_LISTED: &str = "only the listed reporters count";
/// A status by a bot of the author doesn't count.
const OWN_BOTS: &str = "bots of the author can't report its checks";
/// Neither does one by a CI job.
const BY_JOB: &str =
    "the merge request's code decides what a job reports; require the job itself instead";

/// What the required checks say about a commit.
#[derive(Debug, Default)]
pub(crate) struct Checks {
    /// One for each.
    pub requirements: Vec<Requirement>,
    /// The one-maintainer policy met one: a status of the maintainer's bot
    /// named as the context's reporter, which neither wrote the merge
    /// request nor pushed a revision of it.
    pub by_policy: bool,
    /// One has a result that counts, and it isn't good enough.
    pub has_failed: bool,
}

impl Services {
    /// Reports a status on a commit of the repository (`status.write`). A
    /// CI job reports only on the commit that it runs for, and the lines it
    /// comments on don't become threads, since those have an author.
    pub async fn report_status(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        oid: &str,
        s: &StatusInput,
    ) -> Result<Status> {
        // Visible to the reporter (a token may have `statuses:write` alone).
        let a = match self.resolve_repo(subject, ns, repo).await? {
            crate::repos::Resolved::Repo(a) => *a,
            crate::repos::Resolved::Moved { namespace, name } => {
                return Err(ServiceError::Moved { namespace, name });
            }
        };
        // A task token reports only on its order's merge request heads.
        let a = self
            .task_clear(subject, a, crate::work_orders::TaskItem::Commit(oid))
            .await?;
        self.authorize(subject, &a, Action::StatusWrite)?;
        let reporter = match subject {
            Subject::User { id, .. } => Reporter::Account(*id),
            Subject::Job { id, .. } => {
                let own = slath_db::ci_tasks::commit_of(&self.pool, *id).await?;
                if own.as_deref() != Some(oid) {
                    return Err(ServiceError::Forbidden);
                }
                Reporter::Job(*id)
            }
            _ => return Err(ServiceError::Unauthenticated),
        };
        let account = match reporter {
            Reporter::Account(id) => Some(id),
            Reporter::Job(_) => None,
        };
        if !matches!(
            s.state.as_str(),
            "pending" | "success" | "failure" | "error" | "skipped" | "neutral"
        ) {
            return Err(ServiceError::invalid(
                "state",
                "invalid",
                "Use pending, success, failure, error, skipped, or neutral.",
            ));
        }
        let context = s.context.trim();
        if !crate::protections::valid_context(context) {
            return Err(ServiceError::invalid(
                "context",
                "invalid",
                "Use up to 100 letters, digits, spaces, and . _ / : -",
            ));
        }
        let description = s
            .description
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty());
        if description.is_some_and(|d| d.chars().count() > 1000 || d.chars().any(char::is_control))
        {
            return Err(ServiceError::invalid(
                "description",
                "invalid",
                "Use at most 1000 characters, without control characters.",
            ));
        }
        let target_url = s
            .target_url
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty());
        if let Some(u) = target_url {
            check_url(u)?;
        }
        let max = self.config.limits.status_annotations;
        if s.annotations.len() > max {
            return Err(ServiceError::invalid(
                "annotations",
                "too_many",
                format!("Report at most {max} annotations per status (limits.status_annotations)."),
            ));
        }
        let max_bytes = self.config.limits.status_annotation_max_bytes.as_usize();
        let annotations = s
            .annotations
            .iter()
            .enumerate()
            .map(|(i, a)| check_annotation(i, a, max_bytes))
            .collect::<Result<Vec<_>>>()?;
        let most = self.config.limits.status_targets;
        let targets = s.affected_targets.as_deref();
        let targets = targets.map(|t| check_targets(t, most)).transpose()?;
        // Only full commit IDs of this repository.
        let oid = ObjectId::parse(oid).map_err(|_| ServiceError::NotFound)?;
        let kind = self
            .runner
            .repo(&self.repo_path(a.repo.id))
            .args(["cat-file", "-t", "--end-of-options", oid.as_str()])
            .output()
            .await
            .map_err(ServiceError::internal)?;
        if !kind.status.success() || kind.stdout.trim_ascii() != b"commit" {
            return Err(ServiceError::NotFound);
        }
        self.check_annotated_lines(a.repo.id, &oid, &annotations)
            .await?;
        if slath_db::statuses::count(&self.pool, a.repo.id, oid.as_str(), context).await?
            >= MAX_PER_CONTEXT
        {
            return Err(ServiceError::invalid(
                "context",
                "too_many",
                format!("This commit already has {MAX_PER_CONTEXT} statuses for this context."),
            ));
        }
        let origin = self.origin_of(subject, &a.repo).await?;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let id = slath_db::statuses::insert(
            &mut tx,
            &NewStatus {
                origin,
                repo: a.repo.id,
                commit_oid: oid.as_str(),
                context,
                state: &s.state,
                description,
                target_url,
                reporter,
                annotations: &annotations,
                affected_targets: targets.as_deref(),
            },
        )
        .await?;
        if let Some(reporter) = account {
            self.project_findings(
                &mut tx,
                &crate::findings::Report {
                    repo: a.repo.id,
                    commit: &oid,
                    context,
                    status: id,
                    reporter,
                    origin,
                },
                &annotations,
            )
            .await?;
        }
        tx.commit().await.map_err(ServiceError::internal)?;
        if s.state != "pending" {
            self.wake_queues_of(a.repo.id, oid.as_str()).await;
        }
        if targets.is_some() {
            // They may decide about the lanes of a merge queue.
            self.wake_queues_in(a.repo.id).await;
        }
        if can_pass(&s.state) {
            self.queue_auto_merges_in(a.repo.id).await;
            self.queue_attention_in(a.repo.id).await;
        }
        self.emit_webhook(
            a.repo.id,
            account,
            ("status", Some(s.state.as_str())),
            crate::webhooks::Needs::Repo,
            serde_json::json!({"status": {
                "commit": oid.as_str(),
                "context": context,
                "state": s.state,
                "description": description,
                "untrusted_content": true,
                "origin": origin.as_str(),
                "target_url": target_url,
                "annotations": annotations.iter().map(annotation_json).collect::<Vec<_>>(),
                "affected_targets": targets,
                "api_url": format!(
                    "{}/api/v1/repos/{}/{}/commits/{}/statuses",
                    self.config.server.public_url.origin().trim_end_matches('/'),
                    a.repo.namespace,
                    a.repo.name,
                    oid.as_str()
                ),
            }}),
        )
        .await;
        slath_db::statuses::for_commit(&self.pool, a.repo.id, oid.as_str())
            .await?
            .into_iter()
            .find(|s| s.id == id)
            .ok_or(ServiceError::NotFound)
    }

    /// Fails unless every annotation's lines exist at the commit.
    async fn check_annotated_lines(
        &self,
        repo: RepoId,
        oid: &ObjectId,
        annotations: &[Annotation],
    ) -> Result<()> {
        let dir = self.repo_path(repo);
        let mut lines = std::collections::HashMap::<&str, Option<u32>>::new();
        for (i, a) in annotations.iter().enumerate() {
            let n = match lines.get(a.path.as_str()) {
                Some(n) => *n,
                None => {
                    let n =
                        slath_git::linemap::line_count(&self.runner, &dir, oid, a.path.as_bytes())
                            .await
                            .map_err(ServiceError::internal)?;
                    lines.insert(&a.path, n);
                    n
                }
            };
            let Some(n) = n else {
                return Err(ServiceError::invalid(
                    &format!("annotations[{i}].path"),
                    "not_found",
                    "The commit has no such file.",
                ));
            };
            if u32::try_from(a.line_end).map_or(true, |e| e > n) {
                return Err(ServiceError::invalid(
                    &format!("annotations[{i}].line_end"),
                    "invalid",
                    format!("The file has {n} lines at this commit."),
                ));
            }
        }
        Ok(())
    }

    /// The latest status of each context on a commit.
    pub async fn commit_statuses(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        oid: &str,
    ) -> Result<Vec<Status>> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        let oid = ObjectId::parse(oid).map_err(|_| ServiceError::NotFound)?;
        // A work order's content trust hides commits that only withheld
        // merge requests reach; their statuses (annotations name paths and
        // lines of that code) go with them.
        if self
            .content_trust_hides_commit(subject, a.repo.id, &oid)
            .await?
        {
            return Err(ServiceError::NotFound);
        }
        let all = slath_db::statuses::for_commit(&self.pool, a.repo.id, oid.as_str()).await?;
        Ok(latest_per_context(&all))
    }

    /// The latest status per context of each of a merge request's
    /// commits.
    pub async fn statuses_of_commits(
        &self,
        repo: RepoId,
        oids: &[String],
    ) -> Result<std::collections::HashMap<String, Vec<Status>>> {
        let mut out = std::collections::HashMap::new();
        for oid in oids {
            let all = slath_db::statuses::for_commit(&self.pool, repo, oid).await?;
            if !all.is_empty() {
                out.insert(oid.clone(), latest_per_context(&all));
            }
        }
        Ok(out)
    }

    /// The latest statuses of the merge request's head.
    pub async fn mr_statuses(&self, m: &MergeRequest) -> Result<Vec<Status>> {
        let Some(head) = m.head_oid.as_deref() else {
            return Ok(Vec::new());
        };
        let all = slath_db::statuses::for_commit(&self.pool, m.repo_id, head).await?;
        Ok(latest_per_context(&all))
    }

    /// Why a reporter's status doesn't count for this merge request, if it
    /// doesn't.
    pub(crate) async fn not_counting(
        &self,
        m: &MergeRequest,
        check: &RequiredCheck,
        status: &Status,
    ) -> Result<Option<&'static str>> {
        if status.is_ci {
            // What Slath has seen itself counts whoever's push started it.
            return Ok((!check.is_for_slath()).then_some(NOT_LISTED));
        }
        if status.is_by_job {
            return Ok(Some(BY_JOB));
        }
        let Some(u) = status.reporter_id else {
            return Ok(Some("its reporter's account was deleted"));
        };
        if m.author_id == Some(u) {
            return Ok(Some(OWN));
        }
        if m.author_id.is_some()
            && slath_db::users::bot_sole_person(&self.pool, u).await? == m.author_id
        {
            return Ok(Some(OWN_BOTS));
        }
        if check.reporters.is_some() && !check.names(u) {
            return Ok(Some(NOT_LISTED));
        }
        Ok(None)
    }

    /// One requirement per required check: its latest status from a
    /// reporter who counts, on the commit that will land (spec/05).
    pub(crate) async fn check_requirements(
        &self,
        m: &MergeRequest,
        eff: &Effective,
        up_to_date: bool,
    ) -> Result<Vec<Requirement>> {
        let checks = self.checks_with_policy(m, None, eff, up_to_date).await?;
        Ok(checks.requirements)
    }

    /// The required checks' requirements, and what else there is to know
    /// about them. `change` is the head of the change itself, if what lands
    /// is another commit: a check about the change counts from there.
    pub(crate) async fn checks_with_policy(
        &self,
        m: &MergeRequest,
        change: Option<&str>,
        eff: &Effective,
        up_to_date: bool,
    ) -> Result<Checks> {
        let mut out = Vec::new();
        let mut by_policy = false;
        let mut has_failed = false;
        if eff.required_checks.is_empty() {
            return Ok(Checks::default());
        }
        let Some(head) = m.head_oid.as_deref() else {
            return Ok(Checks::default());
        };
        // Computed once, when a status of the author's bot asks for it.
        let mut policy: Option<bool> = None;
        let mut pushers: Option<Vec<String>> = None;
        let all = slath_db::statuses::for_commit(&self.pool, m.repo_id, head).await?;
        let is_about_change = |c: &RequiredCheck| slath_ci::without::is_about_change(&c.context);
        let of_change = match change {
            Some(change) if eff.required_checks.iter().any(is_about_change) => {
                Some(slath_db::statuses::for_commit(&self.pool, m.repo_id, change).await?)
            }
            _ => None,
        };
        let of_change = of_change.as_ref().unwrap_or(&all);
        for check in &eff.required_checks {
            let ctx = &check.context;
            // Others may use such a name for anything.
            let of_change = of_ci(of_change, ctx).filter(|_| is_about_change(check));
            let of_change = of_change.filter(|_| check.is_for_slath());
            if of_change.is_none() && !eff.statuses_on_head_ok && !up_to_date {
                // Rebase and merge commits are new commits; they need their own.
                out.push(Requirement {
                    key: "statuses",
                    state: "pending",
                    tone: "waiting",
                    reason: format!("{ctx}: needs a status on the commit that lands, since the head's don't count here."),
                    fix: Some("Update the branch so it can be fast-forwarded".to_owned()),
                });
                continue;
            }
            let mut ignored = Vec::new();
            let mut counted = None;
            let mut counted_by_policy = false;
            // Every ignored report is the author's own (or their bots').
            let mut only_own = true;
            for s in of_change.map_or_else(|| candidates(&all, check), |s| vec![s]) {
                let why = self.not_counting(m, check, s).await?;
                if why == Some(OWN_BOTS)
                    && self
                        .maintainers_ci_bot(m, eff, check, s, (&mut policy, &mut pushers))
                        .await?
                {
                    counted = Some(s);
                    counted_by_policy = true;
                    break;
                }
                match why {
                    None => {
                        counted = Some(s);
                        break;
                    }
                    Some(why) => {
                        only_own &= why == OWN || why == OWN_BOTS;
                        let by = reporter_name(s);
                        let ignore = format!("the report by {by} doesn't count: {why}");
                        // One job reports more than once.
                        if !ignored.contains(&ignore) {
                            ignored.push(ignore);
                        }
                    }
                }
            }
            let by = reporter_name;
            let under = if counted_by_policy {
                " under the one-maintainer policy"
            } else {
                ""
            };
            out.push(match counted {
                Some(s) if s.state == "success" => {
                    by_policy |= counted_by_policy;
                    Requirement {
                        key: "statuses",
                        state: "met",
                        tone: "done",
                        reason: format!("{ctx}: success, reported by {}{under}.", by(s)),
                        fix: None,
                    }
                }
                Some(s) if s.needs_trust() => Requirement {
                    key: "statuses",
                    state: "pending",
                    tone: "waiting",
                    reason: format!("{ctx} needs a trusted run{under}."),
                    fix: Some("Review the changes, then run them as trusted".to_owned()),
                },
                Some(s) if s.state == "pending" => Requirement {
                    key: "statuses",
                    state: "pending",
                    tone: "waiting",
                    reason: format!("{ctx}: pending, reported by {}{under}.", by(s)),
                    fix: Some("Wait for the check".to_owned()),
                },
                Some(s) if s.after_failure => Requirement {
                    key: "statuses",
                    state: "unmet",
                    tone: "blocking",
                    reason: format!("{ctx}: skipped, since a job it needs hasn't succeeded."),
                    fix: Some("Fix what that job found and push again".to_owned()),
                },
                Some(s) if s.state == "skipped" && check.skipped_ok => {
                    by_policy |= counted_by_policy;
                    Requirement {
                        key: "statuses",
                        state: "met",
                        tone: "done",
                        reason: format!("{ctx}: skipped, reported by {}{under}.", by(s)),
                        fix: None,
                    }
                }
                Some(s) if !has_verdict(s) => Requirement {
                    key: "statuses",
                    state: "unmet",
                    tone: "blocking",
                    reason: format!(
                        "{ctx}: {}, reported by {}, but it has to succeed here.",
                        s.state,
                        by(s)
                    ),
                    fix: Some("Have it run, or change in branch protection when it's required".to_owned()),
                },
                Some(s) => Requirement {
                    key: "statuses",
                    state: "unmet",
                    tone: "blocking",
                    reason: format!("{ctx}: {}, reported by {}{under}.", s.state, by(s)),
                    fix: Some("Fix what the check found and push again".to_owned()),
                },
                None if ignored.is_empty() => Requirement {
                    key: "statuses",
                    state: "pending",
                    tone: "waiting",
                    reason: format!("{ctx}: no status yet."),
                    fix: Some("Wait for the check".to_owned()),
                },
                None => Requirement {
                    key: "statuses",
                    state: "unmet",
                    tone: "blocking",
                    reason: format!("{ctx}: no status counts; {}.", ignored.join("; ")),
                    fix: Some(if only_own && self.author_alone(m).await? {
                        "Report it with an account that isn't the author's or one of their bots, don't require it in branch protection, or, under the one-maintainer policy, report it with a bot for your CI and name that bot as the check's reporter".to_owned()
                    } else if only_own {
                        "Report it with an account that isn't the author's or one of their bots, or don't require it in branch protection".to_owned()
                    } else if check.reporters.as_ref().is_some_and(|r| r.slath) {
                        "Let Slath's own CI run it".to_owned()
                    } else {
                        "Have an allowed reporter report it".to_owned()
                    }),
                },
            });
            has_failed |= counted.is_some() && out.last().is_some_and(|r| r.state == "unmet");
        }
        // A check its entry would leave out, required as a name it lists
        // isn't in effect, says so.
        for (r, c) in out.iter_mut().zip(&eff.required_checks) {
            if let Some(why) = &c.why {
                let _ = write!(r.reason, " Required, as {why}.");
            }
        }
        Ok(Checks {
            requirements: out,
            by_policy,
            has_failed,
        })
    }

    /// Whether the merge request's author is the only person with write
    /// access to its repository.
    async fn author_alone(&self, m: &MergeRequest) -> Result<bool> {
        let Some(repo) = slath_db::repos::get(&self.pool, m.repo_id).await? else {
            return Ok(false);
        };
        Ok(m.author_id.is_some() && self.sole_maintainer(&repo).await? == m.author_id)
    }

    /// Whether a status of the author's bot counts under the one-maintainer
    /// policy: it applies, the author is the maintainer, the rule names the
    /// bot as the context's reporter, and the bot pushed no revision of the
    /// merge request. `cache` keeps the policy and the pushers across checks.
    async fn maintainers_ci_bot(
        &self,
        m: &MergeRequest,
        eff: &Effective,
        check: &RequiredCheck,
        status: &Status,
        (policy, pushers): (&mut Option<bool>, &mut Option<Vec<String>>),
    ) -> Result<bool> {
        let Some(bot) = status.reporter_id else {
            return Ok(false);
        };
        if !check.names(bot) {
            return Ok(false);
        }
        if policy.is_none() {
            let applies = match slath_db::repos::get(&self.pool, m.repo_id).await? {
                Some(repo) => self.one_maintainer(&repo, eff).await?.is_some_and(|o| {
                    o.applies && o.maintainer.as_ref().map(|(u, _)| *u) == m.author_id
                }),
                None => false,
            };
            *policy = Some(applies);
        }
        if *policy != Some(true) {
            return Ok(false);
        }
        if pushers.is_none() {
            *pushers = Some(
                slath_db::merge_requests::revisions(&self.pool, m.id)
                    .await?
                    .into_iter()
                    .filter_map(|r| r.pushed_by)
                    .collect(),
            );
        }
        let name = status.reporter.as_deref().unwrap_or_default();
        Ok(!pushers
            .as_ref()
            .is_some_and(|p| p.iter().any(|x| x == name)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protections::Reporters;
    use slath_core::ids::UserId;

    fn note(path: &str, start: i32, end: Option<i32>, message: &str) -> AnnotationInput {
        AnnotationInput {
            path: path.to_owned(),
            line_start: Some(start),
            line_end: end,
            severity: "warning".to_owned(),
            category: None,
            message: message.to_owned(),
        }
    }

    #[test]
    fn annotations() {
        let ok = check_annotation(0, &note("src/a.rs", 3, None, " unused \n"), 100).unwrap();
        assert_eq!((ok.line_start, ok.line_end), (3, 3));
        assert_eq!(ok.category, "other");
        assert_eq!(ok.message, "unused");
        assert!(check_annotation(0, &note("a", 1, Some(500), "x"), 100).is_ok());
        let field = |e: ServiceError| match e {
            ServiceError::Invalid(f) => f[0].field.clone(),
            other => panic!("{other:?}"),
        };
        for (n, field_name) in [
            (note("", 1, None, "x"), "annotations[2].path"),
            (note("/etc/passwd", 1, None, "x"), "annotations[2].path"),
            (note("a/../b", 1, None, "x"), "annotations[2].path"),
            (note("a//b", 1, None, "x"), "annotations[2].path"),
            (note("a", 0, None, "x"), "annotations[2].line_start"),
            (note("a", 5, Some(4), "x"), "annotations[2].line_end"),
            (note("a", 1, Some(501), "x"), "annotations[2].line_end"),
            (note("a", 1, None, "  "), "annotations[2].message"),
            (
                note("a", 1, None, &"x".repeat(101)),
                "annotations[2].message",
            ),
            (note("a", 1, None, "a\u{1b}[31m"), "annotations[2].message"),
        ] {
            assert_eq!(field(check_annotation(2, &n, 100).unwrap_err()), field_name);
        }
        let mut n = note("a", 1, None, "x");
        n.severity = "error".to_owned();
        assert_eq!(
            field(check_annotation(0, &n, 100).unwrap_err()),
            "annotations[0].severity"
        );
        n.severity = "notice".to_owned();
        n.category = Some("style".to_owned());
        assert_eq!(
            field(check_annotation(0, &n, 100).unwrap_err()),
            "annotations[0].category"
        );
        n.category = Some("security".to_owned());
        assert_eq!(check_annotation(0, &n, 100).unwrap().category, "security");
    }

    #[test]
    fn urls() {
        assert!(check_url("https://ci.example.org/run/1").is_ok());
        assert!(check_url("http://localhost:8080/x").is_ok());
        for bad in [
            "http://ci.example.org",
            "javascript:alert(1)",
            "ftp://x",
            "not a url",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn conf_ci_15_targets_have_plain_names_and_a_limit() {
        let of = |names: &[&str]| {
            let names: Vec<String> = names.iter().map(|&n| n.to_owned()).collect();
            check_targets(&names, 3)
        };
        assert_eq!(of(&["//b", "//a", "//b"]).unwrap(), ["//b", "//a"]);
        assert!(of(&[]).unwrap().is_empty());
        assert!(of(&["1", "2", "3", "4"]).is_err());
        let long = "a".repeat(MAX_TARGET + 1);
        for bad in ["", " a", "a ", "a\nb", long.as_str()] {
            assert!(of(&["ok", bad]).is_err(), "{bad:?}");
        }
        assert!(of(&[&long[1..]]).is_ok());
    }

    #[test]
    fn conf_ci_01_nobody_hides_what_slaths_own_ci_reported() {
        let report = |context: &str, state: &str, event: Option<&str>| Status {
            id: uuid::Uuid::now_v7(),
            commit_oid: "1".repeat(40),
            context: context.to_owned(),
            state: state.to_owned(),
            description: None,
            target_url: None,
            is_ci: event.is_some(),
            ci_event: event.map(str::to_owned),
            run: None,
            after_failure: false,
            tries: Vec::new(),
            is_by_job: false,
            reporter_id: event.is_none().then(UserId::new),
            reporter: event.is_none().then(|| "bob".to_owned()),
            origin: slath_core::origin::Origin::Bot,
            created_at: time::OffsetDateTime::UNIX_EPOCH,
            annotations: Vec::new(),
            affected_targets: None,
        };
        let status = |context: &str, state: &str, is_ci: bool| {
            report(context, state, is_ci.then_some("push"))
        };
        // Newest first: bob reported after CI did.
        let all = [
            status("ci/CI/test", "success", false),
            status("ci/CI/test", "failure", true),
            status("ci/CI/test", "pending", true),
            status("lint", "success", false),
        ];
        let shown: Vec<(String, String)> = latest_per_context(&all)
            .into_iter()
            .map(|s| (s.context, s.state))
            .collect();
        let of = |context: &str, state: &str| (context.to_owned(), state.to_owned());
        let expected = [of("ci/CI/test", "failure"), of("lint", "success")];
        assert_eq!(shown, expected);

        let check = |context: &str, reporters| RequiredCheck {
            context: context.to_owned(),
            reporters,
            applies_to: None,
            skipped_ok: false,
            why: None,
        };
        let states = |check: &RequiredCheck| -> Vec<&str> {
            let found = candidates(&all, check).into_iter();
            found.map(|s| s.state.as_str()).collect()
        };
        assert_eq!(states(&check("ci/CI/test", None)), ["failure"]);
        assert_eq!(states(&check("lint", None)), ["success"]);
        // The rule asks for someone's report by name.
        let by = |slath, accounts| Some(Reporters { slath, accounts });
        let named = check("ci/CI/test", by(false, vec![UserId::new()]));
        assert_eq!(states(&named), ["success", "failure", "pending"]);
        // Of Slath and others, others count where Slath hasn't reported.
        for accounts in [vec![], vec![UserId::new()]] {
            let named = |context| check(context, by(true, accounts.clone()));
            assert_eq!(states(&named("ci/CI/test")), ["failure"]);
            assert_eq!(states(&named("lint")), ["success"]);
        }

        // A push and a merge request ran the same check, newest first.
        for (reports, expected) in [
            (
                &[("push", "success"), ("pull_request", "failure")][..],
                "failure",
            ),
            (
                &[("pull_request", "success"), ("push", "pending")],
                "pending",
            ),
            (&[("pull_request", "pending"), ("push", "error")], "error"),
            // It ran for one of them.
            (
                &[("pull_request", "skipped"), ("push", "success")],
                "success",
            ),
            (
                &[("push", "skipped"), ("pull_request", "skipped")],
                "skipped",
            ),
            // Later it was skipped for another branch with the same commit.
            (&[("push", "skipped"), ("push", "failure")], "failure"),
            // Running it again replaces the result of its own event.
            (
                &[
                    ("push", "success"),
                    ("pull_request", "success"),
                    ("push", "failure"),
                ],
                "success",
            ),
        ] {
            let of = |(event, state): &(&str, &str)| report("test", state, Some(event));
            let all: Vec<Status> = reports.iter().map(of).collect();
            assert_eq!(latest_per_context(&all)[0].state, expected, "{reports:?}");
            assert_eq!(candidates(&all, &check("test", None))[0].state, expected);
        }
    }
}
