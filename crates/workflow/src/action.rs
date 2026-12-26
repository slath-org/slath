// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Actions of repositories: their `action.yml`.

use crate::reader::{Reader, Values};
use crate::schema::ACTION_RUNS;
use crate::step::Step;
use crate::yaml::{self, Node};
use crate::{Condition, Options, Problem, Template, scopes};

/// The names of the file; the first that's there counts.
pub const FILES: [&str; 2] = ["action.yml", "action.yaml"];

#[derive(Debug, Clone)]
pub struct Action {
    pub name: Option<String>,
    /// All that it knows, with their values for a step that doesn't set
    /// them.
    pub inputs: Vec<(String, Option<Template>)>,
    /// Only those of an action made of steps have values here. A program
    /// sets its own.
    pub outputs: Values,
    pub runs: Runs,
}

#[derive(Debug, Clone)]
pub enum Runs {
    /// Steps like those of a job.
    Steps(Vec<Step>),
    /// Programs for Node.js, as paths from the directory of the action.
    Node {
        /// The version it's written for, such as 24.
        version: u32,
        main: String,
        /// Runs after the last step of the job.
        post: Option<Post>,
    },
}

#[derive(Debug, Clone)]
pub struct Post {
    pub program: String,
    /// It runs in any case if there's none.
    pub condition: Option<Condition>,
}

/// Reads an `action.yml`. What it says about itself is for its page, so
/// keys that Slath doesn't know there are left out. What it runs is as
/// strict as in a workflow.
pub fn parse(text: &str, options: &Options) -> Result<Action, Vec<Problem>> {
    let root = yaml::read(text)?;
    let mut reader = Reader {
        options: options.clone(),
        ..Reader::default()
    };
    let action = Action::read(&root, &mut reader);
    match action {
        Some(action) if !reader.problems.failed() => Ok(action),
        _ => Err(reader.problems.into_list()),
    }
}

impl Action {
    fn read(root: &Node, reader: &mut Reader) -> Option<Self> {
        let entries = reader.entries(root, "an action");
        let get = |name: &str| {
            let entry = entries.iter().find(|(key, _)| key.name == name);
            entry.map(|(_, node)| node).filter(|node| !node.is_null())
        };
        let name = get("name").and_then(|node| node.scalar());
        let inputs = get("inputs").map_or(&[][..], |node| reader.named_entries(node, "`inputs`"));
        let inputs = inputs.iter().map(|(key, node)| {
            let default = child(node, "default", reader);
            let default =
                default.and_then(|node| reader.template(node, "`default`", scopes::ACTION_INPUT));
            (key.name.clone(), default)
        });
        let inputs = inputs.collect();
        let outputs =
            get("outputs").map_or(&[][..], |node| reader.named_entries(node, "`outputs`"));
        let mut values = Vec::new();
        for (key, node) in outputs {
            let value = child(node, "value", reader);
            let value = value.and_then(|n| reader.template(n, "`value`", scopes::ACTION_STEP));
            values.extend(value.map(|value| (key.name.clone(), value)));
        }
        let Some(runs) = get("runs") else {
            reader.error(root.at, "an action needs `runs`, which says what it does");
            return None;
        };
        Some(Self {
            name: name.map(|name| name.text.clone()),
            inputs,
            outputs: values,
            runs: Runs::read(runs, reader)?,
        })
    }
}

/// The value of a key, if the node is a mapping that has it.
fn child<'n>(node: &'n Node, name: &str, reader: &mut Reader) -> Option<&'n Node> {
    if node.is_null() {
        return None;
    }
    let entries = reader.entries(node, "it");
    let entry = entries.iter().find(|(key, _)| key.name == name);
    entry.map(|(_, node)| node).filter(|node| !node.is_null())
}

impl Runs {
    fn read(node: &Node, reader: &mut Reader) -> Option<Self> {
        let fields = reader.fields(node, &ACTION_RUNS);
        let Some(using) = fields.get("using") else {
            reader.error(node.at, "`runs` needs `using`: `composite` or `node24`");
            return None;
        };
        let how = reader.text(using, "`using`")?;
        if how == "composite" {
            let steps = Step::read_all(
                fields.get("steps"),
                ("an action", node.at),
                scopes::ACTION_STEPS,
                reader,
            );
            return Some(Self::Steps(steps));
        }
        let version = how.strip_prefix("node").map(str::parse);
        let Some(Ok(version)) = version else {
            let message = if how == "docker" {
                "actions that run as an image aren't supported; \
                 set `container` for the job, or run the program in a script"
                    .to_owned()
            } else {
                format!("`{how}` isn't supported; use `composite` or `node24`")
            };
            reader.error(using.at, message);
            return None;
        };
        let post = fields.get("post").and_then(|node| {
            Some(Post {
                program: reader.text(node, "`post`")?.to_owned(),
                condition: fields
                    .get("post-if")
                    .and_then(|n| reader.condition(n, scopes::ACTION_STEP_IF)),
            })
        });
        let Some(main) = fields.get("main") else {
            reader.error(node.at, format!("`runs` needs `main` with `{how}`"));
            return None;
        };
        Some(Self::Node {
            version,
            main: reader.text(main, "`main`")?.to_owned(),
            post,
        })
    }
}

/// A path that a file in `directory` names, from the top of the repository.
/// Some actions share programs with others beside them (`../dist/x.js`).
/// Nothing leads out of the repository.
pub fn within(directory: &str, path: &str) -> Option<String> {
    if path.starts_with('/') || path.contains(['\\', '\0']) {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in directory.split('/').chain(path.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::step;

    fn errors(text: &str) -> Vec<String> {
        let problems = parse(text, &Options::default()).unwrap_err();
        let lines = problems.iter().map(|problem| {
            let at = problem.at;
            format!("{}: {}", at.line, problem.message)
        });
        lines.collect()
    }

    #[test]
    fn conf_ci_10_an_action_is_made_of_steps() {
        let text = "\
name: Set up
author: a
branding: {icon: box}
inputs:
  version: {description: Which, required: true, default: 1.20}
  token: {default: '${{ github.token }}'}
  dry:
outputs:
  path: {description: Where, value: '${{ steps.a.outputs.path }}'}
runs:
  using: composite
  steps:
    - id: a
      if: inputs.version != ''
      run: echo \"path=$V\" >> $GITHUB_OUTPUT
      shell: bash
      env: {V: '${{ inputs.version }}'}
    - uses: actions/cache@v5
      with: {path: x, key: y}
";
        let action = parse(text, &Options::default()).unwrap();
        assert_eq!(action.name.as_deref(), Some("Set up"));
        let names: Vec<_> = action
            .inputs
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(names, ["version", "token", "dry"]);
        let defaults = action.inputs.iter().map(|(_, default)| default.is_some());
        assert_eq!(defaults.collect::<Vec<_>>(), [true, true, false]);
        assert_eq!(action.outputs[0].0, "path");
        let Runs::Steps(steps) = action.runs else {
            panic!("no steps")
        };
        assert!(matches!(steps[0].action, step::Action::Run { .. }));
        assert!(matches!(steps[1].action, step::Action::Use { .. }));
    }

    #[test]
    fn conf_ci_10_an_action_is_a_program() {
        let text = "\
runs: {using: node20, main: dist/main.js, post: dist/post.js, post-if: success()}
outputs: {x: {description: a}}
";
        let action = parse(text, &Options::default()).unwrap();
        assert!(action.outputs.is_empty());
        let Runs::Node {
            version,
            main,
            post,
        } = action.runs
        else {
            panic!("no program")
        };
        assert_eq!((version, main.as_str()), (20, "dist/main.js"));
        assert!(post.is_some_and(|post| post.condition.is_some()));
    }

    #[test]
    fn conf_ci_07_actions_are_as_strict_as_workflows() {
        for (text, expected) in [
            (
                "name: x\n",
                "1: an action needs `runs`, which says what it does",
            ),
            (
                "runs:\n  using: docker\n  image: x\n",
                "3: `image` isn't supported in `runs`: ",
            ),
            (
                "runs: {using: composite, steps: [{run: 'echo ${{ inputs.a }}'}]}\n",
                "1: `run` can't contain `${{ }}`",
            ),
            (
                "runs: {using: composite, steps: [{uses: a/b@v1}]}\n",
                "1: `a/b@v1`: name the full commit ID",
            ),
            (
                "runs:\n  using: composite\n  steps: [{run: x, env: {A: '${{ secrets.B }}'}}]\n",
                "3: ",
            ),
            (
                "runs: {using: node24, main: a.js, pre: b.js}\n",
                "1: `pre` isn't supported in `runs`: ",
            ),
            ("runs: {using: composite}\n", "1: an action needs `steps`"),
            (
                "runs: {using: node24}\n",
                "1: `runs` needs `main` with `node24`",
            ),
            ("runs: {using: deno}\n", "1: `deno` isn't supported"),
        ] {
            let errors = errors(text);
            assert!(errors.iter().any(|e| e.starts_with(expected)), "{errors:?}");
        }
    }

    #[test]
    fn conf_ci_04_programs_of_an_action_stay_in_its_repository() {
        for (directory, path, expected) in [
            ("", "dist/a.js", Some("dist/a.js")),
            ("restore", "../dist/a.js", Some("dist/a.js")),
            ("a/b", "./c/../d.js", Some("a/b/d.js")),
            ("restore", "../../a.js", None),
            ("", "/etc/x", None),
            ("", "..", None),
        ] {
            assert_eq!(within(directory, path).as_deref(), expected, "{path}");
        }
    }
}
