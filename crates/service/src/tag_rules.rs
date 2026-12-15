// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Tag rules: who may create the tags matching a pattern, and who may move
//! or delete them. Moving or deleting is one right: both take a published
//! version back. When nobody may, matching tags are immutable.
//!
//! Every rule that matches a tag applies, and each must allow the update.
//! A tag no rule matches keeps the defaults: anyone with push permission
//! creates it, the maintain role moves or deletes it. Every writer of tags
//! asks [`denial`]; today that's the push pipeline (Git and jj alike).

use slath_core::authz::{Action, Role, Subject};
use slath_db::tag_rules::TagRule;

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::protections::{glob_match, push_role, valid_pattern};

/// Most teams a rule names.
pub const MAX_TEAMS: usize = 10;

/// What an update does to a tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagAct {
    Create,
    /// Move or delete.
    Change,
}

/// The first matching rule that refuses `act` on `tag` (its short name)
/// to someone with `role` who is a member of the teams `member_of`.
#[must_use]
pub fn denial<'a>(
    rules: &'a [TagRule],
    tag: &[u8],
    act: TagAct,
    role: Option<Role>,
    member_of: &[uuid::Uuid],
) -> Option<&'a TagRule> {
    rules
        .iter()
        .filter(|r| glob_match(r.pattern.as_bytes(), tag))
        .find(|r| {
            let min = match act {
                TagAct::Create => &r.create_role,
                TagAct::Change => &r.change_role,
            };
            let Some(min) = push_role(min) else {
                // `nobody`: no role and no team.
                return true;
            };
            let by_role = role.is_some_and(|have| have >= min);
            let by_team = r.teams.iter().any(|t| member_of.contains(t));
            !(by_role || by_team)
        })
}

/// Why `rule` refuses `act`, for `remote:` lines; `teams` are its teams by
/// name.
#[must_use]
pub fn refusal(rule: &TagRule, act: TagAct, teams: &[String]) -> String {
    let (min, verb) = match act {
        TagAct::Create => (rule.create_role.as_str(), "create"),
        TagAct::Change => (rule.change_role.as_str(), "move or delete"),
    };
    let p = &rule.pattern;
    if min == "nobody" {
        return match act {
            TagAct::Change => format!(
                "the tag rule {p} makes matching tags immutable: they can't be moved or deleted"
            ),
            TagAct::Create => format!("the tag rule {p} lets nobody create matching tags"),
        };
    }
    let mut who = match min {
        "admin" => "admins".to_owned(),
        "maintain" => "maintainers and admins".to_owned(),
        _ => "people with push permission".to_owned(),
    };
    if !teams.is_empty() {
        who.push_str(" and members of ");
        who.push_str(&teams.join(", "));
    }
    format!("the tag rule {p} lets only {who} {verb} matching tags")
}

/// Which tags a tag list shows: those whose short name starts with a
/// prefix, of a project.
#[derive(Debug, Clone, Default)]
pub struct TagFilter {
    pub prefix: String,
    /// The project's name and root.
    pub project: Option<(String, String)>,
}

impl TagFilter {
    #[must_use]
    pub fn keeps(&self, tag: &str) -> bool {
        tag.starts_with(&self.prefix)
            && self
                .project
                .as_ref()
                .is_none_or(|(name, root)| of_project(tag, name, root))
    }
}

/// Whether `tag` names a release of the project `name` with root `root`:
/// `web@1.2.0`, `web/v1.2.0`, `web-v1.2.0`, or Go's `apps/web/v1.2.0`.
#[must_use]
pub fn of_project(tag: &str, name: &str, root: &str) -> bool {
    let after = |p: &str| tag.strip_prefix(p).filter(|rest| !rest.is_empty());
    after(&format!("{name}@")).is_some()
        || after(&format!("{name}/")).is_some()
        || after(&format!("{name}-v")).is_some()
        || after(&format!("{root}/")).is_some()
}

/// A rule as the settings form or the API sends it.
#[derive(Debug, Clone, Default)]
pub struct TagRuleInput {
    pub pattern: String,
    pub create_role: String,
    pub change_role: String,
    /// `org/team` names.
    pub teams: Vec<String>,
}

/// A rule with its teams by name (`org/team`).
#[derive(Debug, Clone)]
pub struct TagRuleView {
    pub rule: TagRule,
    pub teams: Vec<String>,
}

impl TagRuleView {
    #[must_use]
    pub fn immutable(&self) -> bool {
        self.rule.change_role == "nobody"
    }
}

impl Services {
    /// The repository's tag rules (repository admins).
    pub async fn tag_rules(
        &self,
        subject: &Subject,
        ns: &str,
        repo: &str,
    ) -> Result<Vec<TagRuleView>> {
        let a = self
            .repo_access(subject, ns, repo, Action::ProtectionManage)
            .await?;
        let rules = slath_db::tag_rules::list(&self.pool, a.repo.id).await?;
        let mut out = Vec::with_capacity(rules.len());
        for rule in rules {
            let teams = self.team_names(&rule.teams).await?;
            out.push(TagRuleView { rule, teams });
        }
        Ok(out)
    }

    pub(crate) async fn team_names(&self, ids: &[uuid::Uuid]) -> Result<Vec<String>> {
        let mut names = Vec::with_capacity(ids.len());
        for t in ids {
            if let Some(n) = slath_db::teams::full_name(&self.pool, *t).await? {
                names.push(n);
            }
        }
        names.sort();
        Ok(names)
    }

    /// Creates or replaces the rule for a pattern. Audited.
    pub async fn set_tag_rule(
        &self,
        subject: &Subject,
        ns: &str,
        repo: &str,
        r: TagRuleInput,
    ) -> Result<uuid::Uuid> {
        let a = self
            .repo_access(subject, ns, repo, Action::ProtectionManage)
            .await?;
        let pattern = r.pattern.trim();
        if !valid_pattern(pattern) {
            return Err(ServiceError::invalid(
                "pattern",
                "invalid",
                "Use a tag name, optionally with * (e.g. v* or web@*).",
            ));
        }
        if !matches!(
            r.create_role.as_str(),
            "write" | "maintain" | "admin" | "nobody"
        ) {
            return Err(ServiceError::invalid(
                "create_role",
                "invalid",
                "Choose who may create matching tags.",
            ));
        }
        if !matches!(r.change_role.as_str(), "maintain" | "admin" | "nobody") {
            return Err(ServiceError::invalid(
                "change_role",
                "invalid",
                "Choose who may move or delete matching tags.",
            ));
        }
        let names: Vec<&str> = r
            .teams
            .iter()
            .map(|t| t.trim().trim_start_matches('@'))
            .filter(|t| !t.is_empty())
            .collect();
        if names.len() > MAX_TEAMS {
            return Err(ServiceError::invalid(
                "teams",
                "too_many",
                format!("Name at most {MAX_TEAMS} teams."),
            ));
        }
        let mut teams = Vec::with_capacity(names.len());
        for name in names {
            let t = self.repo_team(&a, "teams", name).await?;
            if !teams.contains(&t) {
                teams.push(t);
            }
        }
        let id = slath_db::tag_rules::upsert(
            &self.pool,
            a.repo.id,
            pattern,
            &r.create_role,
            &r.change_role,
            &teams,
        )
        .await?;
        self.audit(
            subject,
            "tag_rule.set",
            crate::audit::Target::repo(*a.repo.id.as_uuid()),
            serde_json::json!({
                "pattern": pattern,
                "create_role": r.create_role,
                "change_role": r.change_role,
                "teams": teams,
            }),
        )
        .await;
        Ok(id)
    }

    /// The filter for a readable repository's tag list; an unknown
    /// project is invalid (`project`).
    pub async fn tag_filter(
        &self,
        a: &crate::repos::RepoAccess,
        prefix: Option<&str>,
        project: Option<&str>,
    ) -> Result<TagFilter> {
        let project = match project.map(str::trim).filter(|p| !p.is_empty()) {
            None => None,
            Some(name) => {
                let loaded = self.projects_of(&a.repo).await?;
                let p = loaded
                    .projects
                    .projects()
                    .iter()
                    .find(|p| p.name == name)
                    .ok_or_else(|| {
                        ServiceError::invalid(
                            "project",
                            "unknown",
                            format!("{name} isn't a project of this repository."),
                        )
                    })?;
                Some((p.name.clone(), p.root.clone()))
            }
        };
        Ok(TagFilter {
            prefix: prefix.unwrap_or_default().to_owned(),
            project,
        })
    }

    /// Removes a rule. Audited.
    pub async fn delete_tag_rule(
        &self,
        subject: &Subject,
        ns: &str,
        repo: &str,
        id: uuid::Uuid,
    ) -> Result<()> {
        let a = self
            .repo_access(subject, ns, repo, Action::ProtectionManage)
            .await?;
        if !slath_db::tag_rules::delete(&self.pool, a.repo.id, id).await? {
            return Err(ServiceError::NotFound);
        }
        self.audit(
            subject,
            "tag_rule.delete",
            crate::audit::Target::repo(*a.repo.id.as_uuid()),
            serde_json::json!({"id": id}),
        )
        .await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(pattern: &str, create: &str, change: &str, teams: &[uuid::Uuid]) -> TagRule {
        TagRule {
            id: uuid::Uuid::nil(),
            pattern: pattern.to_owned(),
            create_role: create.to_owned(),
            change_role: change.to_owned(),
            teams: teams.to_vec(),
            created_at: time::OffsetDateTime::UNIX_EPOCH,
        }
    }

    #[test]
    fn project_tags_follow_the_usual_conventions() {
        for tag in ["web@1.2.0", "web/v1.2.0", "web-v1.2.0", "apps/web/v1.2.0"] {
            assert!(of_project(tag, "web", "apps/web"), "{tag}");
        }
        for tag in [
            "web@",
            "webapp@1.0",
            "web-1.0",
            "apps/webby/v1",
            "v1.0",
            "api@1.0",
        ] {
            assert!(!of_project(tag, "web", "apps/web"), "{tag}");
        }
        let f = TagFilter {
            prefix: "web@2".to_owned(),
            project: Some(("web".to_owned(), "apps/web".to_owned())),
        };
        assert!(f.keeps("web@2.0"));
        assert!(!f.keeps("web@1.0"));
        assert!(TagFilter::default().keeps("anything"));
    }

    #[test]
    fn roles_and_teams_allow_what_the_rule_names() {
        let release = uuid::Uuid::from_u128(1);
        let rules = [rule("web@*", "admin", "admin", &[release])];
        let deny = |tag: &str, act, role, teams: &[uuid::Uuid]| {
            denial(&rules, tag.as_bytes(), act, role, teams).map(|r| r.pattern.clone())
        };
        let w = Some(Role::Write);
        assert_eq!(
            deny("web@1.0", TagAct::Create, w, &[]).as_deref(),
            Some("web@*")
        );
        assert_eq!(deny("web@1.0", TagAct::Create, w, &[release]), None);
        assert_eq!(
            deny("web@1.0", TagAct::Change, Some(Role::Admin), &[]),
            None
        );
        assert_eq!(deny("api@1.0", TagAct::Create, w, &[]), None);
        // `*` stays within a path segment.
        assert_eq!(deny("web@1/x", TagAct::Create, w, &[]), None);
    }

    #[test]
    fn immutable_tags_refuse_everyone() {
        let team = uuid::Uuid::from_u128(1);
        let rules = [rule("v*", "write", "nobody", &[team])];
        for role in [Role::Write, Role::Maintain, Role::Admin] {
            assert!(denial(&rules, b"v1.0", TagAct::Change, Some(role), &[team]).is_some());
            assert!(denial(&rules, b"v1.0", TagAct::Create, Some(role), &[]).is_none());
        }
        assert_eq!(
            refusal(&rules[0], TagAct::Change, &[]),
            "the tag rule v* makes matching tags immutable: they can't be moved or deleted"
        );
    }

    #[test]
    fn every_matching_rule_must_allow() {
        let rules = [
            rule("v*", "write", "maintain", &[]),
            rule("v1.*", "admin", "admin", &[]),
        ];
        let m = Some(Role::Maintain);
        assert!(denial(&rules, b"v2.0", TagAct::Create, m, &[]).is_none());
        let r = denial(&rules, b"v1.0", TagAct::Create, m, &[]);
        assert_eq!(r.map(|r| r.pattern.as_str()), Some("v1.*"));
        assert_eq!(
            refusal(&rules[1], TagAct::Create, &["acme/release".to_owned()]),
            "the tag rule v1.* lets only admins and members of acme/release create matching tags"
        );
        assert_eq!(
            refusal(&rules[0], TagAct::Change, &[]),
            "the tag rule v* lets only maintainers and admins move or delete matching tags"
        );
    }
}
