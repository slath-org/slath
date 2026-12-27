// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! What starts a workflow: its `on`.

use crate::cron::Cron;
use crate::expr::Value;
use crate::pattern::{Filter, Pattern};
use crate::reader::{Fields, Reader};
use crate::schema::{DISPATCH, EVENTS, INPUT, MERGE_GROUP, MERGE_REQUEST, PUSH, SCHEDULE};
use crate::yaml::{Content, Node};

#[derive(Debug, Clone, Default)]
pub struct Triggers {
    pub push: Option<Push>,
    pub merge_request: Option<MergeRequest>,
    pub merge_group: Option<MergeGroup>,
    /// The inputs of a run started by hand.
    pub dispatch: Option<Vec<Input>>,
    pub schedule: Vec<Cron>,
}

/// Without any filter for branches or tags, both start a run; with one for
/// only branches, tags don't, and the other way round.
#[derive(Debug, Clone, Default)]
pub struct Push {
    pub branches: Option<Filter>,
    pub tags: Option<Filter>,
    pub paths: Option<Filter>,
}

#[derive(Debug, Clone)]
pub struct MergeRequest {
    pub activities: Vec<Activity>,
    /// Filters the branch it goes into.
    pub branches: Option<Filter>,
    pub paths: Option<Filter>,
}

/// A change in the merge queue is to be tested as the commit that lands.
#[derive(Debug, Clone, Default)]
pub struct MergeGroup {
    /// Filters the branch it goes into.
    pub branches: Option<Filter>,
}

/// What happened to a merge request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Opened,
    Synchronize,
    Reopened,
    ReadyForReview,
    Closed,
}

impl Activity {
    const ALL: [Self; 5] = [
        Self::Opened,
        Self::Synchronize,
        Self::Reopened,
        Self::ReadyForReview,
        Self::Closed,
    ];
    const DEFAULT: [Self; 3] = [Self::Opened, Self::Synchronize, Self::Reopened];

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Opened => "opened",
            Self::Synchronize => "synchronize",
            Self::Reopened => "reopened",
            Self::ReadyForReview => "ready_for_review",
            Self::Closed => "closed",
        }
    }
}

/// The most times in `on.schedule`.
const MAX_SCHEDULES: usize = 20;

/// A value to give when starting a run by hand.
#[derive(Debug, Clone)]
pub struct Input {
    pub name: String,
    pub kind: InputKind,
    pub description: Option<String>,
    pub required: bool,
    pub default: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputKind {
    Text,
    Boolean,
    Number,
    Choice(Vec<String>),
}

impl InputKind {
    /// The typed value of what was given, or why it doesn't fit.
    pub fn read(&self, given: &str) -> Result<Value, String> {
        match self {
            Self::Text => Ok(given.into()),
            Self::Boolean => match given {
                "true" => Ok(true.into()),
                "false" => Ok(false.into()),
                _ => Err("must be `true` or `false`".into()),
            },
            Self::Number => {
                let number = crate::expr::text_to_number(given);
                if given.trim().is_empty() || !number.is_finite() {
                    return Err("must be a number".into());
                }
                Ok(number.into())
            }
            Self::Choice(options) if options.iter().any(|o| o == given) => Ok(given.into()),
            Self::Choice(options) => Err(format!("must be one of: {}", options.join(", "))),
        }
    }
}

impl Triggers {
    pub(crate) fn read(node: &Node, reader: &mut Reader) -> Self {
        let mut triggers = Self::default();
        let Content::Map(entries) = &node.content else {
            for event in reader.one_or_more(node) {
                if let Some(name) = reader.text(event, "an event")
                    && reader.check_key(event.at, name, &EVENTS)
                {
                    triggers.add(name, event, None, reader);
                }
            }
            return triggers;
        };
        for (key, node) in entries {
            if reader.check_key(key.at, &key.name, &EVENTS) {
                let settings = Some(node).filter(|n| !n.is_null());
                triggers.add(&key.name, node, settings, reader);
            }
        }
        triggers
    }

    fn add(&mut self, event: &str, node: &Node, settings: Option<&Node>, reader: &mut Reader) {
        match event {
            "push" => {
                let fields = settings.map(|node| reader.fields(node, &PUSH));
                let mut filter = |names| fields.and_then(|f| read_filter(f, names, reader));
                self.push = Some(Push {
                    branches: filter(["branches", "branches-ignore"]),
                    tags: filter(["tags", "tags-ignore"]),
                    paths: filter(["paths", "paths-ignore"]),
                });
            }
            "pull_request" | "merge_request" => {
                if self.merge_request.is_some() {
                    let message = "`pull_request` and `merge_request` are the same; keep one";
                    reader.error(node.at, message);
                }
                self.merge_request = Some(MergeRequest::read(settings, reader));
            }
            "merge_group" => {
                let fields = settings.map(|node| reader.fields(node, &MERGE_GROUP));
                let types = fields.and_then(|f| f.get("types"));
                for node in types
                    .map(|node| reader.one_or_more(node))
                    .unwrap_or_default()
                {
                    let name = reader.text(node, "a type");
                    if let Some(name) = name.filter(|name| *name != "checks_requested") {
                        let message =
                            format!("`{name}` isn't supported; `types` knows checks_requested");
                        reader.error(node.at, message);
                    }
                }
                let names = ["branches", "branches-ignore"];
                self.merge_group = Some(MergeGroup {
                    branches: fields.and_then(|f| read_filter(f, names, reader)),
                });
            }
            "workflow_dispatch" => {
                let inputs = settings
                    .map(|node| reader.fields(node, &DISPATCH))
                    .and_then(|fields| fields.get("inputs"));
                self.dispatch = Some(match inputs {
                    Some(node) => reader
                        .named_entries(node, "`inputs`")
                        .iter()
                        .filter_map(|(key, node)| {
                            check_input_name(key, reader);
                            Input::read(&key.name, node, reader)
                        })
                        .collect(),
                    None => Vec::new(),
                });
            }
            _ => {
                let Some(node) = settings else {
                    let message = "`schedule` needs a list of times: `- cron: '30 4 * * *'`";
                    return reader.error(node.at, message);
                };
                for time in reader.list(node, "`schedule`") {
                    let fields = reader.fields(time, &SCHEDULE);
                    let Some(cron) = fields.get("cron") else {
                        reader.error(time.at, "a schedule needs `cron`");
                        continue;
                    };
                    let Some(text) = reader.text(cron, "`cron`") else {
                        continue;
                    };
                    match Cron::parse(text) {
                        Ok(parsed) if self.schedule.contains(&parsed) => {}
                        Ok(parsed) => self.schedule.push(parsed),
                        Err(problem) => reader.error(cron.at, problem),
                    }
                }
                if self.schedule.len() > MAX_SCHEDULES {
                    let message =
                        format!("a workflow can't have more than {MAX_SCHEDULES} schedules");
                    reader.error(node.at, message);
                }
            }
        }
    }
}

impl MergeRequest {
    fn read(settings: Option<&Node>, reader: &mut Reader) -> Self {
        let fields = settings.map(|node| reader.fields(node, &MERGE_REQUEST));
        let activities = match fields.and_then(|f| f.get("types")) {
            None => Activity::DEFAULT.to_vec(),
            Some(node) => reader
                .one_or_more(node)
                .iter()
                .filter_map(|node| {
                    let name = reader.text(node, "a type")?;
                    let found = Activity::named(name);
                    if found.is_none() {
                        let known = Activity::ALL.map(Activity::name).join(", ");
                        let message = format!("`{name}` isn't supported; `types` knows {known}");
                        reader.error(node.at, message);
                    }
                    found
                })
                .collect(),
        };
        let mut filter = |names| fields.and_then(|f| read_filter(f, names, reader));
        Self {
            activities,
            branches: filter(["branches", "branches-ignore"]),
            paths: filter(["paths", "paths-ignore"]),
        }
    }
}

/// Reads `branches` or `branches-ignore`, and the like.
fn read_filter(fields: Fields, [only, except]: [&str; 2], reader: &mut Reader) -> Option<Filter> {
    let (node, is_only) = match (fields.get(only), fields.get(except)) {
        (Some(_), Some(node)) => {
            let message = format!(
                "`{only}` and `{except}` can't be combined; \
                 use `{only}` with `!` before what to leave out"
            );
            reader.error(node.at, message);
            return None;
        }
        (Some(node), None) => (node, true),
        (None, Some(node)) => (node, false),
        (None, None) => return None,
    };
    let mut patterns = Vec::new();
    let nodes = reader.one_or_more(node);
    for node in nodes {
        let Some(text) = reader.text(node, "a pattern") else {
            continue;
        };
        let (negated, pattern) = match text.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        if negated && !is_only {
            let message = format!("`!` works only in `{only}`");
            reader.error(node.at, message);
        }
        match Pattern::parse(pattern) {
            Ok(pattern) => patterns.push((negated, pattern)),
            Err(problem) => reader.error(node.at, format!("`{text}`: {problem}")),
        }
    }
    if !is_only {
        let patterns = patterns.into_iter().map(|(_, pattern)| pattern);
        return Some(Filter::Except(patterns.collect()));
    }
    // One with a mistake is reported already and may be what's missing.
    if patterns.len() == nodes.len() && patterns.iter().all(|(negated, _)| *negated) {
        let message = format!("`{only}` needs a pattern without `!`, or nothing ever matches");
        reader.error(node.at, message);
    }
    Some(Filter::Only(patterns))
}

fn check_input_name(key: &crate::yaml::Key, reader: &mut Reader) {
    if !is_name(&key.name) {
        let message = format!(
            "`{}` can't be an input's name: use letters, digits, `-`, and `_`, \
             starting with a letter or `_`",
            key.name
        );
        reader.error(key.at, message);
    }
}

/// Whether expressions can use it after a dot.
pub(crate) fn is_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

impl Input {
    fn read(name: &str, node: &Node, reader: &mut Reader) -> Option<Self> {
        let mut input = Self {
            name: name.to_owned(),
            kind: InputKind::Text,
            description: None,
            required: false,
            default: None,
        };
        if node.is_null() {
            return Some(input);
        }
        let fields = reader.fields(node, &INPUT);
        input.kind = read_kind(fields, reader)?;
        input.description = fields
            .get("description")
            .and_then(|node| reader.text(node, "`description`"))
            .map(str::to_owned);
        if let Some(node) = fields.get("required") {
            input.required = reader.boolean(node, "`required`")?;
        }
        if let Some(node) = fields.get("default") {
            let text = reader.text(node, "`default`")?;
            match input.kind.read(text) {
                Ok(value) => input.default = Some(value),
                Err(problem) => reader.error(node.at, format!("`default` {problem}")),
            }
        }
        Some(input)
    }
}

fn read_kind(fields: Fields, reader: &mut Reader) -> Option<InputKind> {
    let options = fields.get("options");
    let kind = match fields.get("type") {
        None => InputKind::Text,
        Some(node) => match reader.text(node, "`type`")? {
            "string" => InputKind::Text,
            "boolean" => InputKind::Boolean,
            "number" => InputKind::Number,
            "choice" => {
                let mut choices = Vec::new();
                if let Some(options) = options {
                    for option in reader.list(options, "`options`") {
                        choices.extend(reader.text(option, "an option").map(str::to_owned));
                    }
                }
                if choices.is_empty() {
                    reader.error(node.at, "a `choice` needs `options`");
                }
                return Some(InputKind::Choice(choices));
            }
            "environment" => {
                reader.error(node.at, "environments aren't supported; use a `choice`");
                return None;
            }
            other => {
                let message = format!(
                    "`{other}` isn't a type; use `string`, `boolean`, `number`, or `choice`"
                );
                reader.error(node.at, message);
                return None;
            }
        },
    };
    if let Some(options) = options {
        reader.error(options.at, "`options` works only with `type: choice`");
    }
    Some(kind)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn read(text: &str) -> (Triggers, Vec<String>) {
        let mut reader = Reader::default();
        let triggers = Triggers::read(&crate::yaml::read(text).unwrap(), &mut reader);
        let problems = reader.problems.into_list();
        let problems = problems.iter().map(ToString::to_string).collect();
        (triggers, problems)
    }

    fn good(text: &str) -> Triggers {
        let (triggers, problems) = read(text);
        assert_eq!(problems, [""; 0], "{text}");
        triggers
    }

    #[test]
    fn events_may_be_a_name_a_list_or_a_mapping() {
        assert!(good("push").push.is_some());
        let both = good("[push, pull_request]");
        assert!(both.push.is_some());
        let merge_request = both.merge_request.unwrap();
        assert_eq!(merge_request.activities, Activity::DEFAULT);
        let all = good("{push: , merge_request: {types: closed}, workflow_dispatch: }");
        assert!(all.push.unwrap().branches.is_none());
        assert_eq!(all.merge_request.unwrap().activities, [Activity::Closed]);
        assert!(all.dispatch.unwrap().is_empty());
        assert!(all.schedule.is_empty());
    }

    #[test]
    fn filters_pick_branches_tags_and_paths() {
        let push = good("push:\n  branches: [main, 'v*', '!v1']\n  paths-ignore: docs/**").push;
        let push = push.unwrap();
        let branches = push.branches.unwrap();
        assert!(branches.allows("v2") && !branches.allows("v1"));
        assert!(push.tags.is_none());
        assert!(!push.paths.unwrap().allows("docs/a.md"));
    }

    #[test]
    fn inputs_have_types_and_fitting_defaults() {
        let inputs = "workflow_dispatch:\n  inputs:\n    a:\n    b: {type: boolean, default: true}
    c: {type: choice, options: [x, 1.10], default: 1.10, required: true}
    d: {type: number, default: '0x10', description: How many}";
        let inputs = good(inputs).dispatch.unwrap();
        let defaults: Vec<_> = inputs
            .iter()
            .map(|i| i.default.as_ref().map(|v| v.to_json()))
            .collect();
        let expected = [None, Some("true"), Some("\"1.10\""), Some("16")];
        assert_eq!(defaults, expected.map(|d| d.map(str::to_owned)));
        assert!(inputs[2].required);
        assert_eq!(inputs[3].description.as_deref(), Some("How many"));
        assert!(inputs[3].kind.read(" ").is_err());
        assert!(inputs[1].kind.read("yes").is_err());
        assert!(inputs[2].kind.read("1.1").is_err());
    }

    #[test]
    fn conf_ci_07_dangerous_events_are_refused_with_the_reason() {
        for event in ["pull_request_target", "workflow_run"] {
            for text in [event.to_owned(), format!("{{{event}: {{types: [x]}}}}")] {
                let problems = read(&text).1;
                assert_eq!(problems.len(), 1);
                assert!(problems[0].contains("isn't supported in `on`"));
                assert!(problems[0].contains("secrets"), "{problems:?}");
            }
        }
    }

    #[test]
    fn conf_ci_05_triggers_every_mistake_is_reported_where_it_is() {
        for (text, problem) in [
            (
                "release",
                "1:1: error: `on` doesn't know `release`; it knows `push`, ",
            ),
            (
                "[Push]",
                "1:2: error: `on` doesn't know `Push`; did you mean `push`?",
            ),
            (
                "push:\n  branch: main",
                "2:3: error: `on.push` doesn't know `branch`; did you mean `branches`?",
            ),
            (
                "push:\n  branchs: main",
                "2:3: error: `on.push` doesn't know `branchs`; did you mean `branches`?",
            ),
            (
                "push: {tags: a, tags-ignore: b}",
                "1:30: error: `tags` and `tags-ignore` can't be combined",
            ),
            (
                "push: {branches: ['!a']}",
                "1:18: error: `branches` needs a pattern without `!`",
            ),
            (
                "push: {branches: []}",
                "1:18: error: `branches` needs a pattern",
            ),
            (
                "push: {paths-ignore: ['!a']}",
                "1:23: error: `!` works only in `paths`",
            ),
            (
                "push: {branches: ['a${{ 1 }}']}",
                "1:21: error: a pattern can't contain expressions",
            ),
            ("push: main", "1:7: error: `on.push` must be a mapping"),
            (
                "pull_request: {types: [labeled]}",
                "1:24: error: `labeled` isn't supported",
            ),
            (
                "[pull_request, merge_request]",
                "1:16: error: `pull_request` and `merge_request` are the same",
            ),
            ("schedule", "1:1: error: `schedule` needs a list of times"),
            (
                "schedule: [{cron: '* * * * *'}]",
                "1:19: error: a schedule can't run more often",
            ),
            (
                &format!(
                    "schedule: [{}]",
                    (0..21)
                        .map(|m| format!("{{cron: '{m} 0 * * *'}}, "))
                        .collect::<String>()
                ),
                "1:11: error: a workflow can't have more than 20 schedules",
            ),
            (
                "schedule: [{cron: '0 0 * * *', timezone: UTC}]",
                "1:32: error: `timezone` isn't supported",
            ),
            (
                "workflow_dispatch: {inputs: {a: {type: environment}}}",
                "1:40: error: environments",
            ),
            (
                "workflow_dispatch: {inputs: {a: {type: choice}}}",
                "1:40: error: a `choice` needs",
            ),
            (
                "workflow_dispatch: {inputs: {a: {options: [b]}}}",
                "1:43: error: `options` works only",
            ),
            (
                "workflow_dispatch: {inputs: {a: {type: number, default: x}}}",
                "1:57: error: `default` must be a number",
            ),
            (
                "workflow_dispatch: {inputs: {a: {required: 'yes'}}}",
                "1:44: error: `required` must be",
            ),
            (
                "workflow_dispatch: {inputs: {a b: }}",
                "1:30: error: `a b` can't be an input's name",
            ),
        ] {
            let problems = read(text).1;
            assert!(problems[0].starts_with(problem), "{text}: {problems:?}");
            assert_eq!(problems.len(), 1, "{text}: {problems:?}");
        }
    }
}
