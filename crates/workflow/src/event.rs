// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Which workflows an event starts.

use crate::pattern::Filter;
use crate::trigger::{Activity, Triggers};

/// Something that happened in a repository. Times on a schedule aren't
/// here, since each belongs to one workflow already.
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
    /// Somebody starts a run by hand.
    Dispatch,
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
    fn pass(self, filter: Option<&Filter>) -> bool {
        match (self, filter) {
            (_, None) | (Self::Unknown, _) => true,
            (Self::Known(files), Some(filter)) => files.iter().any(|file| filter.allows(file)),
        }
    }
}

fn passes(name: &str, filter: Option<&Filter>) -> bool {
    filter.is_none_or(|filter| filter.allows(name))
}

impl Triggers {
    /// Whether the event starts the workflow.
    pub fn start_on(&self, event: &Event<'_>) -> bool {
        match *event {
            Event::PushedBranch { name, files } => self.push.as_ref().is_some_and(|push| {
                let only_tags = push.branches.is_none() && push.tags.is_some();
                !only_tags
                    && passes(name, push.branches.as_ref())
                    && files.pass(push.paths.as_ref())
            }),
            Event::PushedTag { name } => self.push.as_ref().is_some_and(|push| {
                let only_branches = push.tags.is_none() && push.branches.is_some();
                !only_branches && passes(name, push.tags.as_ref())
            }),
            Event::MergeRequest {
                activity,
                target,
                files,
            } => self.merge_request.as_ref().is_some_and(|on| {
                on.activities.contains(&activity)
                    && passes(target, on.branches.as_ref())
                    && files.pass(on.paths.as_ref())
            }),
            Event::Dispatch => self.dispatch.is_some(),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{Options, parse};

    fn starts(on: &str, event: Event<'_>) -> bool {
        let text = format!("on: {on}\njobs: {{a: {{runs-on: x, steps: [{{run: x}}]}}}}\n");
        let parsed = parse(&text, &Options::default());
        assert!(parsed.workflow.is_some(), "{on}: {:?}", parsed.problems);
        parsed.workflow.unwrap().on.start_on(&event)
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

    #[test]
    fn only_a_workflow_that_says_so_is_started_by_hand() {
        assert!(starts("workflow_dispatch", Event::Dispatch));
        assert!(!starts("[push, pull_request]", Event::Dispatch));
    }
}
