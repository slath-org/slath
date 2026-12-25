// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Moves expressions out of scripts and into variables.
//!
//! `echo ${{ github.head_ref }}` puts the name of a branch into the script,
//! where it can run as code. With the name in `env`, the script reads a
//! variable, and whatever is in it stays text.

mod pin;
mod shell;

use std::ops::Range;

use crate::Position;
use crate::expr::{self, Expr, Index, Value};
use crate::scopes;
use crate::step::Shell;
use crate::yaml::{self, Content, Key, Node};

pub use pin::{Movable, movable, pin};
use shell::Place;

/// A file after [`fix`] or [`pin()`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fixed {
    pub text: String,
    /// How many expressions were moved, or actions pinned.
    pub count: usize,
}

/// Rewrites the scripts of a workflow file so that they do the same without
/// expressions in them. A script where that isn't certain stays as it is,
/// and [`crate::parse`] goes on reporting it. Nothing else in the file
/// changes, not even its comments.
pub fn fix(text: &str) -> Fixed {
    let mut fixed = Fixed {
        text: text.to_owned(),
        count: 0,
    };
    let Ok(mut root) = yaml::read(text) else {
        return fixed;
    };
    for (job, step) in steps(&root) {
        if let Some((text, new_root, moved)) = fix_step(&fixed.text, &root, job, step) {
            fixed.text = text;
            fixed.count += moved;
            root = new_root;
        }
    }
    fixed
}

/// Every step, as the index of its job and its own.
fn steps(root: &Node) -> Vec<(usize, usize)> {
    let jobs = get(root, "jobs").map_or(&[][..], entries);
    let steps = |job| get(job, "steps").map_or(0, |steps| items(steps).len());
    let jobs = jobs.iter().enumerate();
    jobs.flat_map(|(i, (_, job))| (0..steps(job)).map(move |step| (i, step)))
        .collect()
}

fn fix_step(text: &str, root: &Node, job: usize, step: usize) -> Option<(String, Node, usize)> {
    let (_, job_node) = entries(get(root, "jobs")?).get(job)?;
    let step_node = items(get(job_node, "steps")?).get(step)?;
    let (run_key, run) = entries(step_node)
        .iter()
        .find(|(key, _)| key.name == "run")?;
    let script = &run.scalar()?.text;
    if !script.contains("${{") || !is_shell(step_node, job_node, root) {
        return None;
    }

    let env = entries(step_node).iter().find(|(key, _)| key.name == "env");
    let mut variables = Variables {
        script,
        taken: [root, job_node, step_node]
            .into_iter()
            .filter_map(|node| get(node, "env"))
            .flat_map(|env| entries(env).iter().map(|(key, _)| key.name.as_str()))
            .collect(),
        step_has_env: env.is_some(),
        new: Vec::new(),
    };

    // The same changes in the script and in the file, where it may stand
    // indented, folded, or in quotes.
    let mut new_script = String::new();
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let (mut in_script, mut in_file) = (0, offset(text, run.at)?);
    for found in shell::expressions(script)? {
        let written = &script[found.range.clone()];
        let start = in_file + text[in_file..].find(written)?;
        in_file = start + written.len();
        let inside = &written[3..written.len() - 2];
        let Some((place, name)) = found.place.zip(variables.name(inside.trim())) else {
            continue;
        };
        // `'…'` around nothing else becomes `"…"`.
        let quoted = |text: &str, start: usize, end: usize| {
            text[..start].ends_with('\'') && text[end..].starts_with('\'')
        };
        let Range {
            start: from,
            end: to,
        } = found.range;
        let (variable, quotes) = match place {
            Place::Open => (format!("${{{name}}}"), 0),
            Place::Quoted if quoted(script, from, to) && quoted(text, start, in_file) => {
                (format!("\"${{{name}}}\""), 1)
            }
            Place::Quoted => (format!("'\"${{{name}}}\"'"), 0),
        };
        new_script.push_str(&script[in_script..from - quotes]);
        new_script.push_str(&variable);
        in_script = to + quotes;
        edits.push((start - quotes, in_file + quotes, variable));
    }
    new_script.push_str(&script[in_script..]);
    let moved = edits.len();
    if moved == 0 {
        return None;
    }

    let new = variables.new;
    let expected = expected(root, (job, step), &new_script, &new)?;
    // What a file with these changes says has to be exactly what's meant;
    // otherwise the change is wrong, whatever the reason.
    [false, true].into_iter().find_map(|flow| {
        let mut edits = edits.clone();
        if !new.is_empty() {
            let (at, added) = match env {
                Some((_, env)) => {
                    let (first, _) = entries(env).first()?;
                    (first.at, write_entries(&new, first.at, flow))
                }
                None => (run_key.at, write_env(&new, run_key.at, flow)),
            };
            let at = offset(text, at)?;
            edits.push((at, at, with_line_ends_of(text, &added)));
        }
        let text = apply(text, edits);
        let root = yaml::read(&text).ok()?;
        (Outline::of(&root) == expected).then_some((text, root, moved))
    })
}

/// Whether a script runs in a shell that this module can read.
fn is_shell(step: &Node, job: &Node, root: &Node) -> bool {
    let default = |node| get(get(get(node, "defaults")?, "run")?, "shell");
    let shell = get(step, "shell")
        .or_else(|| default(job))
        .or_else(|| default(root));
    shell.is_none_or(|node| {
        let name = node.scalar().map(|scalar| scalar.text.as_str());
        name.is_some_and(|name| Shell::named(name).is_some())
    })
}

/// The variables of a step.
struct Variables<'n> {
    script: &'n str,
    /// Names that already mean something.
    taken: Vec<&'n str>,
    step_has_env: bool,
    /// Names and expressions to add to `env`.
    new: Vec<(String, String)>,
}

impl Variables<'_> {
    /// The variable with the value of an expression.
    fn name(&mut self, expression: &str) -> Option<String> {
        if let Some((name, _)) = self.new.iter().find(|(_, known)| known == expression) {
            return Some(name.clone());
        }
        // In `env` it stands on one line.
        if expression.contains('\n') {
            return None;
        }
        let expr = expr::parse(expression, scopes::STEP).ok()?;
        if let Some(name) = environment_variable(&expr) {
            return self.is_unchanged(name).then(|| name.to_owned());
        }
        let mut reads_env = false;
        expr.walk(&mut |e| reads_env |= matches!(e, Expr::Context(c) if c == "env"));
        if reads_env && self.step_has_env {
            // The step's own `env` isn't known yet while it's computed.
            return None;
        }
        let name = suggest_name(&expr);
        let is_free = |name: &String| {
            !self.script.contains(name.as_str())
                && !self.taken.contains(&name.as_str())
                && self.new.iter().all(|(other, _)| other != name)
        };
        let name = std::iter::once(name.clone())
            .chain((2..=99).map(|i| format!("{name}_{i}")))
            .find(is_free)?;
        self.new.push((name.clone(), expression.to_owned()));
        Some(name)
    }

    /// Whether the script only reads the variable.
    fn is_unchanged(&self, name: &str) -> bool {
        self.script.match_indices(name).all(|(at, _)| {
            let (before, after) = (&self.script[..at], &self.script[at + name.len()..]);
            let part_of_other =
                before.ends_with(shell::is_name_part) || after.starts_with(shell::is_name_part);
            // `$NAME`, `${NAME…}`, or `env.NAME` in an expression.
            part_of_other
                || before.ends_with('$')
                || before.ends_with("env.")
                || (before.ends_with("${") && after.starts_with('}'))
        })
    }
}

/// For `env.NAME`: the script has that variable already.
fn environment_variable(expr: &Expr) -> Option<&str> {
    let Expr::Index(of, Index::At(index)) = expr else {
        return None;
    };
    match (&**of, &**index) {
        (Expr::Context(context), Expr::Literal(Value::String(name)))
            if context == "env"
                && name.chars().all(shell::is_name_part)
                && !name.starts_with(|c: char| c.is_ascii_digit()) =>
        {
            Some(name)
        }
        _ => None,
    }
}

/// `HEAD_REF` for `github.head_ref`, `STEPS_BUILD_TAG` for
/// `steps.build.outputs.tag`, and `VALUE` for whatever has no name.
fn suggest_name(expr: &Expr) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let mut expr = expr;
    loop {
        match expr {
            Expr::Index(of, Index::At(index)) => match &**index {
                Expr::Literal(Value::String(name)) => {
                    parts.push(name);
                    expr = of;
                }
                _ => return "VALUE".into(),
            },
            Expr::Context(name) if !parts.is_empty() => {
                parts.push(name);
                break;
            }
            _ => return "VALUE".into(),
        }
    }
    parts.reverse();
    if matches!(parts[0], "github" | "slath") {
        parts.remove(0);
        if parts.len() > 1 && parts[0] == "event" {
            parts.remove(0);
        }
    }
    parts.retain(|part| *part != "outputs");
    let name = parts.join("_").to_ascii_uppercase();
    let name = name.replace(|c: char| !shell::is_name_part(c), "_");
    // One word, such as `PATH`, may mean something to a program, and the
    // others belong to the runner.
    let known = ["GITHUB_", "SLATH_", "RUNNER_"];
    if !name.contains('_') || known.iter().any(|prefix| name.starts_with(prefix)) {
        return format!("RUN_{name}");
    }
    name
}

/// New entries in front of one at `at`.
fn write_entries(new: &[(String, String)], at: Position, flow: bool) -> String {
    let end = if flow {
        ", ".to_owned()
    } else {
        format!("\n{}", " ".repeat(at.column - 1))
    };
    let entry = |(name, expression): &(String, String)| {
        let value = format!("${{{{ {expression} }}}}");
        // What would end or change it without quotes.
        if flow || value.contains(": ") || value.contains(" #") {
            format!("{name}: '{}'{end}", value.replace('\'', "''"))
        } else {
            format!("{name}: {value}{end}")
        }
    };
    new.iter().map(entry).collect()
}

/// An `env` in front of the key at `at`.
fn write_env(new: &[(String, String)], at: Position, flow: bool) -> String {
    if flow {
        let entries = write_entries(new, at, flow);
        return format!("env: {{{}}}, ", entries.trim_end_matches(", "));
    }
    let inner = Position {
        column: at.column + 2,
        ..at
    };
    let entries = write_entries(new, inner, flow);
    let indent = " ".repeat(at.column - 1);
    format!("env:\n{indent}  {}\n{indent}", entries.trim_end())
}

fn with_line_ends_of(text: &str, added: &str) -> String {
    if text.contains("\r\n") {
        added.replace('\n', "\r\n")
    } else {
        added.to_owned()
    }
}

/// The text with new text in these places, which don't overlap.
fn apply(text: &str, mut edits: Vec<(usize, usize, String)>) -> String {
    edits.sort_by_key(|(start, ..)| *start);
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (start, end, new) in edits {
        out.push_str(&text[copied..start]);
        out.push_str(&new);
        copied = end;
    }
    out.push_str(&text[copied..]);
    out
}

/// Where a place is in the text, in bytes.
fn offset(text: &str, at: Position) -> Option<usize> {
    let mut lines = text.split_inclusive('\n');
    let before: usize = lines.by_ref().take(at.line - 1).map(str::len).sum();
    let (column, _) = lines.next()?.char_indices().nth(at.column - 1)?;
    Some(before + column)
}

fn entries(node: &Node) -> &[(Key, Node)] {
    match &node.content {
        Content::Map(entries) => entries,
        _ => &[],
    }
}

fn items(node: &Node) -> &[Node] {
    match &node.content {
        Content::List(items) => items,
        _ => &[],
    }
}

fn get<'n>(node: &'n Node, name: &str) -> Option<&'n Node> {
    let (_, node) = entries(node).iter().find(|(key, _)| key.name == name)?;
    Some(node)
}

/// What a file says, without where.
#[derive(Debug, PartialEq)]
enum Outline {
    Scalar(&'static str, String),
    List(Vec<Self>),
    Map(Vec<(String, Self)>),
}

impl Outline {
    fn of(node: &Node) -> Self {
        match &node.content {
            Content::Scalar(scalar) => Self::Scalar(scalar.value.kind(), scalar.text.clone()),
            Content::List(items) => Self::List(items.iter().map(Self::of).collect()),
            Content::Map(entries) => {
                let entry = |(key, node): &(Key, Node)| (key.name.clone(), Self::of(node));
                Self::Map(entries.iter().map(entry).collect())
            }
        }
    }

    fn text(text: &str) -> Self {
        Self::Scalar(Value::from(text).kind(), text.to_owned())
    }

    fn entries(&mut self) -> Option<&mut Vec<(String, Self)>> {
        match self {
            Self::Map(entries) => Some(entries),
            _ => None,
        }
    }

    fn get(&mut self, name: &str) -> Option<&mut Self> {
        let mut entries = self.entries()?.iter_mut();
        entries.find(|(key, _)| key == name).map(|(_, of)| of)
    }
}

/// What the file has to say once a step has this script and these variables.
fn expected(
    root: &Node,
    (job, step): (usize, usize),
    script: &str,
    new: &[(String, String)],
) -> Option<Outline> {
    let mut outline = Outline::of(root);
    let (_, job) = outline.get("jobs")?.entries()?.get_mut(job)?;
    let Outline::List(steps) = job.get("steps")? else {
        return None;
    };
    let step = steps.get_mut(step)?;
    *step.get("run")? = Outline::text(script);
    if !new.is_empty() {
        let entry = |(name, expression): &(String, String)| {
            let value = Outline::text(&format!("${{{{ {expression} }}}}"));
            (name.clone(), value)
        };
        let new = new.iter().map(entry);
        if let Some(env) = step.get("env") {
            env.entries()?.splice(..0, new);
        } else {
            let env = Outline::Map(new.collect());
            let step = step.entries()?;
            let run = step.iter().position(|(key, _)| key == "run")?;
            step.insert(run, ("env".into(), env));
        }
    }
    Some(outline)
}
