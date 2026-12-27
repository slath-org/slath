// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Which workflows an event starts.

use crate::pattern::{Filter, TooMuchWork, Work};
use crate::trigger::{Activity, Triggers};

/// What comparing one event with one workflow may cost: far more than usual
/// filters need for tens of thousands of files, and well under a second.
const MAX_WORK: usize = 10_000_000;

/// Something that happened in a repository.
#[derive(Debug, Clone, Copy)]
pub enum Event<'a> {
    PushedBranch {
        /// Without `refs/heads/`.
        name: &'a str,
        files: Files<'a>,
    },
    /// Which files a tag changes has no answer, so `paths` don't count.
    PushedTag {
        /// Without `refs/tags/`.
        name: &'a str,
    },
    MergeRequest {
        activity: Activity,
        /// The branch it goes into.
        target: &'a str,
        files: Files<'a>,
    },
    /// The merge queue has built a commit that is to land.
    MergeGroup {
        /// The branch it goes into.
        target: &'a str,
    },
    /// Somebody starts a run by hand.
    Dispatch,
    /// It's time for what a workflow has in `on.schedule`.
    Schedule { cron: &'a str },
}

/// What an event means for a workflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Starts,
    /// It would start, but none of its files has changed.
    LeavesOut,
    /// The workflow isn't for such events.
    Nothing,
}

/// The files that an event changes.
#[derive(Debug, Clone, Copy)]
pub enum Files<'a> {
    Known(&'a [&'a str]),
    /// There are too many, or nothing to compare with. The workflow then
    /// starts: a run too many is better than a check that's missing.
    Unknown,
}

impl Files<'_> {
    fn pass(self, filter: Option<&Filter>, work: &mut Work) -> Result<bool, TooMuchWork> {
        let (Self::Known(files), Some(filter)) = (self, filter) else {
            return Ok(true);
        };
        for file in files {
            if filter.allows_within(file, work)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn passes(name: &str, filter: Option<&Filter>, work: &mut Work) -> Result<bool, TooMuchWork> {
    filter.map_or(Ok(true), |filter| filter.allows_within(name, work))
}

impl Triggers {
    /// Whether the event starts the workflow. It also does if finding out
    /// costs too much, for the same reason as with unknown files.
    pub fn effect_of(&self, event: &Event<'_>) -> Effect {
        let mut work = Work(MAX_WORK);
        self.effect_within(event, &mut work)
            .unwrap_or(Effect::Starts)
    }

    fn effect_within(&self, event: &Event<'_>, work: &mut Work) -> Result<Effect, TooMuchWork> {
        let (is_for, files, paths) = match (*event, &self.push, &self.merge_request) {
            (Event::PushedBranch { name, files }, Some(push), _) => {
                let only_tags = push.branches.is_none() && push.tags.is_some();
                let is_for = !only_tags && passes(name, push.branches.as_ref(), work)?;
                (is_for, files, push.paths.as_ref())
            }
            (Event::PushedTag { name }, Some(push), _) => {
                let only_branches = push.tags.is_none() && push.branches.is_some();
                let is_for = !only_branches && passes(name, push.tags.as_ref(), work)?;
                (is_for, Files::Unknown, None)
            }
            (
                Event::MergeRequest {
                    activity,
                    target,
                    files,
                },
                _,
                Some(on),
            ) => {
                let is_for = on.activities.contains(&activity)
                    && passes(target, on.branches.as_ref(), work)?;
                (is_for, files, on.paths.as_ref())
            }
            (Event::MergeGroup { target }, _, _) => {
                let on = self.merge_group.as_ref();
                let is_for = on.map(|on| passes(target, on.branches.as_ref(), work));
                (is_for.transpose()?.unwrap_or(false), Files::Unknown, None)
            }
            (Event::Dispatch, _, _) => (self.dispatch.is_some(), Files::Unknown, None),
            (Event::Schedule { cron }, _, _) => {
                let is_due = self.schedule.iter().any(|at| at.text == cron);
                (is_due, Files::Unknown, None)
            }
            _ => (false, Files::Unknown, None),
        };
        Ok(if !is_for {
            Effect::Nothing
        } else if files.pass(paths, work)? {
            Effect::Starts
        } else {
            Effect::LeavesOut
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{Options, parse};

    fn starts(on: &str, event: Event<'_>) -> bool {
        on_of(on).effect_of(&event) == Effect::Starts
    }

    fn on_of(on: &str) -> Triggers {
        let text = format!("on: {on}\njobs: {{a: {{runs-on: x, steps: [{{run: x}}]}}}}\n");
        let parsed = parse(&text, &Options::default());
        assert!(parsed.workflow.is_some(), "{on}: {:?}", parsed.problems);
        parsed.workflow.unwrap().on
    }

    fn branch<'a>(name: &'a str, files: &'a [&'a str]) -> Event<'a> {
        let files = Files::Known(files);
        Event::PushedBranch { name, files }
    }

    #[test]
    fn conf_ci_01_a_push_starts_what_its_filters_allow() {
        let tag = |name| Event::PushedTag { name };
        for (on, main, dev, v1) in [
            ("push", true, true, true),
            ("pull_request", false, false, false),
            ("{push: {branches: [main]}}", true, false, false),
            ("{push: {branches-ignore: [main]}}", false, true, false),
            ("{push: {tags: ['v*']}}", false, false, true),
            ("{push: {tags-ignore: ['v*']}}", false, false, false),
            (
                "{push: {branches: [main], tags: ['w*']}}",
                true,
                false,
                false,
            ),
            // Files only count for branches.
            ("{push: {paths: [src/**]}}", true, false, true),
            ("{push: {paths-ignore: [src/**]}}", false, true, true),
            (
                "{push: {branches: [dev], paths: [src/**]}}",
                false,
                false,
                false,
            ),
        ] {
            assert_eq!(starts(on, branch("main", &["src/a"])), main, "{on} main");
            assert_eq!(starts(on, branch("dev", &["docs/a"])), dev, "{on} dev");
            assert_eq!(starts(on, tag("v1")), v1, "{on} v1");
        }
    }

    #[test]
    fn conf_ci_01_one_file_is_enough_and_unknown_files_start_a_run() {
        let on = "{push: {paths: ['src/**', '!src/*.md']}}";
        assert!(starts(on, branch("main", &["docs/a", "src/a"])));
        assert!(!starts(on, branch("main", &["docs/a", "src/a.md"])));
        assert!(!starts(on, branch("main", &[])));
        let unknown = Event::PushedBranch {
            name: "main",
            files: Files::Unknown,
        };
        assert!(starts(on, unknown));
        let ignored = "{push: {paths-ignore: [docs/**]}}";
        assert!(!starts(ignored, branch("main", &["docs/a", "docs/b"])));
        assert!(starts(ignored, branch("main", &["docs/a", "b"])));
    }

    #[test]
    fn conf_ci_01_a_merge_request_starts_by_activity_and_target() {
        let event = |activity, target| Event::MergeRequest {
            activity,
            target,
            files: Files::Known(&["a"]),
        };
        for on in ["pull_request", "merge_request"] {
            assert!(starts(on, event(Activity::Opened, "main")));
            assert!(starts(on, event(Activity::Synchronize, "main")));
            assert!(!starts(on, event(Activity::Closed, "main")));
        }
        let on = "{merge_request: {types: [closed], branches: [main]}}";
        assert!(starts(on, event(Activity::Closed, "main")));
        assert!(!starts(on, event(Activity::Closed, "dev")));
        assert!(!starts(on, event(Activity::Opened, "main")));
        let on = "{merge_request: {paths: [b]}}";
        assert!(!starts(on, event(Activity::Opened, "main")));
        assert!(!starts("push", event(Activity::Opened, "main")));
    }

    /// Without a bound a push could keep the server busy for minutes.
    #[test]
    fn conf_ci_01_patterns_that_cost_too_much_start_a_run() {
        let hostile = on_of(&format!("{{push: {{paths: ['{}b']}}}}", "*a".repeat(500)));
        let file = "a".repeat(200);
        let files = [file.as_str(); 20];
        let start = |triggers: &Triggers, files, work| {
            triggers.effect_within(&branch("main", files), &mut Work(work))
        };
        assert_eq!(start(&hostile, &files[..1], 200_000), Ok(Effect::LeavesOut));
        assert_eq!(start(&hostile, &files, 200_000), Err(TooMuchWork));
        assert_ne!(hostile.effect_of(&branch("main", &files)), Effect::Starts);
        // There's room for 50,000 files with a usual filter.
        let usual = on_of("{push: {paths: ['docs/**', '**/*.md', 'web/*.ts']}}");
        let files = ["crates/service/src/workflows.rs"; 1_000];
        assert_eq!(start(&usual, &files, MAX_WORK / 50), Ok(Effect::LeavesOut));
    }

    #[test]
    fn only_a_workflow_that_says_so_is_started_by_hand() {
        assert!(starts("workflow_dispatch", Event::Dispatch));
        let into = |target| Event::MergeGroup { target };
        assert!(starts("merge_group", into("main")));
        for (branches, target, expected) in [
            ("branches: main", "main", true),
            ("branches: main", "dev", false),
            ("branches-ignore: 'release/**'", "release/1", false),
        ] {
            let on = format!("{{merge_group: {{types: [checks_requested], {branches}}}}}");
            assert_eq!(starts(&on, into(target)), expected, "{on} {target}");
        }
        assert!(!starts("[push, pull_request]", into("main")));
        let on = "{push: , schedule: [{cron: '0  4 * * *'}, {cron: '0 5 * * *'}]}";
        for (cron, expected) in [
            ("0 4 * * *", true),
            ("0 5 * * *", true),
            ("0 6 * * *", false),
        ] {
            assert_eq!(starts(on, Event::Schedule { cron }), expected, "{cron}");
        }
        assert!(!starts("[push, pull_request]", Event::Dispatch));
    }
}
