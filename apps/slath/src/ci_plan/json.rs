// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What an event would run, for tools (`docs/cli/ci-plan.schema.json`).

use std::collections::BTreeMap;

use serde_json::{Value as Json, json};
use slath_ci::preview::{Fate, JobPreview, Planned, Preview};
use slath_ci::progress::Skipped;
use slath_workflow::settings::Permissions;

use super::{Kind, Plan, changes, permissions};

pub fn as_json(ok: bool, plan: &Plan) -> Json {
    let situation = &plan.situation;
    let event = match (&situation.tag, situation.kind) {
        (Some(_), _) => "tag",
        (None, Kind::Push) => "push",
        (None, Kind::MergeRequest) => "merge_request",
        (None, Kind::Manual) => "manual",
    };
    let since = situation.since.as_ref();
    let since = since.map(|s| json!({"branch": s.name, "commit": s.commit.to_string()}));
    let workflow = |workflow: &Preview| {
        let jobs = workflow.result.as_deref().unwrap_or_default();
        json!({
            "path": workflow.path,
            "name": workflow.name,
            "left_out": workflow.is_left_out,
            "error": workflow.result.as_ref().err(),
            "jobs": jobs.iter().map(job_json).collect::<Vec<_>>(),
        })
    };
    json!({
        "ok": ok,
        "event": event,
        "branch": situation.branch,
        "target": situation.target,
        "tag": situation.tag,
        "compared_with": since,
        "changed_files": situation.changed,
        "workflows": plan.workflows.iter().map(workflow).collect::<Vec<_>>(),
        "changes": plan.changes.as_ref().map(changes::as_json),
    })
}

pub fn by_name(of: Permissions) -> BTreeMap<&'static str, &'static str> {
    permissions(of).into_iter().collect()
}

fn job_json(job: &JobPreview) -> Json {
    let mut runs = Vec::new();
    let (mut unknown, mut reason, mut after_failure) = (None, None, false);
    let state = match &job.fate {
        Fate::Runs(jobs) => {
            let run = |job: &Planned| {
                json!({
                    "name": job.name,
                    "status": job.context,
                    "labels": job.labels,
                    "image": job.image,
                })
            };
            runs = jobs.iter().map(run).collect();
            "runs"
        }
        Fate::RunsSomehow { unknown: value } => {
            unknown = Some(value);
            "runs"
        }
        Fate::MayRun { unknown: value } => {
            unknown = Some(value);
            "may_run"
        }
        Fate::Skipped {
            why,
            runs_after_failure,
        } => {
            after_failure = *runs_after_failure;
            let is_own = *why == Skipped::Condition;
            reason = Some(if is_own { "condition" } else { "needs" }.to_owned());
            "skipped"
        }
        Fate::Fails(why) => {
            reason = Some(why.clone());
            "fails"
        }
    };
    json!({
        "id": job.id,
        "needs": job.needs,
        "state": state,
        "reason": reason,
        "unknown": unknown,
        "runs_after_failure": after_failure,
        "runs": runs,
        "permissions": by_name(job.permissions),
        "secrets": job.secrets,
        "variables": job.variables,
    })
}
