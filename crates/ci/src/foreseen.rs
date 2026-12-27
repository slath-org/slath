// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What's known about an event before it happens, as in a checkout.

use std::collections::BTreeMap;

use slath_workflow::event::Event;
use slath_workflow::expr::{Object, Value};

use crate::github::{Dispatch, Head, MergeRequest, Place, Push, Scheduled, Side, of_run};

/// Stands for everything that nobody can know yet.
struct Guess {
    text: &'static str,
    number: i32,
    is_so: bool,
}

/// Whatever comes out differently with them depends on the unknown. So
/// what a real event contains and what isn't known of it can't drift apart.
const GUESSES: [Guess; 2] = [
    Guess {
        text: "0",
        number: 1,
        is_so: false,
    },
    Guess {
        text: "1",
        number: 2,
        is_so: true,
    },
];

/// The contexts of a run that the event would start, for
/// [`preview`](crate::preview::preview). `branch` is the one that a merge
/// request comes from, or that somebody starts a workflow on. Of the
/// variables, those that aren't given count as unknown.
pub fn contexts(
    event: &Event<'_>,
    branch: Option<&str>,
    variables: Object,
) -> BTreeMap<String, Value> {
    let [one, two] = GUESSES.map(|guess| github(event, branch, &guess));
    let inputs = match event {
        Event::Dispatch => Object::default().partly_known("inputs"),
        _ => Object::default(),
    };
    let contexts = [
        ("github", one.in_common(&two, "github")),
        ("slath", one.in_common(&two, "slath")),
        ("inputs", inputs),
        ("vars", variables.partly_known("vars")),
    ];
    let contexts = contexts.into_iter();
    contexts
        .map(|(name, of)| (name.to_owned(), of.into()))
        .collect()
}

fn github(event: &Event<'_>, branch: Option<&str>, guess: &Guess) -> Object {
    let text = guess.text;
    let place = Place {
        server: text,
        owner: text,
        repository: text,
        id: text,
        default_branch: text,
        actor: text,
    };
    let branch = branch.unwrap_or(text);
    let full_ref = match event {
        Event::PushedBranch { name, .. } => format!("refs/heads/{name}"),
        Event::PushedTag { name } => format!("refs/tags/{name}"),
        _ => format!("refs/heads/{branch}"),
    };
    let mut context = match *event {
        Event::PushedBranch { .. } | Event::PushedTag { .. } => Push {
            place,
            full_ref: &full_ref,
            before: text,
            after: text,
            commit: text,
            head: Some(Head {
                message: text,
                time: text,
                author_name: text,
                author_email: text,
            }),
        }
        .context(),
        Event::MergeRequest {
            activity, target, ..
        } => {
            let side = |branch| Side {
                branch,
                commit: text,
                repository: text,
            };
            MergeRequest {
                place,
                activity,
                number: guess.number,
                title: text,
                author: text,
                is_draft: guess.is_so,
                is_merged: false,
                head: side(branch),
                base: side(target),
            }
            .context()
        }
        Event::Dispatch => Dispatch {
            place,
            full_ref: &full_ref,
            commit: text,
            workflow: text,
            inputs: &Object::default(),
        }
        .context(),
        Event::Schedule { cron } => Scheduled {
            place,
            full_ref: &full_ref,
            commit: text,
            workflow: text,
            cron,
        }
        .context(),
    };
    of_run(&mut context, text, text, (guess.number, 1));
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
