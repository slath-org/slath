// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! What a job knows while its steps run: what expressions see, which steps
//! run, and how the job ends.

use std::collections::BTreeMap;
use std::time::Duration;

use slath_runner_protocol::report::{JobResult, Outcome};
use slath_runner_protocol::{Action, Source, Step, Task, Variable};
use slath_workflow::expr::{Env, Function, Object, Value};
use slath_workflow::scopes::{JOB_ENV, STEP, STEP_IF};
use slath_workflow::{Condition, Template};

/// Names and values, in order. Of two with the same name, the later counts.
pub type Pairs = Vec<(String, String)>;

/// Computes `hashFiles` in the job's workspace.
pub trait Files {
    fn hash(&self, patterns: &[String]) -> Result<String, String>;
}

/// What a step runs with, after its expressions have been computed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    /// Every variable that the workflow and the steps before have set.
    pub env: Pairs,
    /// The inputs of an action.
    pub with: Pairs,
    pub working_directory: Option<String>,
    pub timeout: Option<Duration>,
    pub ignores_failure: bool,
}

/// What a step has left for the ones after it.
#[derive(Debug, Clone, Default)]
pub struct Left {
    pub outputs: Pairs,
    pub env: Pairs,
    /// The one to look in first comes first.
    pub paths: Vec<String>,
}

pub struct JobState<F> {
    files: F,
    contexts: BTreeMap<String, Value>,
    env: Pairs,
    paths: Vec<String>,
    steps: Object,
    services: Object,
    has_failed: bool,
    is_cancelled: bool,
}

impl<F: Files> JobState<F> {
    /// `runner` is the context of that name, and `workspace` the directory
    /// that steps start in. An error says which variable of the job can't be
    /// computed.
    pub fn new(task: &Task, runner: Object, workspace: &str, files: F) -> Result<Self, String> {
        let mut contexts = task.contexts.clone();
        let secrets = task.secrets.iter();
        let secrets = secrets.map(|(name, value)| (name.as_str(), value.expose().into()));
        let mut secrets: Object = secrets.collect();
        // Workflows for GitHub find the job's token under this name.
        secrets.set("GITHUB_TOKEN", task.token.expose().into());
        contexts.insert("secrets".to_owned(), secrets.into());
        contexts.insert("runner".to_owned(), runner.into());
        for name in ["github", "slath"] {
            if let Some(Value::Object(known)) = contexts.get(name) {
                let mut known = Object::clone(known);
                known.set("token", task.token.expose().into());
                known.set("workspace", workspace.into());
                contexts.insert(name.to_owned(), known.into());
            }
        }
        let mut state = Self {
            files,
            contexts,
            env: Vec::new(),
            paths: Vec::new(),
            steps: Object::default(),
            services: Object::default(),
            has_failed: false,
            is_cancelled: false,
        };
        state.env = state.compute(&task.job.env, JOB_ENV, &[], "env")?;
        Ok(state)
    }

    /// Tells expressions where a service is: the port in its container, and
    /// the one at `localhost`.
    pub fn add_service(&mut self, name: &str, ports: &[(u16, u16)]) {
        let ports = ports.iter().map(|(inside, at)| (inside.to_string(), at));
        let ports: Object = ports
            .map(|(name, at)| (name, f64::from(*at).into()))
            .collect();
        self.services
            .set(name, Object::from_iter([("ports", ports.into())]).into());
    }

    /// Computes variables of a container, which see what the job's do.
    pub fn container_env(&self, env: &[Variable]) -> Result<Pairs, String> {
        self.compute(env, JOB_ENV, &[], "env")
    }

    /// From now on, only steps that ask for it run.
    pub fn cancel(&mut self) {
        self.is_cancelled = true;
    }

    /// The directories to look for programs in before the usual ones.
    pub fn paths(&self) -> &[String] {
        &self.paths
    }

    /// What a step runs with, or nothing if its `if` doesn't hold.
    pub fn prepare(&self, step: &Step) -> Result<Option<Prepared>, String> {
        // As on GitHub, its `if` sees the step's own variables.
        let own = self.compute(&step.env, STEP, &self.env, "env")?;
        let mut env = self.env.clone();
        env.extend(own);
        if !self.should_run(step, &env)? {
            return Ok(None);
        }
        let text = |field: &str, text: &Option<String>| {
            let text = text.as_deref();
            text.map(|text| self.text(field, text, &env)).transpose()
        };
        let (with, working_directory) = match &step.action {
            Action::Run {
                working_directory, ..
            } => (Vec::new(), text("working-directory", working_directory)?),
            Action::Use { with, .. } => (self.compute(with, STEP, &env, "with")?, None),
        };
        let timeout = text("timeout-minutes", &step.timeout_minutes)?;
        let ignores = text("continue-on-error", &step.continue_on_error)?;
        Ok(Some(Prepared {
            env,
            with,
            working_directory: working_directory.filter(|directory| !directory.is_empty()),
            timeout: timeout.as_deref().map(minutes).transpose()?,
            ignores_failure: match ignores.as_deref() {
                None | Some("" | "false") => false,
                Some("true") => true,
                Some(other) => {
                    return Err(format!(
                        "`continue-on-error` must be true or false, not `{other}`"
                    ));
                }
            },
        }))
    }

    fn should_run(&self, step: &Step, env: &[(String, String)]) -> Result<bool, String> {
        let is_fine = !self.has_failed && !self.is_cancelled;
        let Some(source) = &step.condition else {
            return Ok(is_fine);
        };
        let condition = Condition::parse(source, STEP_IF).map_err(|e| format!("`if`: {e}"))?;
        if !condition.checks_status && !is_fine {
            return Ok(false);
        }
        let value = condition.expr.evaluate(&Seen { state: self, env });
        Ok(value.map_err(|e| format!("`if`: {e}"))?.is_truthy())
    }

    /// What the log and the page call a step.
    pub fn name(&self, step: &Step) -> String {
        if let Some(name) = &step.name {
            // A name that can't be computed is no reason not to run it.
            let computed = self.text("name", name, &self.env);
            return computed.unwrap_or_else(|_| name.clone());
        }
        let what = match &step.action {
            Action::Run { script, .. } => {
                let mut lines = script.lines().map(str::trim);
                lines.find(|line| !line.is_empty()).unwrap_or_default()
            }
            Action::Use { action, .. } => match action {
                Source::BuiltIn(name) | Source::Local(name) => name,
                Source::Remote { repository, .. } => repository,
            },
        };
        format!("Run {what}")
    }

    /// Takes in what a step has done. One that hasn't run is
    /// [`Outcome::Skipped`].
    pub fn finished(&mut self, step: &Step, outcome: Outcome, left: Left) {
        self.has_failed |= outcome == Outcome::Failure;
        self.is_cancelled |= outcome == Outcome::Cancelled;
        for (name, value) in left.env {
            self.env.retain(|(known, _)| *known != name);
            self.env.push((name, value));
        }
        self.paths.splice(0..0, left.paths);
        let Some(id) = &step.id else {
            return;
        };
        let (outcome, conclusion) = match outcome {
            Outcome::Success => ("success", "success"),
            Outcome::Failure => ("failure", "failure"),
            Outcome::IgnoredFailure => ("failure", "success"),
            Outcome::Cancelled => ("cancelled", "cancelled"),
            Outcome::Skipped => ("skipped", "skipped"),
        };
        let mut said = Object::default();
        said.insert("outputs", object(&left.outputs));
        said.insert("outcome", outcome.into());
        said.insert("conclusion", conclusion.into());
        self.steps.set(id, said.into());
    }

    /// The outputs of the job, for the time after its last step.
    pub fn outputs(&self, outputs: &[Variable]) -> Result<Pairs, String> {
        self.compute(outputs, STEP, &self.env, "outputs")
    }

    pub fn result(&self) -> JobResult {
        match (self.is_cancelled, self.has_failed) {
            (true, _) => JobResult::Cancelled,
            (_, true) => JobResult::Failure,
            _ => JobResult::Success,
        }
    }

    fn compute(
        &self,
        variables: &[Variable],
        scope: slath_workflow::expr::Scope<'_>,
        env: &[(String, String)],
        field: &str,
    ) -> Result<Pairs, String> {
        let all = variables.iter().map(|variable| {
            let name = &variable.name;
            let value = self.evaluate(&variable.value, scope, env);
            let value = value.map_err(|e| format!("`{field}.{name}`: {e}"))?;
            Ok((name.clone(), value))
        });
        all.collect()
    }

    fn text(&self, field: &str, text: &str, env: &[(String, String)]) -> Result<String, String> {
        let text = self.evaluate(text, STEP, env);
        text.map_err(|e| format!("`{field}`: {e}"))
    }

    fn evaluate(
        &self,
        text: &str,
        scope: slath_workflow::expr::Scope<'_>,
        env: &[(String, String)],
    ) -> Result<String, slath_workflow::expr::Error> {
        let template = Template::parse(text, scope)?;
        let value = template.evaluate(&Seen { state: self, env })?;
        Ok(value.to_text().to_string())
    }
}

fn minutes(text: &str) -> Result<Duration, String> {
    let minutes = text.trim().parse::<f64>().ok();
    minutes
        .filter(|minutes| *minutes > 0.0)
        .and_then(|minutes| Duration::try_from_secs_f64(minutes * 60.0).ok())
        .ok_or_else(|| format!("`timeout-minutes` must be a number over 0, not `{text}`"))
}

fn object(pairs: &[(String, String)]) -> Value {
    let mut object = Object::default();
    for (name, value) in pairs {
        object.set(name, value.as_str().into());
    }
    object.into()
}

/// What expressions see at one point.
struct Seen<'a, F> {
    state: &'a JobState<F>,
    env: &'a [(String, String)],
}

impl<F: Files> Env for Seen<'_, F> {
    fn context(&self, name: &str) -> Value {
        match name {
            "env" => object(self.env),
            "steps" => self.state.steps.clone().into(),
            "job" => {
                let status = match self.state.result() {
                    JobResult::Success => "success",
                    JobResult::Cancelled => "cancelled",
                    JobResult::Failure | JobResult::Error => "failure",
                };
                let services = self.state.services.clone();
                Object::from_iter([("status", status.into()), ("services", services.into())]).into()
            }
            _ => self
                .state
                .contexts
                .get(name)
                .cloned()
                .unwrap_or(Value::Null),
        }
    }

    fn call(&self, function: Function, arguments: &[Value]) -> Result<Value, String> {
        let result = self.state.result();
        Ok(match function {
            Function::Success => (result == JobResult::Success).into(),
            Function::Failure => (result == JobResult::Failure).into(),
            Function::Cancelled => (result == JobResult::Cancelled).into(),
            Function::Always => true.into(),
            Function::HashFiles => {
                let patterns = arguments.iter().map(|a| a.to_text().to_string());
                self.state.files.hash(&patterns.collect::<Vec<_>>())?.into()
            }
            other => return Err(format!("`{}` can't be used here", other.name())),
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;

    use super::*;

    struct Joined;

    impl Files for Joined {
        fn hash(&self, patterns: &[String]) -> Result<String, String> {
            Ok(patterns.join("+"))
        }
    }

    fn pairs(of: &[(&str, &str)]) -> Pairs {
        let own = |(name, value): &(&str, &str)| ((*name).to_owned(), (*value).to_owned());
        of.iter().map(own).collect()
    }

    fn state(env: &[(&str, &str)]) -> JobState<Joined> {
        let env: Vec<_> = env
            .iter()
            .map(|(name, value)| json!({"name": name, "value": value}))
            .collect();
        let task = json!({
            "id": "1", "trust": "trusted", "token": "the token", "secrets": {"KEY": "it's secret"},
            "contexts": {"github": {"ref_name": "main"}, "matrix": {"os": "a"}},
            "job": {"id": "a", "name": "a", "steps": [], "env": env},
            "limits": {"seconds": 1, "log_bytes": 1, "output_bytes": 1, "report_bytes": 1},
            "script_inputs": [],
        });
        let task: Task = serde_json::from_value(task).unwrap();
        let runner = Object::from_iter([("os", "Linux".into())]);
        JobState::new(&task, runner, "/work", Joined).unwrap()
    }

    fn step(with: serde_json::Value) -> Step {
        let script = json!({"run": {"script": "\n  make all\nmake b", "shell": null, "working_directory": with["dir"]}});
        let mut step = json!({"env": [], "action": script});
        for (name, value) in with.as_object().unwrap() {
            step[name] = value.clone();
        }
        serde_json::from_value(step).unwrap()
    }

    fn runs(state: &JobState<Joined>, condition: &str) -> bool {
        let step = step(json!({"condition": condition}));
        state.prepare(&step).unwrap().is_some()
    }

    fn with_env(value: &str) -> Step {
        step(json!({"env": [{"name": "X", "value": value}]}))
    }

    /// The value of `X` in a step that sets it to this.
    fn seen(state: &JobState<Joined>, value: &str) -> String {
        let prepared = state.prepare(&with_env(value)).unwrap().unwrap();
        prepared.env.last().unwrap().1.clone()
    }

    #[test]
    fn conf_ci_10_steps_see_what_came_before_them() {
        let mut state = state(&[
            ("A", "${{ matrix.os }}"),
            ("B", "${{ secrets.KEY }}"),
            ("A", "2"),
        ]);
        assert_eq!(seen(&state, "${{ env.A }} ${{ env.b }}"), "2 it's secret");
        assert_eq!(
            seen(&state, "${{ secrets.GITHUB_TOKEN == github.token }}"),
            "true"
        );
        assert_eq!(
            seen(&state, "${{ runner.os }} ${{ job.status }}"),
            "Linux success"
        );
        assert_eq!(seen(&state, "${{ hashFiles('a', 'b') }}"), "a+b");
        let first = step(json!({"id": "first"}));
        let left = Left {
            outputs: pairs(&[("o", "1"), ("o", "2")]),
            env: pairs(&[("A", "3"), ("NEW", "4")]),
            paths: vec!["/one".to_owned()],
        };
        state.finished(&first, Outcome::Success, left);
        let left = Left {
            paths: vec!["/two".to_owned()],
            ..Left::default()
        };
        state.finished(&step(json!({})), Outcome::Success, left);
        assert_eq!(state.paths(), ["/two", "/one"]);
        assert_eq!(seen(&state, "${{ env.A }}${{ env.NEW }}"), "34");
        assert_eq!(seen(&state, "${{ steps.first.outputs.o }}"), "2");
        assert_eq!(seen(&state, "${{ steps.other.outputs.o }}"), "");
        let outputs = [Variable {
            name: "all".to_owned(),
            value: "${{ toJSON(steps.first.outcome) }}".to_owned(),
        }];
        assert_eq!(
            state.outputs(&outputs).unwrap(),
            pairs(&[("all", "\"success\"")])
        );
    }

    #[test]
    fn conf_ci_10_a_failure_decides_which_steps_run() {
        let conditions = [
            "true",
            "failure()",
            "cancelled()",
            "always()",
            "!cancelled()",
        ];
        let all = |state: &JobState<Joined>| conditions.map(|condition| runs(state, condition));
        let mut state = state(&[]);
        assert_eq!(all(&state), [true, false, false, true, true]);
        assert!(!runs(&state, "github.ref_name == 'other'"));
        let id = step(json!({"id": "a"}));
        state.finished(&id, Outcome::IgnoredFailure, Left::default());
        assert!(runs(
            &state,
            "steps.a.outcome == 'failure' && steps.a.conclusion == 'success'"
        ));
        assert_eq!(state.result(), JobResult::Success);
        state.finished(&id, Outcome::Failure, Left::default());
        assert_eq!(all(&state), [false, true, false, true, true]);
        assert!(state.prepare(&step(json!({}))).unwrap().is_none());
        assert_eq!(state.result(), JobResult::Failure);
        state.finished(&id, Outcome::Skipped, Left::default());
        assert_eq!(state.result(), JobResult::Failure);
        state.cancel();
        assert_eq!(all(&state), [false, false, true, true, false]);
        assert_eq!(state.result(), JobResult::Cancelled);
    }

    #[test]
    fn conf_ci_10_a_condition_sees_the_variables_of_its_step() {
        let state = state(&[]);
        for (value, expected) in [("${{ secrets.KEY }}", true), ("${{ secrets.NONE }}", false)] {
            let env = json!([{"name": "KEY", "value": value}]);
            let step = step(json!({"env": env, "condition": "env.KEY != ''"}));
            assert_eq!(state.prepare(&step).unwrap().is_some(), expected);
        }
    }

    #[test]
    fn conf_ci_10_settings_of_a_step_are_computed() {
        let state = state(&[("N", "1.5")]);
        let settings = json!({
            "timeout_minutes": "${{ env.N }}", "continue_on_error": "${{ matrix.os == 'a' }}",
            "dir": "sub/${{ matrix.os }}",
        });
        let prepared = state.prepare(&step(settings)).unwrap().unwrap();
        assert_eq!(prepared.timeout, Some(Duration::from_secs(90)));
        assert!(prepared.ignores_failure);
        assert_eq!(prepared.working_directory.unwrap(), "sub/a");
        let action = json!({"use": {
            "action": {"built_in": "actions/checkout"},
            "with": [{"name": "ref", "value": "${{ github.ref_name }}"}],
        }});
        let action = step(json!({"action": action}));
        assert_eq!(
            state.prepare(&action).unwrap().unwrap().with,
            pairs(&[("ref", "main")])
        );
        assert_eq!(state.name(&action), "Run actions/checkout");
        assert_eq!(state.name(&step(json!({}))), "Run make all");
        assert_eq!(
            state.name(&step(json!({"name": "On ${{ matrix.os }}"}))),
            "On a"
        );

        for (setting, value, why) in [
            ("timeout_minutes", "0", "over 0"),
            ("timeout_minutes", "soon", "not `soon`"),
            ("continue_on_error", "maybe", "true or false"),
            ("dir", "${{ fromJSON('x') }}", "`working-directory`"),
            ("condition", "fromJSON('x')", "`if`"),
        ] {
            let error = state.prepare(&step(json!({setting: value}))).unwrap_err();
            assert!(error.contains(why), "{error}");
        }
        let error = state
            .prepare(&with_env("${{ fromJSON('x') }}"))
            .unwrap_err();
        assert!(error.starts_with("`env.X`: "), "{error}");
    }
}
