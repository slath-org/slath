// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The steps of a job.

use crate::reader::{Fields, Reader, Values};
use crate::schema::STEP;
use crate::trigger::is_name;
use crate::yaml::Node;
use crate::{Condition, Position, Setting, Template, scopes};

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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    Bash,
    Sh,
}

impl Step {
    pub(crate) fn read_all(node: Option<&Node>, job: Position, reader: &mut Reader) -> Vec<Self> {
        let nodes = node.map_or(&[][..], |node| reader.list(node, "`steps`"));
        if nodes.is_empty() {
            reader.error(job, "a job needs `steps`");
        }
        let mut steps: Vec<Self> = Vec::new();
        for node in nodes {
            let step = Self::read(node, reader);
            if let Some(id) = step.as_ref().and_then(|step| step.id.as_deref()) {
                let mut ids = steps.iter().filter_map(|step| step.id.as_deref());
                if ids.any(|other| other.eq_ignore_ascii_case(id)) {
                    let message = format!("another step of this job has the `id` `{id}`");
                    reader.error(node.at, message);
                }
            }
            steps.extend(step);
        }
        steps
    }

    fn read(node: &Node, reader: &mut Reader) -> Option<Self> {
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
                .and_then(|n| reader.template(n, "`name`", scopes::STEP)),
            condition: fields
                .get("if")
                .and_then(|n| reader.condition(n, scopes::STEP_IF)),
            env: fields
                .get("env")
                .map_or_else(Vec::new, |n| reader.values(n, "`env`", scopes::STEP)),
            continue_on_error: fields
                .get("continue-on-error")
                .and_then(|n| reader.boolean_setting(n, "`continue-on-error`", scopes::STEP)),
            timeout_minutes: fields
                .get("timeout-minutes")
                .and_then(|n| reader.count_setting(n, "`timeout-minutes`", scopes::STEP)),
            action: Action::read(node.at, fields, reader)?,
        };
        Some(step)
    }
}

impl Action {
    fn read(at: Position, fields: Fields, reader: &mut Reader) -> Option<Self> {
        let Some(script) = fields.get("run") else {
            reader.error(at, "a step needs `run`");
            return None;
        };
        Some(Self::Run {
            script: read_script(script, "`run`", reader)?,
            shell: fields.get("shell").and_then(|n| Shell::read(n, reader)),
            working_directory: fields
                .get("working-directory")
                .and_then(|n| reader.template(n, "`working-directory`", scopes::STEP)),
        })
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
        reader.error(scalar.position(offset), message);
    }
    Some(scalar.text.clone())
}

impl Shell {
    pub(crate) fn read(node: &Node, reader: &mut Reader) -> Option<Self> {
        match reader.text(node, "`shell`")? {
            "bash" => Some(Self::Bash),
            "sh" => Some(Self::Sh),
            other => {
                let message = format!(
                    "`{other}` isn't supported; use `bash` or `sh`, \
                     and start other interpreters in the script"
                );
                reader.error(node.at, message);
                None
            }
        }
    }
}
