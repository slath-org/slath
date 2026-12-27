// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Which members of a context the expressions of a job name, such as the
//! secrets it reads.

use std::collections::BTreeSet;

use crate::expr::{Expr, Index};
use crate::job::Job;
use crate::settings::Defaults;
use crate::step::{Action, Step};
use crate::strategy::Data;
use crate::{Condition, Setting, Template, Values, Workflow};

/// The members of one context that expressions name.
#[derive(Debug, Clone)]
pub struct Named {
    context: &'static str,
    names: BTreeSet<String>,
    has_computed: bool,
}

impl Named {
    /// None yet. `context` is in lower case.
    pub fn of(context: &'static str) -> Self {
        Self {
            context,
            names: BTreeSet::new(),
            has_computed: false,
        }
    }

    /// Adds those of an expression.
    pub fn read(&mut self, expr: &Expr) {
        let is_context = |of: &Expr| matches!(of, Expr::Context(name) if name == self.context);
        let (mut uses, mut names) = (0, Vec::new());
        expr.walk(&mut |part| match part {
            Expr::Index(of, Index::At(key)) => {
                if let Expr::Literal(key) = &**key
                    && is_context(of)
                {
                    names.push(key.to_text().to_uppercase());
                }
            }
            part => uses += usize::from(is_context(part)),
        });
        self.has_computed |= uses > names.len();
        self.names.extend(names);
    }

    /// Their names in capital letters. There are none to tell if a name is
    /// computed, as in `secrets[matrix.key]`: that can be any of them.
    #[must_use]
    pub fn names(&self) -> Option<&BTreeSet<String>> {
        (!self.has_computed).then_some(&self.names)
    }
}

impl Workflow {
    /// What a job names of a context, wherever it stands: in its settings,
    /// in its steps, and in what the workflow says for all jobs.
    pub fn reads(&self, job: &Job, context: &'static str) -> Named {
        let mut named = Named::of(context);
        let visit = &mut |expr: &Expr| named.read(expr);
        values(&self.env, visit);
        defaults(&self.defaults, visit);
        job.expressions(visit);
        named
    }
}

impl Job {
    fn expressions(&self, visit: &mut impl FnMut(&Expr)) {
        self.name.iter().for_each(|name| text(name, visit));
        self.runs_on.iter().for_each(|label| text(label, visit));
        condition(self.condition.as_ref(), visit);
        let strategy = &self.strategy;
        strategy.matrix.iter().for_each(|m| data(m, visit));
        setting(Some(&strategy.fail_fast), visit);
        setting(strategy.max_parallel.as_ref(), visit);
        if let Some(container) = &self.container {
            text(&container.image, visit);
            values(&container.env, visit);
        }
        for (_, service) in &self.services {
            text(&service.image, visit);
            values(&service.env, visit);
        }
        values(&self.env, visit);
        defaults(&self.defaults, visit);
        if let Some(concurrency) = &self.concurrency {
            text(&concurrency.group, visit);
            setting(Some(&concurrency.cancel_in_progress), visit);
        }
        values(&self.outputs, visit);
        setting(self.timeout_minutes.as_ref(), visit);
        setting(self.continue_on_error.as_ref(), visit);
        self.steps.iter().for_each(|step| step.expressions(visit));
    }
}

impl Step {
    fn expressions(&self, visit: &mut impl FnMut(&Expr)) {
        self.name.iter().for_each(|name| text(name, visit));
        condition(self.condition.as_ref(), visit);
        values(&self.env, visit);
        setting(self.continue_on_error.as_ref(), visit);
        setting(self.timeout_minutes.as_ref(), visit);
        match &self.action {
            Action::Run {
                working_directory, ..
            } => working_directory.iter().for_each(|d| text(d, visit)),
            Action::Use { with, .. } => values(with, visit),
        }
    }
}

fn text(template: &Template, visit: &mut impl FnMut(&Expr)) {
    template.expressions().for_each(visit);
}

fn values(values: &Values, visit: &mut impl FnMut(&Expr)) {
    values.iter().for_each(|(_, value)| text(value, visit));
}

fn defaults(defaults: &Defaults, visit: &mut impl FnMut(&Expr)) {
    let directory = defaults.working_directory.iter();
    directory.for_each(|directory| text(directory, visit));
}

fn condition(condition: Option<&Condition>, visit: &mut impl FnMut(&Expr)) {
    condition
        .iter()
        .for_each(|condition| visit(&condition.expr));
}

fn setting<T>(setting: Option<&Setting<T>>, visit: &mut impl FnMut(&Expr)) {
    if let Some(Setting::Computed(template)) = setting {
        text(template, visit);
    }
}

fn data(value: &Data, visit: &mut impl FnMut(&Expr)) {
    match value {
        Data::Value(_) => {}
        Data::Text(template) => text(template, visit),
        Data::List(items) => items.iter().for_each(|item| data(item, visit)),
        Data::Map(entries) => entries.iter().for_each(|(_, item)| data(item, visit)),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use crate::{Options, parse};

    fn read(jobs: &str, context: &'static str) -> Option<Vec<String>> {
        let text = format!("on: push\nenv: {{ALL: '${{{{ {context}.ALL }}}}'}}\njobs:\n{jobs}");
        let parsed = parse(&text, &Options::default());
        let workflow = parsed
            .workflow
            .unwrap_or_else(|| panic!("{:?}", parsed.problems));
        let named = workflow.reads(&workflow.jobs[0], context);
        Some(named.names()?.iter().cloned().collect())
    }

    #[test]
    fn conf_ci_20_variables_are_found_wherever_they_stand() {
        let job = "  a:
    name: 'x ${{ vars.NAME }}'
    runs-on: '${{ vars.runner }}'
    if: vars.CONDITION == 'yes'
    strategy:
      fail-fast: ${{ vars.FAST == 'yes' }}
      matrix: {v: ['${{ vars.MATRIX }}', 1], include: '${{ fromJSON(vars.INCLUDE) }}'}
    container: {image: 'a:${{ vars.IMAGE }}', env: {A: '${{ vars.CONTAINER }}'}}
    services: {db: {image: 'b:${{ vars.SERVICE }}'}}
    env: {A: '${{ vars.ENV }}'}
    concurrency: 'g-${{ vars.GROUP }}'
    outputs: {o: '${{ vars.OUTPUT }}'}
    timeout-minutes: ${{ fromJSON(vars.TIMEOUT) }}
    steps:
      - {run: x, if: '!vars.STEP', working-directory: '${{ vars.DIRECTORY }}'}
      - uses: actions/checkout@v6
        with: {ref: \"${{ vars['with'] || 'vars.TEXT' }}\"}
  other: {runs-on: x, steps: [{run: x, env: {A: '${{ vars.OTHER }}'}}]}
";
        let names = "ALL CONDITION CONTAINER DIRECTORY ENV FAST GROUP IMAGE INCLUDE MATRIX NAME \
                     OUTPUT RUNNER SERVICE STEP TIMEOUT WITH";
        assert_eq!(read(job, "vars").unwrap().join(" "), names);
    }

    #[test]
    fn conf_ci_20_a_computed_name_can_be_any() {
        let job = |value: &str| {
            format!("  a: {{runs-on: x, steps: [{{run: x, env: {{A: '${{{{ {value} }}}}'}}}}]}}\n")
        };
        assert_eq!(
            read(&job("secrets.ONE"), "secrets").unwrap(),
            ["ALL", "ONE"]
        );
        for value in ["secrets[github.ref]", "toJSON(secrets)", "secrets.*"] {
            assert_eq!(read(&job(value), "secrets"), None, "{value}");
        }
    }
}
