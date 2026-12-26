// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Turns a planned job of a workflow into what its runner gets.

use std::time::Duration;

use slath_workflow::plan::PlannedJob;
use slath_workflow::{Setting, Template, Values, Workflow, container, job, step};

use crate::{Action, Container, Health, Job, Port, Service, Shell, Source, Step, Variable};

impl Job {
    pub fn new(workflow: &Workflow, job: &job::Job, planned: &PlannedJob) -> Self {
        let container = job.container.as_ref().zip(planned.image.clone());
        let service = |(name, image): &(String, String)| {
            let (_, service) = job.services.iter().find(|(of, _)| of == name)?;
            Some(Service::new(name, image, service))
        };
        let mut env = variables(&workflow.env);
        env.extend(variables(&job.env));
        // The job's defaults go before those of the workflow.
        let defaults = [&job.defaults, &workflow.defaults];
        let shell = defaults.iter().find_map(|d| d.shell);
        let directory = defaults.iter().find_map(|d| d.working_directory.as_ref());
        let step = |step: &step::Step| {
            let mut step = Step::from(step);
            if let Action::Run {
                shell: own_shell,
                working_directory,
                ..
            } = &mut step.action
            {
                *own_shell = own_shell.or(shell.map(Into::into));
                if working_directory.is_none() {
                    *working_directory = directory.map(text);
                }
            }
            step
        };
        Self {
            id: job.id.clone(),
            name: planned.name.clone(),
            container: container.map(|(container, image)| Container {
                image,
                env: variables(&container.env),
            }),
            services: planned.services.iter().filter_map(service).collect(),
            env,
            outputs: variables(&job.outputs),
            steps: job.steps.iter().map(step).collect(),
        }
    }
}

fn text(template: &Template) -> String {
    template.source().to_owned()
}

fn setting<T: ToString>(setting: &Setting<T>) -> String {
    match setting {
        Setting::Fixed(value) => value.to_string(),
        Setting::Computed(template) => text(template),
    }
}

fn variables(values: &Values) -> Vec<Variable> {
    let variable = |(name, value): &(String, Template)| Variable {
        name: name.clone(),
        value: text(value),
    };
    values.iter().map(variable).collect()
}

impl Service {
    fn new(name: &str, image: &str, service: &container::Service) -> Self {
        let port = |port: &container::Port| Port {
            published: port.published,
            inside: port.inside,
            udp: port.udp,
        };
        Self {
            name: name.to_owned(),
            image: image.to_owned(),
            env: variables(&service.env),
            ports: service.ports.iter().map(port).collect(),
            health: service.health.as_ref().map(Into::into),
        }
    }
}

impl From<&container::Health> for Health {
    fn from(health: &container::Health) -> Self {
        let ms = |time: Duration| u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
        Self {
            command: health.command.clone(),
            interval_ms: health.interval.map(ms),
            timeout_ms: health.timeout.map(ms),
            start_period_ms: health.start_period.map(ms),
            retries: health.retries,
        }
    }
}

impl From<step::Shell> for Shell {
    fn from(shell: step::Shell) -> Self {
        match shell {
            step::Shell::Bash => Self::Bash,
            step::Shell::Sh => Self::Sh,
        }
    }
}

impl From<&step::Step> for Step {
    fn from(step: &step::Step) -> Self {
        Self {
            id: step.id.clone(),
            name: step.name.as_ref().map(text),
            condition: step.condition.as_ref().map(|c| c.source.clone()),
            env: variables(&step.env),
            continue_on_error: step.continue_on_error.as_ref().map(setting),
            timeout_minutes: step.timeout_minutes.as_ref().map(setting),
            action: match &step.action {
                step::Action::Run {
                    script,
                    shell,
                    working_directory,
                } => Action::Run {
                    script: script.clone(),
                    shell: shell.map(Into::into),
                    working_directory: working_directory.as_ref().map(text),
                },
                step::Action::Use { action, with } => Action::Use {
                    action: action.into(),
                    with: variables(with),
                },
            },
        }
    }
}

impl From<&step::Source> for Source {
    fn from(source: &step::Source) -> Self {
        match source {
            step::Source::BuiltIn(name) => Self::BuiltIn((*name).to_owned()),
            step::Source::Local(path) => Self::Local(path.clone()),
            step::Source::Remote {
                repository,
                path,
                commit,
            } => Self::Remote {
                repository: repository.clone(),
                path: path.clone(),
                commit: commit.clone(),
            },
        }
    }
}
