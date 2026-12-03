// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Protection rules on facts: facts of what would land that need an
//! approval by a person, and every changed file viewed by a counting
//! approver, and path classes whose changes need an approval by named
//! people or teams. Under the one-maintainer policy, the maintainer's
//! review of the exact head meets them once it viewed every file.

use crate::facts::Facts;
use crate::mr_reviews::{Coverage, Requirement, met, unmet};
use crate::one_maintainer::PolicyReview;
use crate::protections::fact_rule_phrase;

/// Whether `f` has the fact `rule` names.
fn has(f: &Facts, rule: &str) -> bool {
    match rule {
        "outside_scope" => f.outside_scope.as_ref().is_some_and(|v| !v.is_empty()),
        "dependencies" => !f.dependencies.is_empty(),
        "deleted_tests" => !f.deleted_tests.is_empty(),
        "added_binaries" => !f.added_binaries.is_empty(),
        "mode_changes" => !f.mode_changes.is_empty(),
        "hidden_characters" => !f.hidden_characters.is_empty(),
        "secrets" => !f.secrets.is_empty(),
        "bot_sign_offs" => !f.bot_sign_offs.is_empty(),
        _ => false,
    }
}

/// Whether the fact `rule` names couldn't be checked in full on `f`
/// (and wasn't found in what was checked).
fn unchecked(f: &Facts, rule: &str) -> bool {
    f.unchecked.contains(&rule) && !has(f, rule)
}

/// What an unchecked fact is, for "too large to check for …".
fn unchecked_noun(rule: &str) -> &'static str {
    match rule {
        "dependencies" => "dependency changes",
        "deleted_tests" => "deleted tests",
        "added_binaries" => "added binaries",
        "mode_changes" => "file mode changes",
        "hidden_characters" => "hidden characters",
        "secrets" => "secrets",
        "bot_sign_offs" => "bot sign-offs",
        _ => "a fact a rule names",
    }
}

/// "a, b and c".
fn list(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// "Changes dependencies, deletes tests and adds binaries", then "too
/// large to check for secrets" for facts that couldn't be checked.
fn sentence(phrases: &[&str], not_checked: &[&str]) -> String {
    let mut s = list(phrases);
    if !not_checked.is_empty() {
        if !s.is_empty() {
            s.push_str("; ");
        }
        s.push_str("too large to check for ");
        s.push_str(&list(not_checked));
    }
    if let Some(c) = s.get(..1) {
        s.replace_range(..1, &c.to_ascii_uppercase());
    }
    s
}

/// The `facts` requirement for `rules` on `facts`: `None` when none of the
/// rules' facts apply. `people` approve every change being merged; the
/// flag says the one-maintainer policy met it.
pub(crate) fn facts_requirement(
    rules: &[String],
    facts: &Facts,
    people: &[String],
    policy: Option<&PolicyReview>,
) -> Option<(Requirement, bool)> {
    let found: Vec<&str> = rules
        .iter()
        .filter(|r| has(facts, r))
        .map(|r| fact_rule_phrase(r))
        .collect();
    // A fact a limit kept from being checked counts as found: the rule
    // fails closed, and the reason says it wasn't checked.
    let not_checked: Vec<&str> = rules
        .iter()
        .filter(|r| unchecked(facts, r))
        .map(|r| unchecked_noun(r))
        .collect();
    if found.is_empty() && not_checked.is_empty() {
        return None;
    }
    let what = sentence(&found, &not_checked);
    Some(match (people.is_empty(), policy) {
        (false, _) => (
            met(
                "facts",
                format!("{what}; approved by {}.", people.join(", ")),
            ),
            false,
        ),
        (true, Some(p)) if p.complete() => (
            met(
                "facts",
                format!(
                    "{what}; reviewed by {} under the one-maintainer policy with every file viewed.",
                    p.name
                ),
            ),
            true,
        ),
        (true, Some(p)) => (
            unmet(
                "facts",
                format!(
                    "{what}. Under the one-maintainer policy, {}'s review of this revision with every file viewed counts.",
                    p.name
                ),
                "Review every file",
            ),
            false,
        ),
        (true, None) => (
            unmet(
                "facts",
                format!("{what}. Needs an approval by a person."),
                "Ask a person to review",
            ),
            false,
        ),
    })
}

/// The `viewed_files` requirement from the counting approvals' coverage;
/// the flag says the one-maintainer policy met it.
pub(crate) fn viewed_requirement(
    coverage: Option<&Coverage>,
    policy: Option<&PolicyReview>,
) -> (Requirement, bool) {
    if let Some(c) = coverage.filter(|c| !c.approvals.is_empty()) {
        if c.unviewed.is_empty() {
            return (
                met(
                    "viewed_files",
                    "Every changed file was viewed by an approver.",
                ),
                false,
            );
        }
        if !policy.is_some_and(PolicyReview::complete) {
            let mut list: Vec<&str> = c.unviewed.iter().take(10).map(String::as_str).collect();
            let more = c.unviewed.len().saturating_sub(10);
            let tail = if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            };
            let n = c.unviewed.len();
            list.sort_unstable();
            return (
                unmet(
                    "viewed_files",
                    format!(
                        "{n} changed {} viewed by an approver: {}{tail}.",
                        if n == 1 {
                            "file wasn't"
                        } else {
                            "files weren't"
                        },
                        list.join(", ")
                    ),
                    "Ask an approver to view them and approve again",
                ),
                false,
            );
        }
    }
    match policy {
        Some(p) if p.complete() => (
            met(
                "viewed_files",
                format!(
                    "{} viewed every changed file, under the one-maintainer policy.",
                    p.name
                ),
            ),
            true,
        ),
        _ => (
            unmet(
                "viewed_files",
                "Every changed file must be viewed by an approver; no approval counts yet.",
                "Ask a reviewer to view every file and approve",
            ),
            false,
        ),
    }
}

/// Whether a class rule's class is in effect on the default branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClassState {
    Defined,
    /// `.slath/paths.toml` defines it with an error.
    Broken,
    Undefined,
}

/// Unmet, and nothing but a change of the rule or the file helps.
fn blocking(key: &'static str, reason: String, fix: &str) -> Requirement {
    Requirement {
        tone: "blocking",
        ..unmet(key, reason, fix)
    }
}

/// "a, b or c".
fn either(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    }
}

/// One class rule to check: its class, whether the class is in effect,
/// the changed paths in it, the approvers as named in the rule, and the
/// people they stand for (users, and members of teams).
pub(crate) struct ClassCheck<'a> {
    pub class: &'a str,
    pub state: ClassState,
    pub paths: &'a [String],
    pub approvers: &'a [String],
    pub eligible: &'a [String],
}

/// The `path_classes` requirement of one class rule: `None` when the class
/// is in effect and nothing of it changes. A class that isn't in effect
/// fails closed. `people` approve every change being merged; the flag
/// says the one-maintainer policy met it.
pub(crate) fn class_requirement(
    c: &ClassCheck<'_>,
    people: &[String],
    policy: Option<&PolicyReview>,
) -> Option<(Requirement, bool)> {
    let fix_rule = "Define it in .slath/paths.toml, or remove the rule in branch protection";
    match c.state {
        ClassState::Undefined => {
            return Some((
                blocking(
                    "path_classes",
                    format!(
                        "Path class {} isn't defined on the default branch.",
                        c.class
                    ),
                    fix_rule,
                ),
                false,
            ));
        }
        ClassState::Broken => {
            return Some((
                blocking(
                    "path_classes",
                    format!(
                        "Path class {} has errors in .slath/paths.toml on the default branch.",
                        c.class
                    ),
                    "Fix it in .slath/paths.toml, or remove the rule in branch protection",
                ),
                false,
            ));
        }
        ClassState::Defined if c.paths.is_empty() => return None,
        ClassState::Defined => {}
    }
    let approved: Vec<&str> = people
        .iter()
        .filter(|p| c.eligible.contains(p))
        .map(String::as_str)
        .collect();
    if !approved.is_empty() {
        return Some((
            met(
                "path_classes",
                format!("Changes {}; approved by {}.", c.class, approved.join(", ")),
            ),
            false,
        ));
    }
    let mut list: Vec<&str> = c.paths.iter().take(3).map(String::as_str).collect();
    list.sort_unstable();
    let more = c.paths.len().saturating_sub(3);
    let tail = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    let what = format!("Changes {} ({}{tail})", c.class, list.join(", "));
    let who = either(c.approvers);
    Some(match policy.filter(|p| c.eligible.contains(&p.name)) {
        Some(p) if p.complete() => (
            met(
                "path_classes",
                format!(
                    "Changes {}; reviewed by {} under the one-maintainer policy with every file viewed.",
                    c.class, p.name
                ),
            ),
            true,
        ),
        Some(p) => (
            unmet(
                "path_classes",
                format!(
                    "{what}. Under the one-maintainer policy, {}'s review of this revision with every file viewed counts.",
                    p.name
                ),
                "Review every file",
            ),
            false,
        ),
        None => (
            unmet(
                "path_classes",
                format!("{what}. Needs an approval by {who}."),
                &format!("Ask {who} to review"),
            ),
            false,
        ),
    })
}

impl crate::Services {
    /// The `path_classes` requirements of `rules` for what would land, with
    /// the classes as the default branch defines them; the flag says the
    /// one-maintainer policy met one.
    pub(crate) async fn class_requirements(
        &self,
        repo: &slath_db::repos::Repo,
        rules: &[crate::protections::ClassRule],
        facts: &Facts,
        people: &[String],
        policy: Option<&PolicyReview>,
    ) -> crate::error::Result<Vec<(Requirement, bool)>> {
        let classes = self.path_classes(repo.id, &repo.default_branch).await;
        let mut out = Vec::new();
        for rule in rules {
            let state = if classes.is_broken(&rule.class) {
                ClassState::Broken
            } else if classes.get(&rule.class).is_some() {
                ClassState::Defined
            } else {
                ClassState::Undefined
            };
            let paths = facts
                .classes
                .iter()
                .find(|c| c.class == rule.class)
                .map_or(&[][..], |c| c.paths.as_slice());
            if state == ClassState::Defined && paths.is_empty() {
                continue;
            }
            let mut approvers = Vec::new();
            let mut eligible = Vec::new();
            for u in &rule.users {
                if let Some(user) = slath_db::users::get(&self.pool, *u).await? {
                    approvers.push(user.name.clone());
                    eligible.push(user.name);
                }
            }
            for t in &rule.teams {
                if let Some(name) = slath_db::teams::full_name(&self.pool, *t).await? {
                    approvers.push(name);
                    for (_, member) in slath_db::teams::members(&self.pool, *t).await? {
                        eligible.push(member);
                    }
                }
            }
            let check = ClassCheck {
                class: &rule.class,
                state,
                paths,
                approvers: &approvers,
                eligible: &eligible,
            };
            out.extend(class_requirement(&check, people, policy));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::DependencyFact;

    fn deps() -> Facts {
        Facts {
            dependencies: vec![DependencyFact {
                path: "Cargo.lock".into(),
                ecosystem: "cargo",
                packages: true,
                changes: slath_core::facts::PackageChanges::default(),
            }],
            deleted_tests: vec!["tests/a.rs".into()],
            ..Facts::default()
        }
    }

    fn rules(r: &[&str]) -> Vec<String> {
        r.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn only_the_rules_facts_need_a_person() {
        // A fact the rules don't name changes nothing.
        assert!(facts_requirement(&rules(&["secrets"]), &deps(), &[], None).is_none());
        let (r, policy) = facts_requirement(
            &rules(&["dependencies", "deleted_tests", "secrets"]),
            &deps(),
            &[],
            None,
        )
        .unwrap();
        assert_eq!(r.state, "unmet");
        assert!(!policy);
        assert_eq!(
            r.reason,
            "Changes dependencies and deletes tests. Needs an approval by a person."
        );
        let (r, _) =
            facts_requirement(&rules(&["dependencies"]), &deps(), &["bob".into()], None).unwrap();
        assert_eq!(
            (r.state, r.reason.as_str()),
            ("met", "Changes dependencies; approved by bob.")
        );
    }

    #[test]
    fn facts_a_limit_kept_from_being_checked_need_a_person() {
        let mut f = deps();
        f.unchecked = vec!["deleted_tests", "secrets", "added_binaries"];
        // Found facts are named as found; the others as not checked. A
        // rule whose fact wasn't checked applies even when nothing was found.
        let (r, _) = facts_requirement(
            &rules(&["deleted_tests", "secrets", "added_binaries"]),
            &f,
            &[],
            None,
        )
        .unwrap();
        assert_eq!(r.state, "unmet");
        assert_eq!(
            r.reason,
            "Deletes tests; too large to check for secrets and added binaries. \
             Needs an approval by a person."
        );
        f.deleted_tests.clear();
        let (r, _) = facts_requirement(&rules(&["secrets"]), &f, &[], None).unwrap();
        assert_eq!(
            r.reason,
            "Too large to check for secrets. Needs an approval by a person."
        );
        // A rule on a fact that was checked in full still needs it found.
        assert!(facts_requirement(&rules(&["mode_changes"]), &f, &[], None).is_none());
    }

    #[test]
    fn a_class_needs_one_of_its_approvers() {
        let paths = vec!["db/m/2.sql".to_owned()];
        let approvers = vec!["alice".to_owned(), "acme/ops".to_owned()];
        let eligible = vec!["alice".to_owned(), "carol".to_owned()];
        fn check<'a>(
            state: ClassState,
            paths: &'a [String],
            approvers: &'a [String],
            eligible: &'a [String],
        ) -> ClassCheck<'a> {
            ClassCheck {
                class: "migration",
                state,
                paths,
                approvers,
                eligible,
            }
        }
        let c = check(ClassState::Defined, &paths, &approvers, &eligible);
        // Nothing of the class changes: nothing needed.
        assert!(
            class_requirement(
                &check(ClassState::Defined, &[], &approvers, &eligible),
                &[],
                None
            )
            .is_none()
        );
        let (r, _) = class_requirement(&c, &["bob".into()], None).unwrap();
        assert_eq!(
            (r.state, r.reason.as_str()),
            (
                "unmet",
                "Changes migration (db/m/2.sql). Needs an approval by alice or acme/ops."
            )
        );
        assert_eq!(r.fix.as_deref(), Some("Ask alice or acme/ops to review"));
        let (r, _) = class_requirement(&c, &["bob".into(), "carol".into()], None).unwrap();
        assert_eq!(
            (r.state, r.reason.as_str()),
            ("met", "Changes migration; approved by carol.")
        );
        // A class that isn't in effect fails closed, changed or not.
        for state in [ClassState::Undefined, ClassState::Broken] {
            let (r, _) = class_requirement(
                &check(state, &[], &approvers, &eligible),
                &["alice".into()],
                None,
            )
            .unwrap();
            assert_eq!((r.state, r.tone), ("unmet", "blocking"), "{state:?}");
        }
    }

    #[test]
    fn every_file_viewed() {
        let (r, _) = viewed_requirement(None, None);
        assert_eq!(r.state, "unmet");
        let c = Coverage {
            approvals: vec![crate::mr_reviews::ApprovalCoverage {
                reviewer: "bob".into(),
                revision: 1,
                files_viewed: 1,
                files_total: 2,
                hunks: None,
            }],
            unviewed: vec!["b.rs".into()],
            excluded_by_rule: Vec::new(),
        };
        let (r, _) = viewed_requirement(Some(&c), None);
        assert_eq!(
            r.reason,
            "1 changed file wasn't viewed by an approver: b.rs."
        );
        let all = Coverage {
            unviewed: Vec::new(),
            ..c
        };
        assert_eq!(viewed_requirement(Some(&all), None).0.state, "met");
    }
}
