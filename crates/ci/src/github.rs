// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The context `github` of a run: what expressions can read about what
//! started it, named as on GitHub.

use slath_workflow::expr::{Object, Value};
use slath_workflow::trigger::Activity;

/// The repository a run belongs to, and who started it.
#[derive(Debug, Clone, Copy)]
pub struct Place<'a> {
    /// Where the instance is, without a slash at the end.
    pub server: &'a str,
    pub owner: &'a str,
    pub repository: &'a str,
    /// It stays when the repository is renamed.
    pub id: &'a str,
    pub default_branch: &'a str,
    /// Who did it, if that's known.
    pub actor: &'a str,
}

impl Place<'_> {
    fn repository(&self) -> Value {
        let full_name = format!("{}/{}", self.owner, self.repository);
        object([
            ("name", self.repository.into()),
            ("full_name", full_name.as_str().into()),
            ("owner", login(self.owner)),
            ("default_branch", self.default_branch.into()),
        ])
    }

    /// A commit as an event tells about it.
    fn commit(&self, commit: &str, head: Option<Head<'_>>) -> Value {
        let Some(head) = head else {
            return Value::Null;
        };
        let Place {
            server,
            owner,
            repository,
            ..
        } = self;
        let author = [
            ("name", head.author_name.into()),
            ("email", head.author_email.into()),
        ];
        object([
            ("id", commit.into()),
            ("message", head.message.into()),
            ("timestamp", head.time.into()),
            (
                "url",
                format!("{server}/{owner}/{repository}/commit/{commit}").into(),
            ),
            ("author", object(author)),
        ])
    }

    /// What every event has.
    fn context(&self, event_name: &str, event: Value) -> Object {
        let full_name = format!("{}/{}", self.owner, self.repository);
        [
            ("event_name", event_name.into()),
            ("event", event),
            ("repository", full_name.as_str().into()),
            ("repository_id", self.id.into()),
            ("repository_owner", self.owner.into()),
            ("actor", self.actor.into()),
            ("triggering_actor", self.actor.into()),
            ("server_url", self.server.into()),
            ("api_url", format!("{}/api/v1", self.server).into()),
        ]
        .into_iter()
        .collect()
    }
}

/// A push of one branch or tag.
#[derive(Debug, Clone, Copy)]
pub struct Push<'a> {
    pub place: Place<'a>,
    /// `refs/heads/…` or `refs/tags/…`.
    pub full_ref: &'a str,
    /// The object before and after it; all zeros for a new one.
    pub before: &'a str,
    pub after: &'a str,
    /// The commit that `after` is or points to.
    pub commit: &'a str,
    /// What that commit says, if it can be read.
    pub head: Option<Head<'a>>,
}

/// The newest commit of an event. Whoever wrote it chose all of this, so
/// scripts can't contain it, like anything else of an event.
#[derive(Debug, Clone, Copy)]
pub struct Head<'a> {
    pub message: &'a str,
    /// In ISO 8601.
    pub time: &'a str,
    pub author_name: &'a str,
    pub author_email: &'a str,
}

impl Push<'_> {
    /// What's the same for all workflows that the push starts.
    pub fn context(&self) -> Object {
        let event = object([
            ("ref", self.full_ref.into()),
            ("before", self.before.into()),
            ("after", self.after.into()),
            ("created", self.before.bytes().all(|b| b == b'0').into()),
            ("deleted", false.into()),
            ("head_commit", self.place.commit(self.commit, self.head)),
            ("repository", self.place.repository()),
            ("pusher", object([("name", self.place.actor.into())])),
            ("sender", login(self.place.actor)),
        ]);
        let mut context = self.place.context("push", event);
        set_ref(&mut context, self.full_ref, self.commit);
        context
    }
}

/// A commit that the merge queue has built, and that lands if its checks
/// pass.
#[derive(Debug, Clone, Copy)]
pub struct MergeGroup<'a> {
    pub place: Place<'a>,
    pub commit: &'a str,
    /// The merge request whose changes are the newest in it.
    pub number: i32,
    /// The branch that it goes into, without `refs/heads/`.
    pub target: &'a str,
    /// The commit that it builds on: the branch's, or that of the change
    /// ahead in the queue.
    pub base: &'a str,
    pub head: Option<Head<'a>>,
}

impl MergeGroup<'_> {
    pub fn context(&self) -> Object {
        let full_ref = queued_ref(self.number);
        let group = object([
            ("head_sha", self.commit.into()),
            ("head_ref", full_ref.as_str().into()),
            ("base_sha", self.base.into()),
            ("base_ref", format!("refs/heads/{}", self.target).into()),
            ("head_commit", self.place.commit(self.commit, self.head)),
        ]);
        let event = object([
            ("action", "checks_requested".into()),
            ("merge_group", group),
            ("repository", self.place.repository()),
            ("sender", login(self.place.actor)),
        ]);
        let mut context = self.place.context("merge_group", event);
        set_ref(&mut context, &full_ref, self.commit);
        context
    }
}

/// Somebody who starts a workflow by hand.
#[derive(Debug, Clone, Copy)]
pub struct Dispatch<'a> {
    pub place: Place<'a>,
    /// `refs/heads/…` or `refs/tags/…`.
    pub full_ref: &'a str,
    pub commit: &'a str,
    /// The path of its file.
    pub workflow: &'a str,
    /// Its inputs, typed. The event has them as text.
    pub inputs: &'a Object,
}

impl Dispatch<'_> {
    pub fn context(&self) -> Object {
        let inputs = self.inputs.iter();
        let inputs: Object = inputs
            .map(|(name, value)| (name, Value::from(&*value.to_text())))
            .collect();
        let event = object([
            ("ref", self.full_ref.into()),
            ("workflow", self.workflow.into()),
            ("inputs", inputs.into()),
            ("repository", self.place.repository()),
            ("sender", login(self.place.actor)),
        ]);
        let mut context = self.place.context("workflow_dispatch", event);
        set_ref(&mut context, self.full_ref, self.commit);
        context
    }
}

/// The time that a workflow has in `on.schedule` has come. Nobody did it, so
/// there's no `sender`.
#[derive(Debug, Clone, Copy)]
pub struct Scheduled<'a> {
    pub place: Place<'a>,
    /// The default branch.
    pub full_ref: &'a str,
    pub commit: &'a str,
    /// The path of its file.
    pub workflow: &'a str,
    pub cron: &'a str,
}

impl Scheduled<'_> {
    pub fn context(&self) -> Object {
        let event = object([
            ("schedule", self.cron.into()),
            ("workflow", self.workflow.into()),
            ("repository", self.place.repository()),
        ]);
        let mut context = self.place.context("schedule", event);
        set_ref(&mut context, self.full_ref, self.commit);
        context
    }
}

/// The branch or tag that runs, for events that aren't of a merge request.
fn set_ref(context: &mut Object, full_ref: &str, commit: &str) {
    let (kind, name) = match full_ref.strip_prefix("refs/tags/") {
        Some(name) => ("tag", name),
        None => {
            let name = full_ref.strip_prefix("refs/heads/");
            ("branch", name.unwrap_or(full_ref))
        }
    };
    context.set("sha", commit.into());
    context.set("ref", full_ref.into());
    context.set("ref_name", name.into());
    context.set("ref_type", kind.into());
    // Only merge requests have them.
    context.set("head_ref", "".into());
    context.set("base_ref", "".into());
}

/// One side of a merge request.
#[derive(Debug, Clone, Copy)]
pub struct Side<'a> {
    /// Without `refs/heads/`.
    pub branch: &'a str,
    pub commit: &'a str,
    /// `owner/name`; empty if the fork is gone.
    pub repository: &'a str,
}

impl Side<'_> {
    fn value(&self) -> Value {
        object([
            ("ref", self.branch.into()),
            ("sha", self.commit.into()),
            ("repo", object([("full_name", self.repository.into())])),
        ])
    }
}

/// Something that happened to a merge request.
#[derive(Debug, Clone, Copy)]
pub struct MergeRequest<'a> {
    pub place: Place<'a>,
    pub activity: Activity,
    pub number: i32,
    pub title: &'a str,
    pub author: &'a str,
    pub is_draft: bool,
    pub is_merged: bool,
    /// Where the changes come from. Its commit is the one that runs.
    pub head: Side<'a>,
    /// Where they go.
    pub base: Side<'a>,
}

impl MergeRequest<'_> {
    /// What's the same for all workflows that it starts. GitHub runs a
    /// test merge; here it's the head itself.
    pub fn context(&self) -> Object {
        let number = f64::from(self.number);
        let is_open = self.activity != Activity::Closed;
        let request = object([
            ("number", number.into()),
            ("title", self.title.into()),
            ("state", if is_open { "open" } else { "closed" }.into()),
            ("draft", self.is_draft.into()),
            ("merged", self.is_merged.into()),
            ("user", login(self.author)),
            ("head", self.head.value()),
            ("base", self.base.value()),
        ]);
        let event = object([
            ("action", self.activity.name().into()),
            ("number", number.into()),
            ("pull_request", request),
            ("repository", self.place.repository()),
            ("sender", login(self.place.actor)),
        ]);
        let mut context = self.place.context("pull_request", event);
        context.set("sha", self.head.commit.into());
        context.set("ref", head_ref(self.number).as_str().into());
        context.set("ref_name", format!("{}/head", self.number).into());
        context.set("ref_type", "branch".into());
        context.set("head_ref", self.head.branch.into());
        context.set("base_ref", self.base.branch.into());
        context
    }
}

/// The ref under which the head of a merge request can be fetched.
pub fn head_ref(number: i32) -> String {
    format!("refs/merge-requests/{number}/head")
}

/// The ref under which what the merge queue tests for a merge request can
/// be fetched.
pub fn queued_ref(number: i32) -> String {
    format!("refs/merge-requests/{number}/queued")
}

/// Adds what's known once the run exists.
pub fn of_run(context: &mut Object, workflow: &str, id: &str, (number, attempt): (i32, i32)) {
    context.set("workflow", workflow.into());
    context.set("run_id", id.into());
    context.set("run_number", number.to_string().into());
    context.set("run_attempt", attempt.to_string().into());
}

fn login(name: &str) -> Value {
    object([("login", name.into())])
}

fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    entries.into_iter().collect::<Object>().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLACE: Place<'static> = Place {
        server: "https://slath.example",
        owner: "acme",
        repository: "app",
        id: "17",
        default_branch: "main",
        actor: "alice",
    };

    /// The value at a path, as text.
    fn read(context: &Object, path: &str) -> String {
        let mut value = Value::from(context.clone());
        for key in path.split('.') {
            value = match &value {
                Value::Object(object) => object.get(key).cloned().unwrap_or(Value::Null),
                _ => Value::Null,
            };
        }
        value.to_text().to_string()
    }

    #[test]
    fn conf_ci_10_a_push_looks_as_on_github() {
        let push = Push {
            place: PLACE,
            full_ref: "refs/heads/feature/x",
            before: "0000",
            after: "abcd",
            commit: "abcd",
            head: Some(Head {
                message: "Add x\n\nIt was missing.",
                time: "2026-12-26T10:00:00+01:00",
                author_name: "Alice",
                author_email: "alice@example.com",
            }),
        };
        let mut context = push.context();
        of_run(&mut context, "CI", "id", (7, 1));
        for (path, expected) in [
            ("event_name", "push"),
            ("sha", "abcd"),
            ("ref_name", "feature/x"),
            ("ref_type", "branch"),
            ("repository", "acme/app"),
            ("repository_id", "17"),
            ("api_url", "https://slath.example/api/v1"),
            ("event.created", "true"),
            ("event.head_commit.id", "abcd"),
            ("event.head_commit.message", "Add x\n\nIt was missing."),
            ("event.head_commit.timestamp", "2026-12-26T10:00:00+01:00"),
            (
                "event.head_commit.url",
                "https://slath.example/acme/app/commit/abcd",
            ),
            ("event.head_commit.author.email", "alice@example.com"),
            ("event.repository.owner.login", "acme"),
            ("event.repository.default_branch", "main"),
            ("run_number", "7"),
            ("workflow", "CI"),
        ] {
            assert_eq!(read(&context, path), expected, "{path}");
        }
        let tag = Push {
            full_ref: "refs/tags/v1",
            head: None,
            ..push
        };
        assert_eq!(read(&tag.context(), "ref_type"), "tag");
        assert_eq!(read(&tag.context(), "event.head_commit.message"), "");
    }

    #[test]
    fn conf_ci_10_a_change_in_the_merge_queue_looks_as_on_github() {
        let group = MergeGroup {
            place: PLACE,
            commit: "abcd",
            number: 42,
            target: "main",
            base: "0123",
            head: Some(Head {
                message: "Merge !42: Add x",
                time: "2026-12-27T10:00:00+01:00",
                author_name: "Alice",
                author_email: "alice@example.com",
            }),
        };
        let context = group.context();
        for (path, expected) in [
            ("event_name", "merge_group"),
            ("sha", "abcd"),
            ("ref", "refs/merge-requests/42/queued"),
            ("ref_type", "branch"),
            ("base_ref", ""),
            ("event.action", "checks_requested"),
            ("event.merge_group.head_sha", "abcd"),
            (
                "event.merge_group.head_ref",
                "refs/merge-requests/42/queued",
            ),
            ("event.merge_group.base_sha", "0123"),
            ("event.merge_group.base_ref", "refs/heads/main"),
            ("event.merge_group.head_commit.message", "Merge !42: Add x"),
            ("event.sender.login", "alice"),
        ] {
            assert_eq!(read(&context, path), expected, "{path}");
        }
    }

    #[test]
    fn conf_ci_10_a_start_by_hand_looks_as_on_github() {
        let inputs: Object = [("Dry", true.into()), ("count", 3.0.into())]
            .into_iter()
            .collect();
        let dispatch = Dispatch {
            place: PLACE,
            full_ref: "refs/tags/v1",
            commit: "abcd",
            workflow: ".slath/workflows/release.yml",
            inputs: &inputs,
        };
        let context = dispatch.context();
        for (path, expected) in [
            ("event_name", "workflow_dispatch"),
            ("sha", "abcd"),
            ("ref_name", "v1"),
            ("ref_type", "tag"),
            ("actor", "alice"),
            ("event.workflow", ".slath/workflows/release.yml"),
            ("event.inputs.Dry", "true"),
            ("event.inputs.count", "3"),
        ] {
            assert_eq!(read(&context, path), expected, "{path}");
        }
        let given = Value::from(context).to_json();
        assert!(
            given.contains(r#""Dry": "true""#),
            "text, as on GitHub: {given}"
        );
    }

    #[test]
    fn conf_ci_10_a_merge_request_looks_as_on_github() {
        let request = MergeRequest {
            place: PLACE,
            activity: Activity::Synchronize,
            number: 42,
            title: "Add x",
            author: "bob",
            is_draft: true,
            is_merged: false,
            head: Side {
                branch: "feature/x",
                commit: "abcd",
                repository: "bob/app",
            },
            base: Side {
                branch: "main",
                commit: "0123",
                repository: "acme/app",
            },
        };
        let context = request.context();
        for (path, expected) in [
            ("event_name", "pull_request"),
            ("sha", "abcd"),
            ("ref", "refs/merge-requests/42/head"),
            ("ref_name", "42/head"),
            ("head_ref", "feature/x"),
            ("base_ref", "main"),
            ("actor", "alice"),
            ("repository", "acme/app"),
            ("event.action", "synchronize"),
            ("event.number", "42"),
            ("event.pull_request.title", "Add x"),
            ("event.pull_request.state", "open"),
            ("event.pull_request.draft", "true"),
            ("event.pull_request.user.login", "bob"),
            ("event.pull_request.head.sha", "abcd"),
            ("event.pull_request.head.repo.full_name", "bob/app"),
            ("event.pull_request.base.ref", "main"),
        ] {
            assert_eq!(read(&context, path), expected, "{path}");
        }
        let merged = MergeRequest {
            activity: Activity::Closed,
            is_merged: true,
            ..request
        };
        let context = merged.context();
        assert_eq!(read(&context, "event.pull_request.state"), "closed");
        assert_eq!(read(&context, "event.pull_request.merged"), "true");
    }
}
