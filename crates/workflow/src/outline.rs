// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! What a workflow file says for each key, so that two versions can be
//! compared key by key. Comments, layout, and different ways to write the
//! same don't count.

use std::collections::BTreeMap;
use std::fmt::Write;

use crate::yaml::{self, Content, Node};

/// Keys and what they're set to, in one way of writing.
pub type Keys = BTreeMap<String, String>;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outline {
    /// Each event with its settings, which are empty if it has none.
    pub triggers: Keys,
    /// What the workflow sets for all its jobs.
    pub settings: Keys,
    /// By ID.
    pub jobs: BTreeMap<String, Keys>,
}

/// The outline of a file; none if it isn't YAML.
pub fn outline(text: &str) -> Option<Outline> {
    let mut outline = Outline::default();
    let root = yaml::read(text).ok()?;
    for (key, node) in entries(&root) {
        match key {
            "on" => outline.triggers = triggers(node),
            "jobs" => {
                let jobs = entries(node).map(|(id, job)| (id.to_owned(), keys(job)));
                outline.jobs = jobs.collect();
            }
            _ if node.is_null() => {}
            _ => {
                outline.settings.insert(key.to_owned(), written(node));
            }
        }
    }
    Some(outline)
}

fn entries(node: &Node) -> impl Iterator<Item = (&str, &Node)> {
    let entries = match &node.content {
        Content::Map(entries) => entries.as_slice(),
        _ => &[],
    };
    entries.iter().map(|(key, node)| (key.name.as_str(), node))
}

fn keys(node: &Node) -> Keys {
    let keys = entries(node).filter(|(_, node)| !node.is_null());
    keys.map(|(key, node)| (key.to_owned(), written(node)))
        .collect()
}

/// `on` can be an event, a list of them, or a mapping.
fn triggers(node: &Node) -> Keys {
    let event = |name: &str| match name {
        "merge_request" => "pull_request".to_owned(),
        name => name.to_owned(),
    };
    let named = |node: &Node| Some((event(&node.scalar()?.text), String::new()));
    match &node.content {
        Content::Scalar(_) => named(node).into_iter().collect(),
        Content::List(events) => events.iter().filter_map(named).collect(),
        Content::Map(_) => {
            let settings = |node: &Node| match node.is_null() {
                true => String::new(),
                false => written(node),
            };
            entries(node)
                .map(|(name, node)| (event(name), settings(node)))
                .collect()
        }
    }
}

fn written(node: &Node) -> String {
    let mut out = String::new();
    write(node, &mut out);
    out
}

fn write(node: &Node, out: &mut String) {
    match &node.content {
        Content::Scalar(scalar) => out.push_str(&scalar.value.to_json()),
        Content::List(items) => match items.as_slice() {
            // Where one value is allowed, a list of one means the same.
            [one] if one.scalar().is_some() => write(one, out),
            items => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    out.push_str(if i == 0 { "" } else { ", " });
                    write(item, out);
                }
                out.push(']');
            }
        },
        Content::Map(entries) => {
            // The order matters to people only.
            let mut entries: Vec<_> = entries.iter().collect();
            entries.sort_by(|(one, _), (two, _)| one.name.cmp(&two.name));
            out.push('{');
            for (i, (key, node)) in entries.into_iter().enumerate() {
                let separator = if i == 0 { "" } else { ", " };
                let _ = write!(out, "{separator}{}: ", key.name);
                write(node, out);
            }
            out.push('}');
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn conf_ci_20_what_means_the_same_is_the_same() {
        let short = "on: [push, merge_request]\nenv: {B: 2, A: 1}\n\
                     jobs: {a: {runs-on: x, needs: b, steps: [{run: make}]}}\n";
        let long = "# A comment.
name:
on:
  pull_request:
  push:
env:
  A: 1
  B: 2
jobs:
  a:
    needs: [b]
    runs-on:
      - \"x\"
    if:
    steps:
      # Another one.
      - run: >-
          make
";
        let outline = outline(short).unwrap();
        assert_eq!(
            outline.triggers.keys().collect::<Vec<_>>(),
            ["pull_request", "push"]
        );
        assert_eq!(outline.settings["env"], "{A: 1, B: 2}");
        assert_eq!(outline.jobs["a"]["steps"], "[{run: \"make\"}]");
        assert_eq!(super::outline(long).unwrap(), outline);
    }

    #[test]
    fn conf_ci_20_what_means_something_else_differs() {
        let outline = |job: &str| outline(&format!("on: push\njobs: {{a: {{{job}}}}}\n")).unwrap();
        for (one, two) in [
            ("env: {A: 1}", "env: {A: '1'}"),
            ("steps: [{run: a}, {run: b}]", "steps: [{run: b}, {run: a}]"),
            ("runs-on: [a, b]", "runs-on: a"),
            ("if: a", "if: b"),
        ] {
            assert_ne!(outline(one), outline(two), "{one}");
        }
        assert_eq!(super::outline("a: [").map(|_| ()), None);
    }
}
