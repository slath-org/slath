// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The context `github` of a run: what expressions can read about what
//! started it, named as on GitHub.

use slath_workflow::expr::{Object, Value};

/// A push of one branch or tag.
#[derive(Debug, Clone, Copy)]
pub struct Push<'a> {
    /// Where the instance is, without a slash at the end.
    pub server: &'a str,
    pub owner: &'a str,
    pub repository: &'a str,
    pub default_branch: &'a str,
    /// `refs/heads/…` or `refs/tags/…`.
    pub full_ref: &'a str,
    /// The object before and after it; all zeros for a new one.
    pub before: &'a str,
    pub after: &'a str,
    /// The commit that `after` is or points to.
    pub commit: &'a str,
    /// Who pushed, if that's known.
    pub actor: &'a str,
}

impl Push<'_> {
    /// What's the same for all workflows that the push starts.
    pub fn context(&self) -> Object {
        let (kind, name) = match self.full_ref.strip_prefix("refs/tags/") {
            Some(name) => ("tag", name),
            None => {
                let name = self.full_ref.strip_prefix("refs/heads/");
                ("branch", name.unwrap_or(self.full_ref))
            }
        };
        let full_name = format!("{}/{}", self.owner, self.repository);
        let login = |name: &str| object([("login", name.into())]);
        let repository = object([
            ("name", self.repository.into()),
            ("full_name", full_name.as_str().into()),
            ("owner", login(self.owner)),
            ("default_branch", self.default_branch.into()),
        ]);
        let event = object([
            ("ref", self.full_ref.into()),
            ("before", self.before.into()),
            ("after", self.after.into()),
            ("created", self.before.bytes().all(|b| b == b'0').into()),
            ("deleted", false.into()),
            ("repository", repository),
            ("pusher", object([("name", self.actor.into())])),
            ("sender", login(self.actor)),
        ]);
        [
            ("event_name", "push".into()),
            ("event", event),
            ("sha", self.commit.into()),
            ("ref", self.full_ref.into()),
            ("ref_name", name.into()),
            ("ref_type", kind.into()),
            // Only merge requests have them.
            ("head_ref", "".into()),
            ("base_ref", "".into()),
            ("repository", full_name.as_str().into()),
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

/// Adds what's known once the run exists.
pub fn of_run(context: &mut Object, workflow: &str, id: &str, number: i32) {
    context.set("workflow", workflow.into());
    context.set("run_id", id.into());
    context.set("run_number", f64::from(number).into());
    context.set("run_attempt", 1.0.into());
}

fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    entries.into_iter().collect::<Object>().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conf_ci_10_a_push_looks_as_on_github() {
        let push = Push {
            server: "https://slath.example",
            owner: "acme",
            repository: "app",
            default_branch: "main",
            full_ref: "refs/heads/feature/x",
            before: "0000",
            after: "abcd",
            commit: "abcd",
            actor: "alice",
        };
        let mut context = push.context();
        of_run(&mut context, "CI", "id", 7);
        let read = |path: &str| {
            let mut value = Value::from(context.clone());
            for key in path.split('.') {
                value = match &value {
                    Value::Object(object) => object.get(key).cloned().unwrap_or(Value::Null),
                    _ => Value::Null,
                };
            }
            value.to_text().to_string()
        };
        for (path, expected) in [
            ("ref_name", "feature/x"),
            ("ref_type", "branch"),
            ("repository", "acme/app"),
            ("api_url", "https://slath.example/api/v1"),
            ("event.created", "true"),
            ("event.repository.owner.login", "acme"),
            ("event.repository.default_branch", "main"),
            ("run_number", "7"),
            ("workflow", "CI"),
        ] {
            assert_eq!(read(path), expected, "{path}");
        }
        let tag = Push {
            full_ref: "refs/tags/v1",
            ..push
        };
        context = tag.context();
        let kind = context.get("ref_type").map(Value::to_text);
        assert_eq!(kind.as_deref(), Some("tag"));
    }
}
