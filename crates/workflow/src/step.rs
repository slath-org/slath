// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The steps of a job.

use std::collections::HashSet;

use crate::reader::{Fields, Reader, Values};
use crate::schema::{ACTIONS, STEP};
use crate::scopes::Steps;
use crate::trigger::is_name;
use crate::yaml::Node;
use crate::{Condition, Position, Problem, Setting, Template};

#[derive(Debug, Clone)]
pub struct Step {
    pub at: Position,
    pub id: Option<String>,
    pub name: Option<Template>,
    pub condition: Option<Condition>,
    pub env: Values,
    pub continue_on_error: Option<Setting<bool>>,
    pub timeout_minutes: Option<Setting<u32>>,
    pub action: Action,
}

/// What a step does.
#[derive(Debug, Clone)]
pub enum Action {
    Run {
        script: String,
        shell: Option<Shell>,
        working_directory: Option<Template>,
    },
    Use {
        action: Source,
        with: Values,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    Bash,
    Sh,
}

/// Where an action comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The runner brings it along; one of the names in [`ACTIONS`].
    BuiltIn(&'static str),
    /// A directory of the workspace, without the `./`.
    Local(String),
    /// A repository at exactly this commit, and a directory in it.
    Remote {
        repository: String,
        path: String,
        commit: String,
    },
}

impl Step {
    /// `of` is what the steps belong to, and where that is.
    pub(crate) fn read_all(
        node: Option<&Node>,
        (of, at): (&str, Position),
        scopes: Steps,
        reader: &mut Reader,
    ) -> Vec<Self> {
        let nodes = node.map_or(&[][..], |node| reader.list(node, "`steps`"));
        if nodes.is_empty() {
            reader.error(at, format!("{of} needs `steps`"));
        }
        let mut steps: Vec<Self> = Vec::new();
        let mut ids = HashSet::new();
        for node in nodes {
            let step = Self::read(node, scopes, reader);
            if let Some(id) = step.as_ref().and_then(|step| step.id.as_deref())
                && !ids.insert(id.to_lowercase())
            {
                let message = format!("another step here has the `id` `{id}`");
                reader.error(node.at, message);
            }
            steps.extend(step);
        }
        steps
    }

    fn read(node: &Node, scopes: Steps, reader: &mut Reader) -> Option<Self> {
        let fields = reader.fields(node, &STEP);
        let id = fields.get("id").and_then(|node| {
            let id = reader.text(node, "`id`")?;
            if !is_name(id) {
                let message = format!(
                    "`{id}` can't be an `id`: use letters, digits, `-`, and `_`, \
                     starting with a letter or `_`"
                );
                reader.error(node.at, message);
            }
            Some(id.to_owned())
        });
        let step = Self {
            at: node.at,
            id,
            name: fields
                .get("name")
                .and_then(|n| reader.template(n, "`name`", scopes.setting)),
            condition: fields
                .get("if")
                .and_then(|n| reader.condition(n, scopes.condition)),
            env: fields
                .get("env")
                .map_or_else(Vec::new, |n| reader.values(n, "`env`", scopes.setting)),
            continue_on_error: fields
                .get("continue-on-error")
                .and_then(|n| reader.boolean_setting(n, "`continue-on-error`", scopes.setting)),
            timeout_minutes: fields
                .get("timeout-minutes")
                .and_then(|n| reader.count_setting(n, "`timeout-minutes`", scopes.setting)),
            action: Action::read(node.at, fields, scopes, reader)?,
        };
        Some(step)
    }
}

impl Action {
    fn read(at: Position, fields: Fields, scopes: Steps, reader: &mut Reader) -> Option<Self> {
        match (fields.get("run"), fields.get("uses")) {
            (Some(script), None) => {
                refuse(fields, &["with"], "`uses`", reader);
                Some(Self::Run {
                    script: read_script(script, "`run`", reader)?,
                    shell: fields.get("shell").and_then(|n| Shell::read(n, reader)),
                    working_directory: fields
                        .get("working-directory")
                        .and_then(|n| reader.template(n, "`working-directory`", scopes.setting)),
                })
            }
            (None, Some(uses)) => {
                refuse(fields, &["shell", "working-directory"], "`run`", reader);
                let action = Source::read(uses, reader)?;
                let with = fields
                    .get("with")
                    .map_or_else(Vec::new, |node| read_inputs(node, &action, scopes, reader));
                Some(Self::Use { action, with })
            }
            (Some(_), Some(uses)) => {
                reader.error(uses.at, "a step has either `run` or `uses`, not both");
                None
            }
            (None, None) => {
                reader.error(at, "a step needs `run` or `uses`");
                None
            }
        }
    }
}

fn refuse(fields: Fields, names: &[&str], with: &str, reader: &mut Reader) {
    for name in names {
        if let Some(node) = fields.get(name) {
            let message = format!("`{name}` works only together with {with}");
            reader.error(node.at, message);
        }
    }
}

/// A script as it is. Expressions in it are errors: their values, such as
/// a branch's name or a title, would run as code.
fn read_script(node: &Node, what: &str, reader: &mut Reader) -> Option<String> {
    let Some(scalar) = node.scalar() else {
        reader.error(node.at, format!("{what} must be text"));
        return None;
    };
    for (offset, _) in scalar.text.match_indices("${{") {
        let offset = scalar.text[..offset].chars().count();
        let message = format!(
            "{what} can't contain `${{{{ }}}}`, since the value would run as code; \
             put it into `env` and use the variable, such as \"$NAME\""
        );
        let problem = Problem::error(scalar.position(offset), message);
        if !reader.problems.push(problem) {
            break;
        }
    }
    Some(scalar.text.clone())
}

impl Shell {
    pub(crate) fn read(node: &Node, reader: &mut Reader) -> Option<Self> {
        let name = reader.text(node, "`shell`")?;
        let shell = Self::named(name);
        if shell.is_none() {
            let message = format!(
                "`{name}` isn't supported; use `bash` or `sh`, \
                 and start other interpreters in the script"
            );
            reader.error(node.at, message);
        }
        shell
    }

    pub(crate) fn named(name: &str) -> Option<Self> {
        match name {
            "bash" => Some(Self::Bash),
            "sh" => Some(Self::Sh),
            _ => None,
        }
    }
}

fn read_inputs(node: &Node, action: &Source, scopes: Steps, reader: &mut Reader) -> Values {
    let scripts: Vec<String> = match action {
        Source::BuiltIn(name) => {
            if let Some(place) = ACTIONS.iter().find(|place| place.name == *name) {
                reader.fields(node, place);
            }
            Vec::new()
        }
        Source::Local(_) => Vec::new(),
        Source::Remote {
            repository, path, ..
        } => {
            let name = format!("{repository}/{path}");
            let name = name.trim_end_matches('/');
            let inputs = reader.options.script_inputs.iter();
            inputs
                .filter(|(action, _)| action.eq_ignore_ascii_case(name))
                .map(|(_, input)| input.clone())
                .collect()
        }
    };
    if !scripts.is_empty() {
        for (key, node) in reader.entries(node, "`with`") {
            if scripts.iter().any(|s| s.eq_ignore_ascii_case(&key.name)) {
                read_script(node, &format!("`{}`", key.name), reader);
            }
        }
    }
    reader.values(node, "`with`", scopes.setting)
}

impl Source {
    fn read(node: &Node, reader: &mut Reader) -> Option<Self> {
        let text = reader.text(node, "`uses`")?;
        match Self::parse(text) {
            Ok(source) => Some(source),
            Err(problem) => {
                reader.error(node.at, format!("`{text}`: {problem}"));
                None
            }
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        if let Some(path) = text.strip_prefix("./") {
            let path = path.trim_end_matches('/');
            if !is_inside(path) {
                return Err("the path has to stay inside the repository".into());
            }
            return Ok(Self::Local(path.to_owned()));
        }
        if text.starts_with("docker://") {
            return Err(
                "images as actions aren't supported; set `container` for the job, \
                 or run the program in a script"
                    .into(),
            );
        }
        let (name, version) = match text.split_once('@') {
            Some((name, version)) => (name, Some(version)),
            None => (text, None),
        };
        // The runner's own actions come with the runner, whatever version
        // a workflow names.
        if let Some(place) = ACTIONS.iter().find(|a| a.name.eq_ignore_ascii_case(name)) {
            return Ok(Self::BuiltIn(place.name));
        }
        let mut parts = name.splitn(3, '/');
        let (Some(owner), Some(repository)) = (parts.next(), parts.next()) else {
            return Err("use `./path`, or `owner/repository@commit`".into());
        };
        let path = parts.next().unwrap_or_default().trim_end_matches('/');
        if [owner, repository].iter().any(|p| p.is_empty()) || !is_inside(path) {
            return Err("use `./path`, or `owner/repository@commit`".into());
        }
        match version {
            Some(commit) if is_commit(commit) => Ok(Self::Remote {
                repository: format!("{owner}/{repository}"),
                path: path.to_owned(),
                commit: commit.to_owned(),
            }),
            _ => Err(
                "name the full commit ID after `@`, since a tag or branch can be moved; \
                 `slath ci pin` looks it up"
                    .into(),
            ),
        }
    }
}

/// A path without a way out; the empty path is the top directory.
fn is_inside(path: &str) -> bool {
    path.is_empty()
        || path
            .split('/')
            .all(|part| !matches!(part, "" | "." | "..") && !part.contains(['\\', '\0']))
}

/// A full SHA-1 or SHA-256 commit ID.
pub(crate) fn is_commit(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
