// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Branch protection: managing the rules (repository admins) and what they
//! mean for a push (pre-receive step 4).
//!
//! A rule's pattern is a glob on the short branch name: `*` matches any
//! characters except `/`, `?` one such character. When several rules match
//! a branch, the strictest value of each setting applies.

use slath_core::authz::{Action, Role, Subject};
use slath_core::check_scope::{self, AppliesTo};
use slath_core::ids::UserId;
use slath_db::protections::{NewProtection, Protection};

use crate::Services;
use crate::error::{Result, ServiceError};

/// A status context that must succeed, and whose reports count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequiredCheck {
    pub context: String,
    /// `None`: anyone allowed to report statuses (but never the merge
    /// request's author or their bots).
    pub reporters: Option<Reporters>,
    /// What it applies to; `None`: always required.
    pub applies_to: Option<AppliesTo>,
    /// Whether it may be skipped.
    pub skipped_ok: bool,
    /// Why it's required though its entry limits it: a name the entry
    /// lists isn't in effect on the default branch.
    pub why: Option<String>,
}

/// Stands for Slath's own CI in a list of reporters. It's a reserved name,
/// so no account can have it.
pub const SLATH: &str = "slath";

/// Whose reports of a check count. Nobody's, if it's empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reporters {
    /// Slath's own CI.
    pub slath: bool,
    pub accounts: Vec<UserId>,
}

impl Reporters {
    /// The list as a rule stores it; `None` if it has no entry.
    pub(crate) fn from_stored<'a>(entries: impl IntoIterator<Item = &'a str>) -> Option<Self> {
        let mut entries = entries.into_iter().peekable();
        entries.peek()?;
        let mut out = Self::default();
        for entry in entries {
            if entry == SLATH {
                out.slath = true;
            } else if let Ok(id) = entry.parse::<uuid::Uuid>() {
                out.accounts.push(UserId::from_uuid(id));
            }
        }
        Some(out)
    }

    /// Of two rules about one check, only the reporters on both lists count.
    pub(crate) fn of_both(a: Option<Self>, b: Option<Self>) -> Option<Self> {
        match (a, b) {
            (Some(mut a), Some(b)) => {
                a.slath &= b.slath;
                a.accounts.retain(|u| b.accounts.contains(u));
                Some(a)
            }
            (a, b) => a.or(b),
        }
    }
}

impl RequiredCheck {
    /// Whether the rules let Slath's own CI report this check.
    pub(crate) fn is_for_slath(&self) -> bool {
        self.reporters.as_ref().is_none_or(|r| r.slath)
    }

    /// Whether the rules name this account as a reporter of the check.
    pub(crate) fn names(&self, account: UserId) -> bool {
        let list = self.reporters.as_ref();
        list.is_some_and(|r| r.accounts.contains(&account))
    }
}

/// A path class whose changes need an approval by one of `users` or a
/// member of one of `teams`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ClassRule {
    pub class: String,
    #[serde(default)]
    pub users: Vec<UserId>,
    #[serde(default)]
    pub teams: Vec<uuid::Uuid>,
}

/// Most class rules per protection rule, and approvers per class rule.
pub const MAX_CLASS_RULES: usize = 20;
pub const MAX_CLASS_APPROVERS: usize = 10;

/// A rule's class rules; entries that don't parse are left out (the
/// service writes them, so there are none).
#[must_use]
pub fn class_rules_of(p: &Protection) -> Vec<ClassRule> {
    serde_json::from_value(p.class_rules.clone()).unwrap_or_default()
}

/// A rule's review tiers, with reporters as user IDs; entries that don't
/// parse are left out (the service writes them, so there are none).
#[must_use]
pub fn tiers_of(p: &Protection) -> Vec<slath_core::tiers::Tier> {
    serde_json::from_value(p.tiers.clone()).unwrap_or_default()
}

/// The context of the status that proposes one of a rule's tiers, and its
/// reporters as the rule stores them.
#[must_use]
pub fn proposer_of(p: &Protection) -> Option<(String, Vec<String>)> {
    stored_check(p.proposed_tier.as_ref())
}

/// A context with its reporters as a rule stores them.
fn stored_check(stored: Option<&serde_json::Value>) -> Option<(String, Vec<String>)> {
    #[derive(serde::Deserialize)]
    struct Stored {
        context: String,
        reporters: Vec<String>,
    }
    let stored: Stored = serde_json::from_value(stored?.clone()).ok()?;
    Some((stored.context, stored.reporters))
}

/// The check of [`stored_check`] for those who look at its reports.
fn reported_by((context, reporters): (String, Vec<String>)) -> RequiredCheck {
    RequiredCheck {
        context,
        reporters: Reporters::from_stored(reporters.iter().map(String::as_str)),
        applies_to: None,
        skipped_ok: false,
        why: None,
    }
}

/// The settings that apply to one branch (all matching rules combined).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Effective {
    pub protected: bool,
    pub block_force_push: bool,
    pub block_deletion: bool,
    pub require_mr: bool,
    /// Minimum role for direct pushes; `None` with `protected` means nobody.
    pub push_role: Option<Role>,
    pub nobody: bool,
    /// Merge request requirements (the highest count, any rule's flags).
    pub required_approvals: i32,
    pub dismiss_stale_approvals: bool,
    pub require_resolved_threads: bool,
    pub require_up_to_date: bool,
    /// Only if every matching rule lets bots approve.
    pub bots_count_as_approvers: bool,
    /// Every rule's required contexts; with reporter lists from several
    /// rules, only reporters on all of them.
    pub required_checks: Vec<RequiredCheck>,
    /// Only if every matching rule accepts statuses on the head.
    pub statuses_on_head_ok: bool,
    /// Any rule's: every new revision makes earlier approvals stale.
    pub dismiss_approvals_on_new_revision: bool,
    /// Bots that may merge into and push to the branch: those every
    /// matching rule lists.
    pub bot_mergers: Vec<UserId>,
    /// Any rule's: a bot's merge request marked ready reaches its
    /// reviewers only once the required checks pass on its head.
    pub ready_waits_for_checks: bool,
    /// Every matching rule has the one-maintainer policy.
    pub single_maintainer: bool,
    /// Any rule's facts that need an approval by a person, in the order of
    /// [`FACT_RULES`].
    pub fact_rules: Vec<String>,
    /// Any rule's: every changed file viewed by a counting approver.
    pub require_viewed_files: bool,
    /// Every rule's class rules; each must be met on its own.
    pub class_rules: Vec<ClassRule>,
    /// The review tiers, with reporters as user IDs; empty without tiers.
    pub tiers: Vec<slath_core::tiers::Tier>,
    /// The patterns of the matching rules that define tiers; more than one
    /// blocks merging, as tiers aren't combined.
    pub tier_rules: Vec<String>,
    /// The status that proposes one of them, with who may report it.
    pub proposed_tier: Option<RequiredCheck>,
    /// Any rule's: the owners of every touched area approve.
    pub require_owners: bool,
    /// The team whose members may approve for any owner: only one every
    /// matching rule names.
    pub owners_override: Option<uuid::Uuid>,
    /// Any rule's: changes land through the merge queue, where an entry
    /// may wait this long (in minutes) for its checks.
    pub merge_queue: Option<i32>,
    /// Every matching rule with a queue has lanes: changes to different
    /// projects don't wait for each other there.
    pub merge_queue_lanes: bool,
    /// Every rule's checks whose reported targets make them wait, too.
    pub merge_queue_targets: Vec<RequiredCheck>,
    /// The fewest that a rule with a queue allows to be tested as one
    /// commit; without such a rule it means nothing.
    pub merge_queue_batch: i32,
}

/// The facts a protection rule can make need an approval by a person.
pub const FACT_RULES: [&str; 8] = [
    "outside_scope",
    "dependencies",
    "deleted_tests",
    "added_binaries",
    "mode_changes",
    "hidden_characters",
    "secrets",
    "bot_sign_offs",
];

/// What a merge request with the fact `rule` does, in words ("deletes
/// tests"), for the form, the rules table, and the merge box.
#[must_use]
pub fn fact_rule_phrase(rule: &str) -> &'static str {
    match rule {
        "outside_scope" => "changes files outside its work order's scope",
        "dependencies" => "changes dependencies",
        "deleted_tests" => "deletes tests",
        "added_binaries" => "adds binaries",
        "mode_changes" => "changes file modes",
        "hidden_characters" => "adds hidden characters",
        "secrets" => "adds possible secrets",
        "bot_sign_offs" => "is signed off by a bot",
        _ => "has a fact a rule names",
    }
}

impl Effective {
    /// Whether `subject` is a bot that the protection keeps from merging
    /// into or pushing to the branch.
    #[must_use]
    pub fn denies_bot(&self, subject: &Subject) -> bool {
        match subject {
            Subject::User {
                id,
                kind: slath_core::authz::UserKind::Bot,
                ..
            } => self.protected && !self.bot_mergers.contains(id),
            _ => false,
        }
    }
}

/// Why a bot can't merge or push.
pub const BOT_DENIED: &str =
    "bots can merge into or push to this protected branch only if its protection lists them";

/// The reporter lists of a rule by context, as it stores them.
fn stored_reporters(p: &Protection) -> impl Iterator<Item = (&String, Vec<&str>)> {
    let lists = p.status_reporters.as_object().into_iter().flatten();
    lists.map(|(ctx, list)| {
        let entries = list.as_array().into_iter().flatten();
        (ctx, entries.filter_map(|v| v.as_str()).collect())
    })
}

/// The reporter lists of a rule by context; a context without one is left
/// out.
pub(crate) fn reporters_of(p: &Protection) -> std::collections::HashMap<String, Reporters> {
    stored_reporters(p)
        .filter_map(|(ctx, list)| Some((ctx.clone(), Reporters::from_stored(list)?)))
        .collect()
}

/// What a rule's required contexts apply to: context -> entry; entries
/// that don't parse are left out (the service writes them, so there are
/// none).
#[must_use]
pub fn applies_to_of(p: &Protection) -> std::collections::HashMap<String, AppliesTo> {
    serde_json::from_value(p.status_applies_to.clone()).unwrap_or_default()
}

/// What a rule's required contexts apply to, as the form writes it:
/// context -> its words.
#[must_use]
pub fn applies_to_words(p: &Protection) -> std::collections::HashMap<String, Vec<String>> {
    applies_to_of(p)
        .into_iter()
        .map(|(c, a)| (c, a.words()))
        .collect()
}

/// Glob match of `pattern` on a short branch name.
#[must_use]
pub fn glob_match(pattern: &[u8], name: &[u8]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some((b'*', rest)) => {
            // Try every split that doesn't cross a '/'.
            let mut i = 0;
            loop {
                if glob_match(rest, &name[i..]) {
                    return true;
                }
                if i == name.len() || name[i] == b'/' {
                    return false;
                }
                i += 1;
            }
        }
        Some((b'?', rest)) => {
            matches!(name.split_first(), Some((c, tail)) if *c != b'/' && glob_match(rest, tail))
        }
        Some((p, rest)) => {
            matches!(name.split_first(), Some((c, tail)) if c == p && glob_match(rest, tail))
        }
    }
}

pub(crate) fn push_role(s: &str) -> Option<Role> {
    match s {
        "write" => Some(Role::Write),
        "maintain" => Some(Role::Maintain),
        "admin" => Some(Role::Admin),
        _ => None,
    }
}

/// Combines the rules that match `branch`.
#[must_use]
pub fn effective(rules: &[Protection], branch: &[u8]) -> Effective {
    let mut e = Effective {
        bots_count_as_approvers: true,
        statuses_on_head_ok: true,
        single_maintainer: true,
        merge_queue_lanes: true,
        merge_queue_batch: i32::MAX,
        ..Effective::default()
    };
    let mut bots: Option<Vec<UserId>> = None;
    let mut overrides: Option<Option<uuid::Uuid>> = None;
    for r in rules
        .iter()
        .filter(|r| glob_match(r.pattern.as_bytes(), branch))
    {
        let listed: Vec<UserId> = r
            .bot_merge_allowlist
            .iter()
            .copied()
            .map(UserId::from_uuid)
            .collect();
        bots = Some(match bots {
            None => listed,
            Some(b) => b.into_iter().filter(|u| listed.contains(u)).collect(),
        });
        e.protected = true;
        e.required_approvals = e.required_approvals.max(r.required_approvals);
        e.dismiss_stale_approvals |= r.dismiss_stale_approvals;
        e.require_resolved_threads |= r.require_resolved_threads;
        e.require_up_to_date |= r.require_up_to_date;
        e.bots_count_as_approvers &= r.bots_count_as_approvers;
        e.statuses_on_head_ok &= r.statuses_on_head_ok;
        e.dismiss_approvals_on_new_revision |= r.dismiss_approvals_on_new_revision;
        e.ready_waits_for_checks |= r.ready_waits_for_checks;
        e.single_maintainer &= r.single_maintainer;
        e.require_viewed_files |= r.require_viewed_files;
        e.require_owners |= r.require_owners;
        e.merge_queue = match (e.merge_queue, r.merge_queue_minutes) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if r.merge_queue_minutes.is_some() {
            e.merge_queue_lanes &= r.merge_queue_lanes;
            e.merge_queue_batch = e.merge_queue_batch.min(r.merge_queue_batch.unwrap_or(1));
            let targets = stored_check(r.merge_queue_targets.as_ref()).map(reported_by);
            e.merge_queue_targets.extend(targets);
        }
        overrides = Some(match overrides {
            None => r.owners_override,
            Some(o) => o.filter(|t| r.owners_override == Some(*t)),
        });
        let tiers = tiers_of(r);
        if !tiers.is_empty() {
            e.tier_rules.push(r.pattern.clone());
            if e.tiers.is_empty() {
                e.tiers = tiers;
                e.proposed_tier = proposer_of(r).map(reported_by);
            }
        }
        for c in class_rules_of(r) {
            if !e.class_rules.contains(&c) {
                e.class_rules.push(c);
            }
        }
        for f in &r.fact_rules {
            if !e.fact_rules.contains(f) {
                e.fact_rules.push(f.clone());
            }
        }
        let lists = reporters_of(r);
        let scopes = applies_to_of(r);
        for ctx in &r.required_status_contexts {
            let list = lists.get(ctx).cloned();
            let scope = scopes.get(ctx).filter(|s| !s.is_empty()).cloned();
            let skipped_ok = r.status_skipped_ok.contains(ctx);
            match e.required_checks.iter_mut().find(|c| c.context == *ctx) {
                Some(c) => {
                    c.reporters = Reporters::of_both(c.reporters.take(), list);
                    c.skipped_ok &= skipped_ok;
                    // Always required if one rule says so; else where any
                    // rule says.
                    c.applies_to = match (c.applies_to.take(), scope) {
                        (Some(mut a), Some(b)) => {
                            a.join(&b);
                            Some(a)
                        }
                        _ => None,
                    };
                }
                None => e.required_checks.push(RequiredCheck {
                    context: ctx.clone(),
                    reporters: list,
                    applies_to: scope,
                    skipped_ok,
                    why: None,
                }),
            }
        }
        e.block_force_push |= r.block_force_push;
        e.block_deletion |= r.block_deletion;
        e.require_mr |= r.require_mr;
        match push_role(&r.push_role) {
            Some(role) => e.push_role = Some(e.push_role.map_or(role, |p| p.max(role))),
            None => e.nobody = true,
        }
    }
    e.bot_mergers = bots.unwrap_or_default();
    e.owners_override = overrides.flatten();
    if !e.protected {
        e.bots_count_as_approvers = false;
        e.single_maintainer = false;
    }
    e.required_checks.sort_by(|a, b| a.context.cmp(&b.context));
    e.fact_rules
        .sort_by_key(|f| FACT_RULES.iter().position(|x| x == f));
    e
}

fn check_pattern(p: &str) -> Result<()> {
    if valid_pattern(p) {
        Ok(())
    } else {
        Err(ServiceError::invalid(
            "pattern",
            "invalid",
            "Use a branch name, optionally with * (e.g. main or release/*).",
        ))
    }
}

/// Whether `p` is a valid ref name pattern (branch or tag rules).
pub(crate) fn valid_pattern(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 255
        && !p.starts_with('/')
        && !p.ends_with('/')
        && !p.contains("//")
        && !p.contains("..")
        && p.bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'~' | b'^' | b':' | b'\\' | b'['))
}

/// A rule as the settings form submits it.
pub struct RuleInput {
    pub pattern: String,
    pub block_force_push: bool,
    pub block_deletion: bool,
    pub require_mr: bool,
    pub push_role: String,
    pub required_approvals: i32,
    pub dismiss_stale_approvals: bool,
    pub require_resolved_threads: bool,
    pub require_up_to_date: bool,
    pub bots_count_as_approvers: bool,
    /// Required contexts, each with the names of the users or bots whose
    /// statuses count (empty: anyone allowed) and what it applies to.
    pub required_checks: Vec<CheckInput>,
    pub statuses_on_head_ok: bool,
    pub dismiss_approvals_on_new_revision: bool,
    /// Names of the bots that may merge into and push to matching branches.
    pub bot_merge_allowlist: Vec<String>,
    pub ready_waits_for_checks: bool,
    pub single_maintainer: bool,
    /// Facts that need an approval by a person (names of [`FACT_RULES`]).
    pub fact_rules: Vec<String>,
    pub require_viewed_files: bool,
    /// Path classes, each with the names of the users or `org/team`s
    /// one of whom must approve changes to it.
    pub class_rules: Vec<(String, Vec<String>)>,
    /// Review tiers, most demanding first, with reporters by name.
    pub tiers: Vec<slath_core::tiers::Tier>,
    /// The check whose description names the tier that it proposes. Only
    /// its context and reporters matter.
    pub proposed_tier: Option<CheckInput>,
    /// The owners of every touched area approve.
    pub require_owners: bool,
    /// `org/team` whose members may approve for any owner; empty for none.
    pub owners_override: String,
    /// Changes land through the merge queue, where an entry may wait this
    /// many minutes for its checks.
    pub merge_queue_minutes: Option<i32>,
    /// Changes to different projects don't wait for each other there.
    pub merge_queue_lanes: bool,
    /// The check whose affected targets make them wait, too. Only its
    /// context and reporters matter.
    pub merge_queue_targets: Option<CheckInput>,
    /// When many wait, so many are tested as one commit.
    pub merge_queue_batch: Option<i32>,
}

/// How many entries of a merge queue may be tested as one commit.
const MERGE_QUEUE_BATCH: std::ops::RangeInclusive<i32> = 2..=20;
/// How long an entry of a merge queue may wait for its checks.
pub const MERGE_QUEUE_MINUTES: std::ops::RangeInclusive<i32> = 5..=1440;

/// A required context as the form or the API sends it.
#[derive(Debug, Clone, Default)]
pub struct CheckInput {
    pub context: String,
    /// Names of the users or bots whose statuses count; empty: anyone
    /// allowed.
    pub reporters: Vec<String>,
    /// What it applies to, as the API names it.
    pub applies_to: AppliesTo,
    /// What it applies to, as the form's `when` writes it: names of
    /// projects or path classes of the default branch, and globs.
    pub when: Vec<String>,
    /// Whether `skipped` meets it.
    pub skipped_ok: bool,
}

/// Whether `s` is a valid status context.
#[must_use]
pub fn valid_context(s: &str) -> bool {
    (1..=100).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" ._/:-".contains(&b))
}

impl Services {
    /// The repository's rules (repository admins).
    pub async fn protections(
        &self,
        subject: &Subject,
        ns: &str,
        repo: &str,
    ) -> Result<Vec<Protection>> {
        let a = self
            .repo_access(subject, ns, repo, Action::ProtectionManage)
            .await?;
        Ok(slath_db::protections::list(&self.pool, a.repo.id).await?)
    }

    /// Creates or replaces the rule for a pattern. Audited.
    pub async fn set_protection(
        &self,
        subject: &Subject,
        ns: &str,
        repo: &str,
        r: RuleInput,
    ) -> Result<()> {
        let a = self
            .repo_access(subject, ns, repo, Action::ProtectionManage)
            .await?;
        let pattern = r.pattern.trim();
        check_pattern(pattern)?;
        if !matches!(
            r.push_role.as_str(),
            "write" | "maintain" | "admin" | "nobody"
        ) {
            return Err(ServiceError::invalid(
                "push_role",
                "invalid",
                "Choose who may push.",
            ));
        }
        if r.single_maintainer
            && matches!(
                subject,
                Subject::User {
                    kind: slath_core::authz::UserKind::Bot,
                    ..
                }
            )
        {
            return Err(ServiceError::invalid(
                "single_maintainer",
                "bot",
                "Bots can't turn on the one-maintainer policy.",
            ));
        }
        let mut fact_rules: Vec<String> = Vec::new();
        for f in r
            .fact_rules
            .iter()
            .map(|f| f.trim())
            .filter(|f| !f.is_empty())
        {
            if !FACT_RULES.contains(&f) {
                return Err(ServiceError::invalid(
                    "fact_rules",
                    "invalid",
                    format!(
                        "“{f}” isn't a fact a rule can require: use {}.",
                        FACT_RULES.join(", ")
                    ),
                ));
            }
            if !fact_rules.iter().any(|x| x == f) {
                fact_rules.push(f.to_owned());
            }
        }
        if !(0..=20).contains(&r.required_approvals) {
            return Err(ServiceError::invalid(
                "required_approvals",
                "invalid",
                "Use a number from 0 to 20.",
            ));
        }
        let mut contexts = Vec::new();
        let mut reporters = serde_json::Map::new();
        let mut scopes = serde_json::Map::new();
        let mut skipped_ok = Vec::new();
        for CheckInput {
            context: ctx,
            reporters: names,
            applies_to,
            when,
            skipped_ok: may_skip,
        } in &r.required_checks
        {
            let ctx = ctx.trim();
            if !valid_context(ctx) {
                return Err(ServiceError::invalid(
                    "required_checks",
                    "invalid",
                    format!(
                        "“{ctx}” isn't a status context: use up to 100 letters, digits, spaces, and . _ / : -"
                    ),
                ));
            }
            let mut ids = Vec::new();
            for n in names
                .iter()
                .map(|n| n.trim().trim_start_matches('@'))
                .filter(|n| !n.is_empty())
            {
                let Some(entry) = self.reporter_named(n).await? else {
                    return Err(ServiceError::invalid(
                        "required_checks",
                        "unknown",
                        format!("{n} isn't a user or bot."),
                    ));
                };
                ids.push(serde_json::Value::String(entry));
            }
            if !contexts.iter().any(|c: &String| c == ctx) {
                contexts.push(ctx.to_owned());
                skipped_ok.extend(may_skip.then(|| ctx.to_owned()));
            }
            if !ids.is_empty() {
                reporters.insert(ctx.to_owned(), serde_json::Value::Array(ids));
            }
            let mut scope = applies_to.clone();
            scope.join(&self.resolve_when(&a, when).await?);
            // The form's field, or the API's.
            let field = if when.is_empty() {
                "status_applies_to"
            } else {
                "required_checks"
            };
            scope
                .validate()
                .map_err(|m| ServiceError::invalid(field, "invalid", format!("{ctx}: {m}")))?;
            if !scope.is_empty() {
                scopes.insert(
                    ctx.to_owned(),
                    serde_json::to_value(&scope).map_err(ServiceError::internal)?,
                );
            }
        }
        let reporters = serde_json::Value::Object(reporters);
        let scopes = serde_json::Value::Object(scopes);
        let mut bot_mergers: Vec<uuid::Uuid> = Vec::new();
        for n in r
            .bot_merge_allowlist
            .iter()
            .map(|n| n.trim().trim_start_matches('@'))
            .filter(|n| !n.is_empty())
        {
            let Some(bot) = slath_db::bots::find(&self.pool, n).await? else {
                return Err(ServiceError::invalid(
                    "bot_merge_allowlist",
                    "unknown",
                    format!("{n} isn't a bot."),
                ));
            };
            if !bot_mergers.contains(bot.id.as_uuid()) {
                bot_mergers.push(*bot.id.as_uuid());
            }
        }
        let class_rules = self.check_class_rules(&a, &r.class_rules).await?;
        let class_rules_json =
            serde_json::to_value(&class_rules).map_err(ServiceError::internal)?;
        // A tier needing no approvals lets changes merge without human
        // review: only people may decide that.
        if r.tiers.iter().any(|t| t.approvals == Some(0))
            && matches!(
                subject,
                Subject::User {
                    kind: slath_core::authz::UserKind::Bot,
                    ..
                }
            )
        {
            return Err(ServiceError::invalid(
                "tiers",
                "bot",
                "Bots can't save tiers that need no approvals: they let changes merge without human review.",
            ));
        }
        let tiers = self
            .check_tiers(&r.tiers, u8::try_from(r.required_approvals).unwrap_or(0))
            .await?;
        let tiers_json = serde_json::to_value(&tiers).map_err(ServiceError::internal)?;
        let proposed_tier = match &r.proposed_tier {
            Some(check) => {
                let stored = self.check_reported("proposed_tier", check).await?;
                if tiers.is_empty() {
                    let why = "Add review tiers first: the check proposes one of them.";
                    return Err(ServiceError::invalid("proposed_tier", "needs_tiers", why));
                }
                Some(stored)
            }
            None => None,
        };
        let owners_override = match r.owners_override.trim().trim_start_matches('@') {
            "" => None,
            team => Some(self.repo_team(&a, "owners_override", team).await?),
        };
        if let Some(minutes) = r.merge_queue_minutes {
            let invalid = |code, message: &str| {
                Err(ServiceError::invalid("merge_queue_minutes", code, message))
            };
            if !MERGE_QUEUE_MINUTES.contains(&minutes) {
                return invalid("invalid", "Use between 5 and 1440 minutes.");
            }
            if contexts.is_empty() {
                return invalid(
                    "needs_check",
                    "A merge queue tests changes with the required checks: name at least one.",
                );
            }
        }
        if r.merge_queue_lanes && r.merge_queue_minutes.is_none() {
            let why = "Lanes belong to a merge queue: switch it on.";
            return Err(ServiceError::invalid(
                "merge_queue_lanes",
                "needs_queue",
                why,
            ));
        }
        if let Some(batch) = r.merge_queue_batch {
            let (code, why) = if !MERGE_QUEUE_BATCH.contains(&batch) {
                ("invalid", "Use a number between 2 and 20.")
            } else if r.merge_queue_minutes.is_none() {
                (
                    "needs_queue",
                    "Batches belong to a merge queue: switch it on.",
                )
            } else {
                ("", "")
            };
            if !code.is_empty() {
                return Err(ServiceError::invalid("merge_queue_batch", code, why));
            }
        }
        let merge_queue_targets = match &r.merge_queue_targets {
            Some(check) => {
                let stored = self.check_reported("merge_queue_targets", check).await?;
                if !r.merge_queue_lanes {
                    let why = "Without lanes all changes wait for each other already.";
                    return Err(ServiceError::invalid(
                        "merge_queue_targets",
                        "needs_lanes",
                        why,
                    ));
                }
                Some(stored)
            }
            None => None,
        };
        slath_db::protections::upsert(
            &self.pool,
            a.repo.id,
            &NewProtection {
                pattern,
                block_force_push: r.block_force_push,
                block_deletion: r.block_deletion,
                require_mr: r.require_mr,
                push_role: &r.push_role,
                required_approvals: r.required_approvals,
                dismiss_stale_approvals: r.dismiss_stale_approvals,
                require_resolved_threads: r.require_resolved_threads,
                require_up_to_date: r.require_up_to_date,
                bots_count_as_approvers: r.bots_count_as_approvers,
                required_status_contexts: &contexts,
                statuses_on_head_ok: r.statuses_on_head_ok,
                status_reporters: &reporters,
                status_applies_to: &scopes,
                status_skipped_ok: &skipped_ok,
                dismiss_approvals_on_new_revision: r.dismiss_approvals_on_new_revision,
                bot_merge_allowlist: &bot_mergers,
                ready_waits_for_checks: r.ready_waits_for_checks,
                single_maintainer: r.single_maintainer,
                fact_rules: &fact_rules,
                require_viewed_files: r.require_viewed_files,
                class_rules: &class_rules_json,
                tiers: &tiers_json,
                proposed_tier: proposed_tier.as_ref(),
                require_owners: r.require_owners,
                owners_override,
                merge_queue_minutes: r.merge_queue_minutes,
                merge_queue_lanes: r.merge_queue_lanes,
                merge_queue_targets: merge_queue_targets.as_ref(),
                merge_queue_batch: r.merge_queue_batch,
            },
        )
        .await?;
        self.audit(
            subject,
            "protection.set",
            crate::audit::Target::repo(*a.repo.id.as_uuid()),
            serde_json::json!({
                "pattern": pattern,
                "block_force_push": r.block_force_push,
                "block_deletion": r.block_deletion,
                "require_mr": r.require_mr,
                "push_role": r.push_role,
                "required_approvals": r.required_approvals,
                "dismiss_stale_approvals": r.dismiss_stale_approvals,
                "require_resolved_threads": r.require_resolved_threads,
                "require_up_to_date": r.require_up_to_date,
                "bots_count_as_approvers": r.bots_count_as_approvers,
                "required_status_contexts": contexts,
                "status_reporters": reporters,
                "status_applies_to": scopes,
                "status_skipped_ok": skipped_ok,
                "statuses_on_head_ok": r.statuses_on_head_ok,
                "dismiss_approvals_on_new_revision": r.dismiss_approvals_on_new_revision,
                "bot_merge_allowlist": bot_mergers,
                "ready_waits_for_checks": r.ready_waits_for_checks,
                "single_maintainer": r.single_maintainer,
                "fact_rules": fact_rules,
                "require_viewed_files": r.require_viewed_files,
                "class_rules": class_rules_json,
                "tiers": tiers_json,
                "proposed_tier": proposed_tier,
                "require_owners": r.require_owners,
                "owners_override": owners_override,
                "merge_queue_minutes": r.merge_queue_minutes,
                "merge_queue_lanes": r.merge_queue_lanes,
                "merge_queue_targets": merge_queue_targets,
                "merge_queue_batch": r.merge_queue_batch,
            }),
        )
        .await;
        self.wake_queues_in(a.repo.id).await;
        Ok(())
    }

    /// What the form's `when` words name: a word of the name syntax is a
    /// project or path class of the default branch (both when both have
    /// it), and refused when it's neither; anything else is a glob.
    async fn resolve_when(
        &self,
        a: &crate::repos::RepoAccess,
        words: &[String],
    ) -> Result<AppliesTo> {
        let mut out = AppliesTo::default();
        if words.is_empty() {
            return Ok(out);
        }
        let classes = self.path_classes(a.repo.id, &a.repo.default_branch).await;
        let projects = self.projects_at(a.repo.id, &a.repo.default_branch).await?;
        for w in words.iter().map(|w| w.trim()).filter(|w| !w.is_empty()) {
            match check_scope::word(w) {
                check_scope::Word::Name(n) => {
                    let project = projects.projects.get(n).is_some();
                    let class = classes.get(n).is_some();
                    if !project && !class {
                        return Err(ServiceError::invalid(
                            "required_checks",
                            "unknown",
                            format!(
                                "{n} is neither a project nor a path class on the default branch; for a directory, write {n}/**."
                            ),
                        ));
                    }
                    if project {
                        out.join(&AppliesTo {
                            projects: vec![n.to_owned()],
                            ..AppliesTo::default()
                        });
                    }
                    if class {
                        out.join(&AppliesTo {
                            classes: vec![n.to_owned()],
                            ..AppliesTo::default()
                        });
                    }
                }
                check_scope::Word::Glob(g) => out.join(&AppliesTo {
                    paths: vec![g.to_owned()],
                    ..AppliesTo::default()
                }),
            }
        }
        Ok(out)
    }

    /// Checks the tiers a form or the API sent ([`slath_core::tiers::validate`],
    /// status contexts, and reporters), with reporters as user IDs.
    async fn check_tiers(
        &self,
        input: &[slath_core::tiers::Tier],
        required_approvals: u8,
    ) -> Result<Vec<slath_core::tiers::Tier>> {
        let invalid = |m: String| ServiceError::invalid("tiers", "invalid", m);
        slath_core::tiers::validate(input, required_approvals)
            .map_err(|e| invalid(e.to_string()))?;
        // Stored with `standard` in its place, so evaluation never depends
        // on other rules' approvals.
        let mut out = slath_core::tiers::ordered(input, required_approvals);
        for t in &mut out {
            for ctx in t.reported.iter().chain(t.checks.iter().map(|c| &c.context)) {
                if !valid_context(ctx) {
                    return Err(invalid(format!(
                        "{}: “{ctx}” isn't a status context: use up to 100 letters, digits, spaces, and . _ / : -",
                        t.name
                    )));
                }
            }
            for c in &mut t.checks {
                let mut ids = Vec::new();
                for n in c.reporters.iter().map(|n| n.trim().trim_start_matches('@')) {
                    match self.reporter_named(n).await? {
                        Some(entry) => ids.push(entry),
                        None => return Err(invalid(format!("{n} isn't a user or bot."))),
                    }
                }
                c.reporters = ids;
            }
        }
        Ok(out)
    }

    /// Checks a status whose reports say more than whether it passed, and
    /// gives it as the rule stores it.
    async fn check_reported(
        &self,
        field: &'static str,
        input: &CheckInput,
    ) -> Result<serde_json::Value> {
        let invalid = |code, m: String| ServiceError::invalid(field, code, m);
        let context = input.context.trim();
        if !valid_context(context) {
            let why =
                "isn't a status context: use up to 100 letters, digits, spaces, and . _ / : -";
            return Err(invalid("invalid", format!("“{context}” {why}")));
        }
        let mut reporters = Vec::new();
        for name in &input.reporters {
            let name = name.trim().trim_start_matches('@');
            match self.reporter_named(name).await? {
                Some(entry) => reporters.push(entry),
                None => return Err(invalid("unknown", format!("{name} isn't a user or bot."))),
            }
        }
        Ok(serde_json::json!({"context": context, "reporters": reporters}))
    }

    /// What proposes one of a rule's tiers, with reporters by name.
    pub async fn proposer_names(&self, p: &Protection) -> Result<Option<(String, Vec<String>)>> {
        self.check_names(p.proposed_tier.as_ref()).await
    }

    /// What reports the affected targets for the lanes of a rule's merge
    /// queue, with reporters by name.
    pub async fn queue_target_names(
        &self,
        p: &Protection,
    ) -> Result<Option<(String, Vec<String>)>> {
        self.check_names(p.merge_queue_targets.as_ref()).await
    }

    async fn check_names(
        &self,
        stored: Option<&serde_json::Value>,
    ) -> Result<Option<(String, Vec<String>)>> {
        let Some((context, stored)) = stored_check(stored) else {
            return Ok(None);
        };
        let names = self.names_of_reporters(stored.iter().map(String::as_str));
        Ok(Some((context, names.await?)))
    }

    /// A rule's override team as `org/team`, if it names one that exists.
    pub async fn owners_override_name(&self, p: &Protection) -> Result<Option<String>> {
        Ok(match p.owners_override {
            Some(t) => slath_db::teams::full_name(&self.pool, t).await?,
            None => None,
        })
    }

    /// A rule's tiers with reporters by name.
    pub async fn tier_names(&self, p: &Protection) -> Result<Vec<slath_core::tiers::Tier>> {
        let mut out = tiers_of(p);
        for t in &mut out {
            for c in &mut t.checks {
                let list = c.reporters.iter().map(String::as_str);
                c.reporters = self.names_of_reporters(list).await?;
            }
        }
        Ok(out)
    }

    /// A rule's reporter lists with user names instead of IDs.
    pub async fn reporter_names(
        &self,
        p: &Protection,
    ) -> Result<std::collections::BTreeMap<String, Vec<String>>> {
        let mut out = std::collections::BTreeMap::new();
        for (ctx, list) in stored_reporters(p) {
            out.insert(ctx.clone(), self.names_of_reporters(list).await?);
        }
        Ok(out)
    }

    /// How a rule stores the reporter with this name: an account by its ID.
    /// `None` if nobody has the name.
    async fn reporter_named(&self, name: &str) -> Result<Option<String>> {
        if name.eq_ignore_ascii_case(SLATH) {
            return Ok(Some(SLATH.to_owned()));
        }
        let found = slath_db::orgs::resolve_namespace(&self.pool, name).await?;
        Ok(match found {
            Some((_, _, slath_db::orgs::NamespaceKind::User(u))) => Some(u.to_string()),
            _ => None,
        })
    }

    /// The names of the reporters that a rule stores.
    async fn names_of_reporters(
        &self,
        stored: impl IntoIterator<Item = &str>,
    ) -> Result<Vec<String>> {
        let mut names = Vec::new();
        for entry in stored {
            if entry == SLATH {
                names.push(SLATH.to_owned());
            } else if let Ok(id) = entry.parse::<uuid::Uuid>() {
                let user = slath_db::users::get(&self.pool, UserId::from_uuid(id)).await?;
                names.extend(user.map(|u| u.name));
            }
        }
        Ok(names)
    }

    /// Checks the class rules a form or the API sent: class names, and
    /// approvers who are people or teams of the repository's organization.
    /// Blank rows are dropped. The class needn't exist yet: it may come
    /// with a merge request.
    async fn check_class_rules(
        &self,
        a: &crate::repos::RepoAccess,
        input: &[(String, Vec<String>)],
    ) -> Result<Vec<ClassRule>> {
        let invalid = |m: String| ServiceError::invalid("class_rules", "invalid", m);
        let mut out: Vec<ClassRule> = Vec::new();
        for (class, names) in input {
            let class = class.trim();
            let names: Vec<&str> = names
                .iter()
                .map(|n| n.trim().trim_start_matches('@'))
                .filter(|n| !n.is_empty())
                .collect();
            if class.is_empty() && names.is_empty() {
                continue;
            }
            if let Some(why) = slath_core::path_classes::invalid_name(class) {
                return Err(invalid(format!("The path class “{class}” {why}.")));
            }
            if names.is_empty() {
                return Err(invalid(format!(
                    "Name who must approve changes in {class}."
                )));
            }
            if names.len() > MAX_CLASS_APPROVERS {
                return Err(invalid(format!(
                    "Name at most {MAX_CLASS_APPROVERS} approvers for {class}."
                )));
            }
            let rule = match out.iter().position(|c| c.class == class) {
                Some(i) => &mut out[i],
                None => {
                    out.push(ClassRule {
                        class: class.to_owned(),
                        users: Vec::new(),
                        teams: Vec::new(),
                    });
                    out.last_mut()
                        .ok_or_else(|| ServiceError::internal("pushed"))?
                }
            };
            for n in names {
                if n.contains('/') {
                    let t = self.repo_team(a, "class_rules", n).await?;
                    if !rule.teams.contains(&t) {
                        rule.teams.push(t);
                    }
                    continue;
                }
                match slath_db::users::get_by_name(&self.pool, n).await? {
                    Some(u) if u.kind != slath_core::authz::UserKind::Bot => {
                        if !rule.users.contains(&u.id) {
                            rule.users.push(u.id);
                        }
                    }
                    Some(_) => {
                        return Err(invalid(format!(
                            "{n} is a bot; only people's approvals count for a path class."
                        )));
                    }
                    None => return Err(invalid(format!("{n} isn't a user."))),
                }
            }
        }
        if out.len() > MAX_CLASS_RULES {
            return Err(invalid(format!(
                "Use at most {MAX_CLASS_RULES} path classes per rule."
            )));
        }
        Ok(out)
    }

    /// A rule's class rules with the names of their users and teams
    /// (`org/team`), users first.
    pub async fn class_rule_names(&self, p: &Protection) -> Result<Vec<(String, Vec<String>)>> {
        let mut out = Vec::new();
        for c in class_rules_of(p) {
            let mut names = Vec::new();
            for u in &c.users {
                if let Some(user) = slath_db::users::get(&self.pool, *u).await? {
                    names.push(user.name);
                }
            }
            for t in &c.teams {
                if let Some(name) = slath_db::teams::full_name(&self.pool, *t).await? {
                    names.push(name);
                }
            }
            out.push((c.class, names));
        }
        Ok(out)
    }

    /// The names of the bots a rule lets merge.
    pub async fn bot_merger_names(&self, p: &Protection) -> Result<Vec<String>> {
        let mut names = Vec::new();
        for id in &p.bot_merge_allowlist {
            if let Some(u) = slath_db::users::get(&self.pool, UserId::from_uuid(*id)).await? {
                names.push(u.name);
            }
        }
        names.sort();
        Ok(names)
    }

    /// Removes a rule. Audited.
    pub async fn delete_protection(
        &self,
        subject: &Subject,
        ns: &str,
        repo: &str,
        id: uuid::Uuid,
    ) -> Result<()> {
        let a = self
            .repo_access(subject, ns, repo, Action::ProtectionManage)
            .await?;
        if !slath_db::protections::delete(&self.pool, a.repo.id, id).await? {
            return Err(ServiceError::NotFound);
        }
        self.audit(
            subject,
            "protection.delete",
            crate::audit::Target::repo(*a.repo.id.as_uuid()),
            serde_json::json!({"id": id}),
        )
        .await;
        self.wake_queues_in(a.repo.id).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        for (p, n, want) in [
            ("main", "main", true),
            ("main", "mainline", false),
            ("release/*", "release/1.0", true),
            ("release/*", "release/1.0/hotfix", false),
            ("release/*", "release/", true),
            ("*", "feature", true),
            ("*", "feature/x", false),
            ("*/*", "feature/x", true),
            ("v?", "v1", true),
            ("v?", "v10", false),
            ("v?", "v/", false),
            ("*-stable", "1.0-stable", true),
        ] {
            assert_eq!(glob_match(p.as_bytes(), n.as_bytes()), want, "{p} {n}");
        }
    }

    fn rule(pattern: &str, force: bool, del: bool, mr: bool, role: &str) -> Protection {
        Protection {
            id: uuid::Uuid::nil(),
            pattern: pattern.to_owned(),
            block_force_push: force,
            block_deletion: del,
            require_mr: mr,
            push_role: role.to_owned(),
            required_approvals: 1,
            dismiss_stale_approvals: true,
            require_resolved_threads: false,
            require_up_to_date: false,
            bots_count_as_approvers: false,
            required_status_contexts: Vec::new(),
            statuses_on_head_ok: true,
            status_reporters: serde_json::json!({}),
            status_applies_to: serde_json::json!({}),
            status_skipped_ok: Vec::new(),
            dismiss_approvals_on_new_revision: false,
            bot_merge_allowlist: Vec::new(),
            ready_waits_for_checks: true,
            merge_queue_minutes: None,
            merge_queue_lanes: false,
            merge_queue_targets: None,
            merge_queue_batch: None,
            single_maintainer: false,
            fact_rules: Vec::new(),
            require_viewed_files: false,
            class_rules: serde_json::json!([]),
            tiers: serde_json::json!([]),
            proposed_tier: None,
            require_owners: false,
            owners_override: None,
            created_at: time::OffsetDateTime::UNIX_EPOCH,
        }
    }

    #[test]
    fn bots_merge_only_where_every_rule_lists_them() {
        let (b1, b2) = (uuid::Uuid::from_u128(1), uuid::Uuid::from_u128(2));
        let mut a = rule("main", false, false, false, "write");
        a.bot_merge_allowlist = vec![b1, b2];
        let mut b = rule("*", false, false, false, "write");
        b.bot_merge_allowlist = vec![b2];
        let bot = |id| Subject::User {
            id: UserId::from_uuid(id),
            kind: slath_core::authz::UserKind::Bot,
            state: slath_core::authz::UserState::Active,
            is_site_admin: false,
            credential: slath_core::authz::Credential::Session,
        };
        let e = effective(&[a.clone(), b], b"main");
        assert!(e.denies_bot(&bot(b1)));
        assert!(!e.denies_bot(&bot(b2)));
        assert!(!effective(&[a.clone()], b"main").denies_bot(&bot(b1)));
        // Unprotected branches and people are never affected.
        assert!(!effective(&[a], b"dev").denies_bot(&bot(b1)));
        let person = Subject::User {
            id: UserId::from_uuid(b1),
            kind: slath_core::authz::UserKind::Human,
            state: slath_core::authz::UserState::Active,
            is_site_admin: false,
            credential: slath_core::authz::Credential::Session,
        };
        assert!(
            !effective(&[rule("main", false, false, false, "write")], b"main").denies_bot(&person)
        );
    }

    #[test]
    fn strictest_rule_wins() {
        let rules = vec![
            rule("main", false, true, false, "write"),
            rule("*", true, false, false, "maintain"),
            rule("release/*", false, false, true, "nobody"),
        ];
        let m = effective(&rules, b"main");
        assert!(m.protected && m.block_force_push && m.block_deletion && !m.require_mr);
        assert_eq!(m.push_role, Some(Role::Maintain));
        let r = effective(&rules, b"release/1");
        assert!(r.nobody && r.require_mr);
        assert!(!effective(&rules, b"feature/x").protected);
    }

    #[test]
    fn merge_request_settings_combine_strictest() {
        let mut a = rule("main", false, false, false, "write");
        a.required_approvals = 2;
        a.bots_count_as_approvers = true;
        let mut b = rule("*", false, false, false, "write");
        b.required_approvals = 1;
        b.dismiss_stale_approvals = false;
        b.require_up_to_date = true;
        let e = effective(&[a.clone(), b], b"main");
        assert_eq!(e.required_approvals, 2);
        assert!(e.dismiss_stale_approvals && e.require_up_to_date);
        // Bots count only if every matching rule says so.
        assert!(!e.bots_count_as_approvers);
        assert!(effective(&[a], b"main").bots_count_as_approvers);
        // Unprotected branches require nothing.
        let none = effective(&[], b"main");
        assert_eq!(
            (none.required_approvals, none.bots_count_as_approvers),
            (0, false)
        );
    }

    #[test]
    fn conditional_checks_combine_where_any_rule_applies() {
        let scoped = |pattern: &str, ctx: &str, entry: serde_json::Value| {
            let mut r = rule(pattern, false, false, false, "write");
            r.required_status_contexts = vec![ctx.to_owned()];
            r.status_applies_to = serde_json::json!({ ctx: entry });
            r
        };
        let web = scoped("main", "ci/web", serde_json::json!({"projects": ["web"]}));
        let docs = scoped("*", "ci/web", serde_json::json!({"paths": ["docs/**"]}));
        let e = effective(&[web.clone(), docs], b"main");
        assert_eq!(
            e.required_checks[0].applies_to,
            Some(AppliesTo {
                projects: vec!["web".into()],
                paths: vec!["docs/**".into()],
                ..AppliesTo::default()
            })
        );
        // One rule requiring it without an entry: always required.
        let mut always = rule("*", false, false, false, "write");
        always.required_status_contexts = vec!["ci/web".into()];
        assert_eq!(
            effective(&[web, always], b"main").required_checks[0].applies_to,
            None
        );
    }

    #[test]
    fn patterns() {
        for ok in ["main", "release/*", "v?.*", "feature/**"] {
            assert!(check_pattern(ok).is_ok(), "{ok}");
        }
        for bad in ["", "/main", "main/", "a//b", "a..b", "a b", "a[b]", "a:b"] {
            assert!(check_pattern(bad).is_err(), "{bad}");
        }
    }
}
