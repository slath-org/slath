// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The jobs of a workflow.

use std::collections::HashSet;

use crate::container::{Container, Service};
use crate::reader::{Fields, Reader, Values};
use crate::schema::JOB;
use crate::settings::{Concurrency, Defaults, Permissions};
use crate::step::Step;
use crate::strategy::Strategy;
use crate::trigger::is_name;
use crate::yaml::{Content, Node};
use crate::{Condition, Position, Setting, Template, scopes};

/// The most jobs a run may have.
pub const MAX_JOBS: usize = 256;

#[derive(Debug, Clone)]
pub struct Job {
    pub id: String,
    pub at: Position,
    pub name: Option<Template>,
    /// The labels a runner must have, all of them.
    pub runs_on: Vec<Template>,
    /// The IDs of the jobs to wait for.
    pub needs: Vec<String>,
    pub condition: Option<Condition>,
    pub strategy: Strategy,
    pub container: Option<Container>,
    /// Containers beside the job, by name.
    pub services: Vec<(String, Service)>,
    pub env: Values,
    pub defaults: Defaults,
    /// Those of the workflow if it's missing.
    pub permissions: Option<Permissions>,
    pub concurrency: Option<Concurrency>,
    pub outputs: Values,
    pub timeout_minutes: Option<Setting<u32>>,
    pub continue_on_error: Option<Setting<bool>>,
    /// Where the file says that it has to fail without the change of a
    /// merge request.
    pub fails_without_change: Option<Position>,
    pub steps: Vec<Step>,
}

impl Job {
    pub(crate) fn read_all(node: &Node, reader: &mut Reader) -> Vec<Self> {
        let entries = reader.named_entries(node, "`jobs`");
        if entries.is_empty() {
            reader.error(node.at, "a workflow needs at least one job");
        }
        if entries.len() > MAX_JOBS {
            let message = format!("a workflow can’t have more than {MAX_JOBS} jobs");
            reader.error(node.at, message);
            return Vec::new();
        }
        let mut jobs = Vec::new();
        for (key, node) in entries {
            if !is_name(&key.name) {
                let message = format!(
                    "`{}` can’t be a job’s ID: use letters, digits, `-`, and `_`, \
                     starting with a letter or `_`",
                    key.name
                );
                reader.error(key.at, message);
            }
            jobs.push(Self::read(&key.name, key.at, node, reader));
        }
        check_order(&jobs, reader);
        jobs
    }

    fn read(id: &str, at: Position, node: &Node, reader: &mut Reader) -> Self {
        let fields = reader.fields(node, &JOB);
        let first_reference = reader.references.len();
        let env = fields.get("env").map_or_else(Vec::new, |node| {
            reader.values(node, "`env`", scopes::JOB_ENV)
        });
        let outputs = fields.get("outputs").map_or_else(Vec::new, |node| {
            let entries = reader.named_entries(node, "`outputs`");
            reader.read_values(entries, "`outputs`", scopes::STEP)
        });
        let job = Self {
            id: id.to_owned(),
            at,
            name: fields
                .get("name")
                .and_then(|n| reader.template(n, "`name`", scopes::JOB)),
            runs_on: read_labels(fields, at, reader),
            needs: read_needs(fields, reader),
            condition: fields
                .get("if")
                .and_then(|n| reader.condition(n, scopes::JOB_IF)),
            strategy: fields
                .get("strategy")
                .map_or_else(Strategy::default, |n| Strategy::read(n, reader)),
            container: fields
                .get("container")
                .and_then(|n| Container::read(n, reader)),
            services: fields
                .get("services")
                .map_or_else(Vec::new, |n| Service::read_all(n, reader)),
            env,
            defaults: Defaults::read(fields, scopes::JOB, reader),
            permissions: Permissions::read(fields, reader),
            concurrency: Concurrency::read(fields, scopes::JOB, reader),
            outputs,
            timeout_minutes: fields
                .get("timeout-minutes")
                .and_then(|n| reader.count_setting(n, "`timeout-minutes`", scopes::JOB)),
            continue_on_error: fields
                .get("continue-on-error")
                .and_then(|n| reader.boolean_setting(n, "`continue-on-error`", scopes::JOB)),
            fails_without_change: fields.get("fails-without-change").and_then(|node| {
                let is_set = reader.boolean(node, "`fails-without-change`");
                is_set.filter(|is_set| *is_set).map(|_| node.at)
            }),
            steps: Step::read_all(
                fields.get("steps"),
                ("a job", at),
                scopes::JOB_STEPS,
                reader,
            ),
        };
        job.check_references(first_reference, reader);
        job
    }

    fn check_references(&self, start: usize, reader: &mut Reader) {
        reader.check_references(
            start,
            "needs",
            self.needs.iter().map(String::as_str),
            "this job’s `needs` doesn’t list that job",
        );
        reader.check_references(
            start,
            "steps",
            self.steps.iter().filter_map(|step| step.id.as_deref()),
            "no step of this job has that `id`",
        );
        if let Some(names) = self.strategy.names() {
            reader.check_references(
                start,
                "matrix",
                names,
                "this job’s `strategy.matrix` has no such name",
            );
        }
    }
}

fn read_labels(fields: Fields, at: Position, reader: &mut Reader) -> Vec<Template> {
    let Some(node) = fields.get("runs-on") else {
        reader.error(at, "a job needs `runs-on`, the labels of its runner");
        return Vec::new();
    };
    if let Content::Map(_) = node.content {
        let message = "runner groups aren’t supported; list the labels a runner must have";
        reader.error(node.at, message);
        return Vec::new();
    }
    let nodes = reader.one_or_more(node);
    if nodes.is_empty() {
        reader.error(node.at, "`runs-on` needs at least one label");
    }
    nodes
        .iter()
        .filter_map(|node| reader.template(node, "a label", scopes::JOB))
        .collect()
}

fn read_needs(fields: Fields, reader: &mut Reader) -> Vec<String> {
    let Some(node) = fields.get("needs") else {
        return Vec::new();
    };
    let mut needs = Vec::new();
    let mut known = HashSet::new();
    for node in reader.one_or_more(node) {
        let Some(id) = reader.text(node, "a job in `needs`") else {
            continue;
        };
        if known.insert(id) {
            needs.push(id.to_owned());
        } else {
            reader.error(node.at, format!("`needs` lists `{id}` twice"));
        }
    }
    needs
}

/// Every needed job must exist, and none may wait for itself.
fn check_order(jobs: &[Job], reader: &mut Reader) {
    let ids: HashSet<&str> = jobs.iter().map(|job| job.id.as_str()).collect();
    for job in jobs {
        for id in job.needs.iter().filter(|id| !ids.contains(id.as_str())) {
            let message = format!("`{}` needs `{id}`, which doesn’t exist", job.id);
            reader.error(job.at, message);
        }
    }
    // Take away the jobs that can run until none is left, or only those
    // that wait for each other.
    let mut waiting: Vec<&Job> = jobs.iter().collect();
    loop {
        let left: HashSet<&str> = waiting.iter().map(|job| job.id.as_str()).collect();
        let before = waiting.len();
        waiting.retain(|job| job.needs.iter().any(|id| left.contains(id.as_str())));
        if waiting.len() == before {
            break;
        }
    }
    // Of the rest, some only wait for the circle: follow one to it.
    let Some(mut job) = waiting.first().copied() else {
        return;
    };
    let mut path: Vec<&str> = Vec::new();
    while !path.contains(&job.id.as_str()) {
        path.push(&job.id);
        let next = waiting.iter().find(|other| job.needs.contains(&other.id));
        job = next.copied().unwrap_or(job);
    }
    let start = path.iter().position(|id| *id == job.id).unwrap_or(0);
    path.push(&job.id);
    let circle: Vec<_> = path[start..].iter().map(|id| format!("`{id}`")).collect();
    let message = format!("these jobs wait for each other: {}", circle.join(" needs "));
    reader.error(job.at, message);
}
