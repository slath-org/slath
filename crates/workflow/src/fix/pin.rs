// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Puts the ID of a commit where a workflow names an action's tag or
//! branch, which can be moved to other code.

use std::collections::HashSet;

use super::{Fixed, Outline, apply, entries, get, items, offset};
use crate::schema::ACTIONS;
use crate::step::is_commit;
use crate::yaml::{self, Node, Scalar};

/// An action named by a tag or branch.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Movable {
    /// `owner/name`
    pub repository: String,
    /// The tag or branch.
    pub version: String,
}

impl Movable {
    /// Reads `owner/name[/path]@version`. None for everything else: a
    /// pinned, local, or built-in action, or one that isn't valid.
    fn parse(uses: &str) -> Option<Self> {
        let (name, version) = uses.split_once('@')?;
        let is_built_in = ACTIONS.iter().any(|a| a.name.eq_ignore_ascii_case(name));
        if is_built_in || version.is_empty() || is_commit(version) {
            return None;
        }
        let mut parts = name.split('/');
        let (owner, repository) = (parts.next()?, parts.next()?);
        let is_plain = |part: &str| {
            part.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        (is_plain(owner) && is_plain(repository)).then(|| Self {
            repository: format!("{owner}/{repository}"),
            version: version.to_owned(),
        })
    }
}

/// The actions of a workflow file that aren't pinned, each once.
pub fn movable(text: &str) -> Vec<Movable> {
    let Ok(root) = yaml::read(text) else {
        return Vec::new();
    };
    let mut known = HashSet::new();
    uses(&root)
        .filter_map(|(_, scalar)| Movable::parse(&scalar.text))
        .filter(|action| known.insert(action.clone()))
        .collect()
}

/// Pins the actions whose commit is known, and notes the tag or branch in
/// a comment where the line has room for one. Nothing else changes; if
/// that isn't certain, the file stays as it is.
pub fn pin(text: &str, commit: impl Fn(&Movable) -> Option<String>) -> Fixed {
    let unchanged = || Fixed {
        text: text.to_owned(),
        count: 0,
    };
    let Ok(root) = yaml::read(text) else {
        return unchanged();
    };
    let commit = |uses: &str| {
        let action = Movable::parse(uses)?;
        let commit = commit(&action).filter(|commit| is_commit(commit))?;
        Some((action.version, commit))
    };
    let mut edits = Vec::new();
    // An alias repeats a step that the file has once.
    let mut places = HashSet::new();
    for (node, scalar) in uses(&root) {
        let Some((version, commit)) = commit(&scalar.text) else {
            continue;
        };
        if !places.insert(node.at) {
            continue;
        }
        let Some(edit) = edit(text, node, scalar, &version, &commit) else {
            continue;
        };
        edits.push(edit);
    }
    let pinned = edits.len();
    let mut expected = Outline::of(&root);
    expected.each_uses(&|uses| {
        let (version, commit) = commit(uses)?;
        Some(format!("{}{commit}", uses.strip_suffix(&version)?))
    });
    let new = apply(text, edits);
    match yaml::read(&new) {
        Ok(root) if Outline::of(&root) == expected => Fixed {
            text: new,
            count: pinned,
        },
        _ => unchanged(),
    }
}

/// What to write instead of the version, as start, end, and text.
fn edit(
    text: &str,
    node: &Node,
    scalar: &Scalar,
    version: &str,
    commit: &str,
) -> Option<(usize, usize, String)> {
    let start = offset(text, node.at)?;
    let quote = text[start..].starts_with(['"', '\'']);
    let end = start + usize::from(quote) + scalar.text.len();
    let from = end - version.len();
    if text.get(from..end) != Some(version) {
        return None;
    }
    let behind = &text[end + usize::from(quote)..];
    let line = behind.split(['\n', '\r']).next().unwrap_or_default();
    if !line.trim().is_empty() {
        return Some((from, end, commit.to_owned()));
    }
    let quote = &text[end..end + usize::from(quote)];
    let new = format!("{commit}{quote} # {version}");
    Some((from, end + quote.len(), new))
}

/// The `uses` of every step.
fn uses(root: &Node) -> impl Iterator<Item = (&Node, &Scalar)> {
    let jobs = get(root, "jobs").map_or(&[][..], entries);
    let steps = jobs.iter().filter_map(|(_, job)| get(job, "steps"));
    steps
        .flat_map(items)
        .filter_map(|step| get(step, "uses"))
        .filter_map(|node| Some((node, node.scalar()?)))
}

impl Outline {
    /// Changes the `uses` of every step.
    fn each_uses(&mut self, change: &impl Fn(&str) -> Option<String>) {
        let jobs = self.get("jobs").and_then(Self::entries);
        for (_, job) in jobs.into_iter().flatten() {
            let Some(Self::List(steps)) = job.get("steps") else {
                continue;
            };
            for step in steps {
                if let Some(Self::Scalar(_, uses)) = step.get("uses")
                    && let Some(new) = change(uses)
                {
                    *uses = new;
                }
            }
        }
    }
}
