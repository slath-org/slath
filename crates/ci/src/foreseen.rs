// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What's known about an event before it happens, as in a checkout.

use std::collections::BTreeMap;

use slath_workflow::event::Event;
use slath_workflow::expr::{Object, Value};

use crate::github::{
    Dispatch, Head, MergeGroup, MergeRequest, Place, Push, Scheduled, Side, of_run,
};
use crate::own::{Affected, own, slath};

/// What there is to know about an event beside the event itself.
#[derive(Debug, Clone, Copy)]
pub struct Facts<'a> {
    pub place: Place<'a>,
    /// The commit before a push; all zeros for a new branch.
    pub before: &'a str,
    /// The commit that the jobs get.
    pub commit: &'a str,
    pub head: Head<'a>,
    pub merge_request: Proposed<'a>,
    /// The test files that the merge request adds or changes.
    pub changed_tests: &'a [&'a str],
    /// The projects and path classes that the change touches.
    pub affected: &'a Affected,
    /// The path of the workflow's file, and what the server calls it.
    pub workflow: (&'a str, &'a str),
    /// The ID of the run and its number.
    pub run: (&'a str, i32),
}

/// The merge request, if it's about one.
#[derive(Debug, Clone, Copy)]
pub struct Proposed<'a> {
    pub number: i32,
    pub title: &'a str,
    pub is_draft: bool,
    /// The commit at its target.
    pub base: &'a str,
    /// The repository of both branches, as `owner/name`.
    pub repository: &'a str,
}

/// Stands for everything that nobody can know yet.
fn guess<'a>(text: &'a str, number: i32, is_so: bool, affected: &'a Affected) -> Facts<'a> {
    Facts {
        place: Place {
            server: text,
            owner: text,
            repository: text,
            id: text,
            default_branch: text,
            actor: text,
        },
        before: text,
        commit: text,
        head: Head {
            message: text,
            time: text,
            author_name: text,
            author_email: text,
        },
        merge_request: Proposed {
            number,
            title: text,
            is_draft: is_so,
            base: text,
            repository: text,
        },
        changed_tests: if is_so { &["a test"] } else { &[] },
        affected,
        workflow: (text, text),
        run: (text, number),
    }
}

/// The contexts of a run that the event would start, for
/// [`preview`](crate::preview::preview). `branch` is the one that a merge
/// request comes from, or that somebody starts a workflow on. Of the
/// variables, those that aren't given count as unknown.
pub fn contexts(
    event: &Event<'_>,
    branch: Option<&str>,
    variables: Object,
) -> BTreeMap<String, Value> {
    // Whatever comes out differently with these two depends on the unknown.
    // So what a real event contains and what isn't known of it can't drift
    // apart.
    let nothing = Object::default();
    let guess = |text, number, is_so| {
        let touched = Affected {
            projects: vec!["a project".to_owned()],
            classes: vec!["a class".to_owned()],
            paths: Some(1),
        };
        let affected = if is_so { touched } else { Affected::default() };
        let facts = guess(text, number, is_so, &affected);
        let github = github(event, branch, &facts, &nothing);
        (slath(&github, &own_of(event, &facts)), github)
    };
    let (one, two) = (guess("0", 1, false), guess("1", 2, true));
    let inputs = match event {
        Event::Dispatch => Object::default().partly_known("inputs"),
        _ => Object::default(),
    };
    named([
        ("github", one.1.in_common(&two.1, "github")),
        ("slath", one.0.in_common(&two.0, "slath")),
        ("inputs", inputs),
        ("vars", variables.partly_known("vars")),
    ])
}

/// The contexts of a run without a server, of which everything is known.
pub fn contexts_here(
    event: &Event<'_>,
    branch: Option<&str>,
    facts: &Facts<'_>,
    (variables, inputs): (Object, Object),
) -> BTreeMap<String, Value> {
    let github = github(event, branch, facts, &inputs);
    named([
        ("slath", slath(&github, &own_of(event, facts))),
        ("github", github),
        ("inputs", inputs),
        ("vars", variables),
    ])
}

/// Only a merge request has a change to leave out, and jobs that do so come
/// later than those of the event.
fn own_of(event: &Event<'_>, facts: &Facts<'_>) -> Object {
    let tests = match event {
        Event::MergeRequest { .. } => facts.changed_tests,
        _ => &[],
    };
    own(false, tests, Some(facts.affected))
}

fn named<const N: usize>(contexts: [(&str, Object); N]) -> BTreeMap<String, Value> {
    let contexts = contexts.into_iter();
    contexts
        .map(|(name, of)| (name.to_owned(), of.into()))
        .collect()
}

fn github(event: &Event<'_>, branch: Option<&str>, facts: &Facts<'_>, inputs: &Object) -> Object {
    let Facts {
        place,
        before,
        commit,
        head,
        merge_request,
        workflow: (path, name),
        run: (id, number),
        changed_tests: _,
        affected: _,
    } = *facts;
    let branch = branch.unwrap_or(commit);
    let full_ref = match event {
        Event::PushedBranch { name, .. } => format!("refs/heads/{name}"),
        Event::PushedTag { name } => format!("refs/tags/{name}"),
        _ => format!("refs/heads/{branch}"),
    };
    let mut context = match *event {
        Event::PushedBranch { .. } | Event::PushedTag { .. } => Push {
            place,
            full_ref: &full_ref,
            before,
            after: commit,
            commit,
            head: Some(head),
        }
        .context(),
        Event::MergeRequest {
            activity, target, ..
        } => MergeRequest {
            place,
            activity,
            number: merge_request.number,
            title: merge_request.title,
            author: place.actor,
            is_draft: merge_request.is_draft,
            is_merged: false,
            head: Side {
                branch,
                commit,
                repository: merge_request.repository,
            },
            base: Side {
                branch: target,
                commit: merge_request.base,
                repository: merge_request.repository,
            },
        }
        .context(),
        Event::MergeGroup { target } => MergeGroup {
            place,
            commit,
            number: merge_request.number,
            target,
            base: merge_request.base,
            head: Some(head),
        }
        .context(),
        Event::Dispatch => Dispatch {
            place,
            full_ref: &full_ref,
            commit,
            workflow: path,
            inputs,
        }
        .context(),
        Event::Schedule { cron } => Scheduled {
            place,
            full_ref: &full_ref,
            commit,
            workflow: path,
            cron,
        }
        .context(),
    };
    of_run(&mut context, name, id, (number, 1));
    context
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use slath_workflow::Options;
    use slath_workflow::event::Files;
    use slath_workflow::trigger::Activity;

    use super::*;
    use crate::preview::{Fate, preview};
    use crate::start::File;

    /// What a condition comes to, or the value it needs.
    fn condition(event: &Event<'_>, expr: &str) -> String {
        let text = format!(
            "on: {{push: , pull_request: , workflow_dispatch: {{inputs: {{level: }}}}}}\n\
             jobs:\n  a:\n    if: \"{expr}\"\n    runs-on: x\n    steps: [{{run: x}}]\n"
        );
        let file = File {
            path: ".slath/workflows/ci.yml".into(),
            blob: String::new(),
            text: Ok(text),
        };
        let variables = [("GIVEN", Value::from("yes"))].into_iter().collect();
        let contexts = contexts(event, Some("feature"), variables);
        let found = preview(vec![file], &Options::default(), event, &contexts);
        match &found[0].result.as_ref().unwrap()[0].fate {
            Fate::Runs(_) => "yes".into(),
            Fate::Skipped { .. } => "no".into(),
            Fate::MayRun { unknown } => unknown.clone(),
            other => panic!("{expr}: {other:?}"),
        }
    }

    #[test]
    fn conf_ci_21_of_a_local_run_everything_is_known() {
        let affected = Affected {
            projects: vec!["web".to_owned()],
            classes: vec!["docs".to_owned()],
            paths: Some(3),
        };
        let mut facts = guess("a fact", 7, false, &affected);
        facts.workflow = (".slath/workflows/ci.yml", "Checks");
        facts.place.owner = "acme";
        facts.changed_tests = &["tests/a.rs"];
        let mail = Event::MergeRequest {
            activity: Activity::Synchronize,
            target: "main",
            files: Files::Unknown,
        };
        let inputs = [("level", Value::from("high"))].into_iter().collect();
        for (event, expected) in [
            (mail, ["pull_request", "7", "a fact", ""]),
            (Event::Dispatch, ["workflow_dispatch", "", "", "high"]),
        ] {
            let given = (Object::default(), Object::clone(&inputs));
            let contexts = contexts_here(&event, Some("feature"), &facts, given);
            let json = serde_json::to_value(&contexts).unwrap();
            let github = &json["github"];
            let mut slath = json["slath"].clone();
            let own = slath.as_object_mut().unwrap();
            assert_eq!(own.remove("without_change").unwrap(), false);
            let is_change = matches!(event, Event::MergeRequest { .. });
            let tests = serde_json::json!(if is_change {
                vec!["tests/a.rs"]
            } else {
                vec![]
            });
            assert_eq!(own.remove("changed_tests").unwrap(), tests);
            let touched = serde_json::json!({
                "projects": ["web"], "classes": ["docs"], "paths_count": 3, "known": true,
            });
            assert_eq!(own.remove("affected").unwrap(), touched);
            assert_eq!(slath, *github);
            let request = &github["event"]["pull_request"];
            let number = request["number"].as_f64().map(|n| n.to_string());
            let found = [
                github["event_name"].as_str().unwrap(),
                number.as_deref().unwrap_or_default(),
                request["title"].as_str().unwrap_or_default(),
                github["event"]["inputs"]["level"]
                    .as_str()
                    .unwrap_or_default(),
            ];
            assert_eq!(found, expected);
            assert_eq!(github["workflow"], "Checks");
            assert_eq!(github["repository"], "acme/a fact");
            assert_eq!(github["run_id"], "a fact");
        }
    }

    #[test]
    fn conf_ci_20_an_event_is_known_as_far_as_a_checkout_says_it() {
        let push = Event::PushedBranch {
            name: "feature",
            files: Files::Unknown,
        };
        for (expr, expected) in [
            ("github.ref == 'refs/heads/feature'", "yes"),
            ("slath.ref_name == 'main'", "no"),
            ("github.workflow == 'ci.yml'", "yes"),
            ("github.run_attempt == 1", "yes"),
            ("github.event.deleted", "no"),
            // A push has none, so it's known that it's empty.
            ("github.event.pull_request.draft == false", "yes"),
            ("inputs.level == ''", "yes"),
            ("vars.GIVEN == 'yes'", "yes"),
            ("vars.OTHER == 'yes'", "vars.OTHER"),
            ("slath.sha == 'a'", "slath.sha"),
            ("slath.without_change", "no"),
            ("join(slath.changed_tests) == ''", "yes"),
            (
                "contains(slath.affected.projects, 'web')",
                "slath.affected.projects",
            ),
            ("slath.affected.known", "slath.affected.known"),
            ("github.actor != 'bot'", "github.actor"),
            ("github.event.created", "github.event.created"),
            ("github.repository == 'a/b'", "github.repository"),
            ("github.api_url == 'x'", "github.api_url"),
            (
                "github.event.head_commit.message == 'x'",
                "github.event.head_commit.message",
            ),
            (
                "github.ref_name == github.event.repository.default_branch",
                "github.event.repository.default_branch",
            ),
        ] {
            assert_eq!(condition(&push, expr), expected, "{expr}");
        }
        let request = Event::MergeRequest {
            activity: Activity::Synchronize,
            target: "main",
            files: Files::Unknown,
        };
        for (expr, expected) in [
            ("github.base_ref == 'main'", "yes"),
            ("github.head_ref == 'feature'", "yes"),
            ("github.event.action == 'synchronize'", "yes"),
            ("github.event.pull_request.merged", "no"),
            ("github.ref == 'refs/heads/main'", "github.ref"),
            (
                "!github.event.pull_request.draft",
                "github.event.pull_request.draft",
            ),
        ] {
            assert_eq!(condition(&request, expr), expected, "{expr}");
        }
        let by_hand = condition(&Event::Dispatch, "inputs.level == 'high'");
        assert_eq!(by_hand, "inputs.level");
        let branch = condition(&Event::Dispatch, "github.ref_name == 'feature'");
        assert_eq!(branch, "yes");
    }
}
