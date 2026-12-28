// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The review tiers of a merge request: the tier of each change of what
//! would land, from its own diff, its commit's statuses, and the merge
//! request's author, and what the tiers change in the requirements. The
//! merge request's tier is the most demanding of its changes'. Nothing is
//! stored: the same trees give the same tiers, whoever made them.

use std::collections::{BTreeSet, HashMap};

use slath_core::authz::UserKind;
use slath_core::origin::Origin;
use slath_core::tiers::{self, Reason, Selected, Signals, Tier};
use slath_db::merge_requests::MergeRequest;
use slath_db::statuses::Status;
use slath_git::ObjectId;

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::facts::Facts;
use crate::mr_reviews::{Requirement, met};
use crate::protections::{Effective, Reporters, RequiredCheck};

/// The tier of one change (or of a revision reviewed as a whole).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ChangeTier {
    /// Its display ID, short; `None` for a revision reviewed as a whole.
    pub change: Option<String>,
    pub tier: String,
    pub reasons: Vec<Reason>,
}

/// The tiers of what would land.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Outcome {
    /// The merge request's tier: the most demanding of its changes'.
    pub name: String,
    /// The conditions that chose it, over the changes in it.
    pub reasons: Vec<Reason>,
    pub changes: Vec<ChangeTier>,
    /// Every tier of the protection by name, the most demanding first,
    /// for pages that draw where this one stands; not in the API.
    #[serde(skip)]
    pub ladder: Vec<String>,
}

/// What the tiers make of a merge request's requirements.
pub(crate) struct Applied {
    pub outcome: Option<Outcome>,
    /// The tier that a check proposes. It's only recorded.
    pub proposed: Option<String>,
    /// The protection with the tiers' checks and viewed files added, and
    /// the most approvals any change needs.
    pub eff: Effective,
    /// Approvals each change needs, by change ID (`None`: the revision as
    /// a whole); changes not listed need the protection's.
    pub needed: HashMap<Option<uuid::Uuid>, usize>,
    /// The approvals of a full review, which are the protection's own, if a
    /// tier asks for fewer.
    pub below_full: Option<usize>,
    /// Whether each change needs its owners' approvals, by change ID;
    /// changes not listed follow the protection.
    pub owners: HashMap<Option<uuid::Uuid>, bool>,
    /// The bot-made changes whose tier needs the accountable person's
    /// review, by change ID.
    pub accountable: HashMap<Option<uuid::Uuid>, bool>,
    /// The tiers made people's changes need an approval in place of the
    /// accountable person's review.
    pub person_made: Vec<String>,
    /// The `tier` requirement; `None` without tiers.
    pub requirement: Option<Requirement>,
}

impl Applied {
    /// Whether the change `id` needs its owners' approvals.
    pub fn needs_owners(&self, id: Option<uuid::Uuid>) -> bool {
        self.eff.protected
            && self
                .owners
                .get(&id)
                .copied()
                .unwrap_or(self.eff.require_owners)
    }

    /// The approvals the change `id` needs.
    pub fn needed(&self, id: Option<uuid::Uuid>) -> usize {
        self.needed
            .get(&id)
            .copied()
            .unwrap_or_else(|| usize::try_from(self.eff.required_approvals).unwrap_or(0))
    }
}

/// What gets a tier: a change version (its ID, short display ID, parent,
/// and commit), or a revision reviewed as a whole (its merge base and
/// head).
pub(crate) struct Unit {
    pub id: Option<uuid::Uuid>,
    pub label: Option<String>,
    pub base: Option<ObjectId>,
    pub head: ObjectId,
}

/// The facts of `f` that tiers name, those a limit kept from being
/// checked included.
fn fact_names(f: &Facts) -> BTreeSet<String> {
    let unchecked = |n: &str| f.unchecked.contains(&n);
    let mut out = BTreeSet::new();
    let mut add = |name: &str, has: bool| {
        if has || unchecked(name) {
            out.insert(name.to_owned());
        }
    };
    add("sensitive_paths", !f.sensitive_paths.is_empty());
    add(
        "outside_scope",
        f.outside_scope.as_ref().is_some_and(|o| !o.is_empty()),
    );
    add("dependencies", !f.dependencies.is_empty());
    add("deleted_tests", !f.deleted_tests.is_empty());
    add("added_binaries", !f.added_binaries.is_empty());
    add("mode_changes", !f.mode_changes.is_empty());
    add("hidden_characters", !f.hidden_characters.is_empty());
    add("secrets", !f.secrets.is_empty());
    add("bot_sign_offs", !f.bot_sign_offs.is_empty());
    out
}

/// Each changed path's classes.
fn path_classes(f: &Facts) -> Vec<BTreeSet<String>> {
    f.paths
        .iter()
        .map(|p| {
            f.classes
                .iter()
                .filter(|c| c.paths.contains(p))
                .map(|c| c.class.clone())
                .collect()
        })
        .collect()
}

/// "a", "a and b", "a, b and c".
fn and(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn phrase(reasons: &[Reason]) -> String {
    and(&reasons.iter().map(tiers::describe).collect::<Vec<_>>())
}

/// Why a tier without people didn't apply.
fn passed_over_phrase(why: &str) -> &'static str {
    match why {
        "sensitive_paths" => "it changes sensitive paths",
        "outside_scope" => "it changes files outside its work order's scope",
        _ => "it adds hidden characters",
    }
}

fn blocking(reason: String, fix: &str) -> Requirement {
    Requirement {
        key: "tier",
        state: "unmet",
        tone: "blocking",
        reason,
        fix: Some(fix.to_owned()),
    }
}

/// The `tier` requirement's reason for `selected` (one per unit, with
/// its label).
fn reason(units: &[(Option<String>, Selected)], top: &Selected) -> String {
    let mine: Vec<&(Option<String>, Selected)> =
        units.iter().filter(|(_, s)| s.rank == top.rank).collect();
    let mut others: Vec<&str> = units
        .iter()
        .filter(|(_, s)| s.rank != top.rank)
        .map(|(_, s)| s.name.as_str())
        .collect();
    others.sort_unstable();
    others.dedup();
    let rest = if others.is_empty() {
        String::new()
    } else {
        format!("; the other changes: {}", others.join(", "))
    };
    if top.name == tiers::STANDARD {
        let passed = mine.iter().find_map(|(_, s)| s.passed_over.as_ref());
        return match passed {
            Some((name, why)) => format!(
                "Review tier: standard; {name} would apply, but {}{rest}.",
                passed_over_phrase(why)
            ),
            None => format!("Review tier: standard; no other tier's conditions hold{rest}."),
        };
    }
    let why: Vec<String> = match mine.as_slice() {
        [(None, s)] => vec![format!("it {}", phrase(&s.reasons))],
        _ if units.len() == 1 => vec![format!("it {}", phrase(&mine[0].1.reasons))],
        _ => mine
            .iter()
            .map(|(l, s)| format!("{} {}", l.as_deref().unwrap_or(""), phrase(&s.reasons)))
            .collect(),
    };
    format!("Review tier: {}, as {}{rest}.", top.name, why.join("; "))
}

/// Adds `checks` to `eff`'s required checks; reporter lists of the same
/// context keep only the reporters on both.
fn add_checks(eff: &mut Effective, checks: &[tiers::Check]) {
    for c in checks {
        let list = Reporters::from_stored(c.reporters.iter().map(String::as_str));
        match eff
            .required_checks
            .iter_mut()
            .find(|x| x.context == c.context)
        {
            Some(x) => {
                x.reporters = Reporters::of_both(x.reporters.take(), list);
                // The tier requires it, whatever the protection limits it
                // to, and it has to run.
                x.applies_to = None;
                x.skipped_ok = false;
            }
            None => eff.required_checks.push(RequiredCheck {
                context: c.context.clone(),
                reporters: list,
                applies_to: None,
                skipped_ok: false,
                why: None,
            }),
        }
    }
    eff.required_checks
        .sort_by(|a, b| a.context.cmp(&b.context));
}

impl Services {
    /// The kinds of `m`'s author, for `by`.
    async fn author_kinds(&self, m: &MergeRequest) -> Result<BTreeSet<String>> {
        let mut out = BTreeSet::new();
        let Some(author) = m.author_id else {
            return Ok(out);
        };
        let bot = slath_db::users::get(&self.pool, author)
            .await?
            .is_some_and(|u| u.kind == UserKind::Bot);
        out.insert(if bot { "bot" } else { "person" }.to_owned());
        if self
            .order_of_mr(m)
            .await?
            .is_some_and(|o| o.bot_id == author)
        {
            out.insert("work_order".to_owned());
        }
        if m.origin == Origin::OutsideContributor {
            out.insert("outside_contributor".to_owned());
        }
        if !slath_db::merge_requests::author_has_merged(&self.pool, m.repo_id, author).await? {
            out.insert("first_time_contributor".to_owned());
        }
        Ok(out)
    }

    /// The contexts of `wanted` whose latest counting status on `commit`
    /// is a failure or an error, counting as a required check of that
    /// context would.
    async fn failing(
        &self,
        m: &MergeRequest,
        eff: &Effective,
        commit: &str,
        wanted: &BTreeSet<&str>,
    ) -> Result<BTreeSet<String>> {
        let mut out = BTreeSet::new();
        if wanted.is_empty() {
            return Ok(out);
        }
        let all = slath_db::statuses::for_commit(&self.pool, m.repo_id, commit).await?;
        for ctx in wanted {
            let check = eff
                .required_checks
                .iter()
                .find(|c| c.context == *ctx)
                .cloned()
                .unwrap_or_else(|| RequiredCheck {
                    context: (*ctx).to_owned(),
                    reporters: None,
                    applies_to: None,
                    skipped_ok: false,
                    why: None,
                });
            let latest = self.latest_counting(m, &check, &all).await?;
            if latest.is_some_and(|s| matches!(s.state.as_str(), "failure" | "error")) {
                out.insert((*ctx).to_owned());
            }
        }
        Ok(out)
    }

    /// The latest status that counts as a report of `check`.
    pub(crate) async fn latest_counting<'a>(
        &self,
        m: &MergeRequest,
        check: &RequiredCheck,
        all: &'a [Status],
    ) -> Result<Option<&'a Status>> {
        for s in crate::statuses::candidates(all, check) {
            if self.not_counting(m, check, s).await?.is_none() {
                return Ok(Some(s));
            }
        }
        Ok(None)
    }

    /// The tier that the protection's proposing check names in its
    /// description for the head of `lands`, if there's one with that name.
    async fn proposed_tier(
        &self,
        m: &MergeRequest,
        eff: &Effective,
        lands: &MergeRequest,
        list: &[Tier],
    ) -> Result<Option<String>> {
        let (Some(check), Some(head)) = (&eff.proposed_tier, &lands.head_oid) else {
            return Ok(None);
        };
        let all = slath_db::statuses::for_commit(&self.pool, m.repo_id, head).await?;
        let latest = self.latest_counting(m, check, &all).await?;
        let latest = latest.filter(|s| s.state == "success");
        let named = latest.and_then(|s| s.description.as_deref()).map(str::trim);
        let tier = list.iter().find(|t| Some(t.name.as_str()) == named);
        Ok(tier.map(|t| t.name.clone()))
    }

    /// What gets a tier or owners when `lands` (`m`, or a prefix's top)
    /// lands with the first `upto` changes: each change of the prefix, or
    /// the revision as a whole.
    pub(crate) async fn landing_units(
        &self,
        m: &MergeRequest,
        lands: &MergeRequest,
        upto: Option<usize>,
    ) -> Result<Vec<Unit>> {
        let mut units: Vec<Unit> = Vec::new();
        let mut order = self.change_order(m).await?;
        if let Some(n) = upto {
            order.truncate(n.max(1));
        }
        let parse = |s: &str| ObjectId::parse(s).map_err(ServiceError::internal);
        if order.is_empty() {
            let Some(rev) = slath_db::merge_requests::revisions(&self.pool, m.id)
                .await?
                .pop()
            else {
                return Ok(units);
            };
            let base = rev.merge_base_oid.as_deref().map(parse).transpose()?;
            let head = parse(lands.head_oid.as_deref().unwrap_or(&rev.head_oid))?;
            units.push(Unit {
                id: None,
                label: None,
                base,
                head,
            });
        } else {
            let versions: Vec<_> = slath_db::mr_changes::versions(&self.pool, m.id)
                .await?
                .into_iter()
                .filter(|v| v.revision_seq == m.revisions)
                .collect();
            let labels: HashMap<uuid::Uuid, String> =
                slath_db::mr_changes::changes(&self.pool, m.id)
                    .await?
                    .into_iter()
                    .map(|c| (c.id, c.display_id.chars().take(8).collect()))
                    .collect();
            for id in &order {
                let Some(v) = versions.iter().find(|v| v.change_id == Some(*id)) else {
                    continue;
                };
                units.push(Unit {
                    id: Some(*id),
                    label: labels.get(id).cloned(),
                    base: v.parent_oid.as_deref().map(parse).transpose()?,
                    head: parse(&v.commit_oid)?,
                });
            }
        }
        Ok(units)
    }

    /// What the tiers of `eff` make of `m`'s requirements when `lands`
    /// (`m`, or a prefix's top) lands with the first `upto` changes.
    pub(crate) async fn apply_tiers(
        &self,
        repo: &slath_db::repos::Repo,
        m: &MergeRequest,
        lands: &MergeRequest,
        eff: &Effective,
        upto: Option<usize>,
    ) -> Result<Applied> {
        let mut applied = Applied {
            outcome: None,
            proposed: None,
            eff: eff.clone(),
            needed: HashMap::new(),
            below_full: None,
            owners: HashMap::new(),
            accountable: HashMap::new(),
            person_made: Vec::new(),
            requirement: None,
        };
        if !eff.protected || eff.tiers.is_empty() {
            return Ok(applied);
        }
        if eff.tier_rules.len() > 1 {
            applied.requirement = Some(blocking(
                format!(
                    "Several protection rules for {} define tiers: {}.",
                    m.target_branch,
                    eff.tier_rules.join(", ")
                ),
                "Keep tiers in one rule in branch protection",
            ));
            return Ok(applied);
        }
        // Stored with `standard` in place: the count doesn't matter here.
        let list = tiers::ordered(&eff.tiers, 0);
        // Classes the tiers name must be in effect: fail closed otherwise.
        let classes = self.path_classes(repo.id, &repo.default_branch).await;
        for t in &list {
            for c in t.classes() {
                let state = if classes.is_broken(c) {
                    Some("has errors in .slath/paths.toml on the default branch")
                } else if classes.get(c).is_none() {
                    Some("isn't defined on the default branch")
                } else {
                    None
                };
                if let Some(state) = state {
                    applied.requirement = Some(blocking(
                        format!("Tier {} names path class {c}, which {state}.", t.name),
                        "Define it in .slath/paths.toml, or change the tier in branch protection",
                    ));
                    return Ok(applied);
                }
            }
        }
        applied.proposed = self.proposed_tier(m, eff, lands, &list).await?;
        let reported: BTreeSet<&str> = list
            .iter()
            .flat_map(|t| t.reported.iter().map(String::as_str))
            .collect();
        let by = self.author_kinds(m).await?;
        let units = self.landing_units(m, lands, upto).await?;
        // Who made each change matters only where a tier asks for the
        // accountable person's review.
        let bot_made = if list.iter().any(|t| t.accountable_review) {
            self.bot_made(m, &units).await?
        } else {
            HashMap::new()
        };
        let mut selected: Vec<(Option<String>, Selected)> = Vec::new();
        let mut top: Option<Selected> = None;
        let required = usize::try_from(eff.required_approvals).unwrap_or(0);
        for Unit {
            id,
            label,
            base,
            head,
        } in units
        {
            let facts = self.mr_diff_facts(repo, m, base.as_ref(), &head).await?;
            let signals = Signals {
                facts: fact_names(&facts),
                paths: path_classes(&facts),
                by: by.clone(),
                lines: u64::try_from(facts.size.additions + facts.size.deletions)
                    .unwrap_or(u64::MAX),
                failing: self.failing(m, eff, head.as_str(), &reported).await?,
            };
            let Some(s) = tiers::select(&eff.tiers, 0, &signals) else {
                continue;
            };
            let tier: &Tier = &list[s.rank];
            let above = list[..s.rank].iter().all(|t| !t.is_standard());
            let needed = match tier.approvals {
                None => required,
                Some(k) if above => usize::from(k).max(required),
                Some(k) => usize::from(k),
            };
            // The accountable person's review is for a bot's work; a
            // person's own change needs an approval in its place.
            let needed = if tier.accountable_review {
                if bot_made.get(&id).copied().unwrap_or(false) {
                    applied.accountable.insert(id, true);
                    needed
                } else {
                    if let Some(l) = &label {
                        applied.person_made.push(l.clone());
                    }
                    needed.max(1)
                }
            } else {
                needed
            };
            applied.needed.insert(id, needed);
            if needed < required {
                applied.below_full = Some(required);
            }
            // Tiers above standard keep the protection's owners; those
            // below need them only when they say so.
            let owners = if tier.is_standard() || above {
                eff.require_owners || tier.owners
            } else {
                tier.owners
            };
            applied.owners.insert(id, owners);
            add_checks(&mut applied.eff, &tier.checks);
            applied.eff.require_viewed_files |= tier.every_file_viewed;
            if top.as_ref().is_none_or(|t| s.rank < t.rank) {
                top = Some(s.clone());
            }
            selected.push((label, s));
        }
        let Some(top) = top else {
            return Ok(applied);
        };
        applied.eff.required_approvals = applied
            .needed
            .values()
            .copied()
            .max()
            .and_then(|n| i32::try_from(n).ok())
            .unwrap_or(eff.required_approvals);
        applied.requirement = Some(met("tier", reason(&selected, &top)));
        applied.outcome = Some(Outcome {
            ladder: list.iter().map(|t| t.name.clone()).collect(),
            name: top.name.clone(),
            reasons: selected
                .iter()
                .filter(|(_, s)| s.rank == top.rank)
                .flat_map(|(_, s)| s.reasons.iter().cloned())
                .fold(Vec::new(), |mut acc, r| {
                    if !acc.contains(&r) {
                        acc.push(r);
                    }
                    acc
                }),
            changes: selected
                .into_iter()
                .map(|(change, s)| ChangeTier {
                    change,
                    tier: s.name,
                    reasons: s.reasons,
                })
                .collect(),
        });
        Ok(applied)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sel(rank: usize, name: &str, reasons: &[(&'static str, &str)]) -> Selected {
        Selected {
            rank,
            name: name.to_owned(),
            reasons: reasons
                .iter()
                .map(|(c, v)| Reason {
                    condition: c,
                    value: (*v).to_owned(),
                })
                .collect(),
            passed_over: None,
        }
    }

    #[test]
    fn the_reason_names_the_tier_and_why() {
        let high = sel(0, "high", &[("changes", "migration"), ("by", "bot")]);
        assert_eq!(
            reason(&[(None, high.clone())], &high),
            "Review tier: high, as it changes migration and is by a bot."
        );
        let std_ = sel(1, "standard", &[]);
        let units = [
            (Some("lmnopqrs".to_owned()), high.clone()),
            (Some("abcdefgh".to_owned()), std_.clone()),
        ];
        assert_eq!(
            reason(&units, &high),
            "Review tier: high, as lmnopqrs changes migration and is by a bot; the other changes: standard."
        );
        let mut passed = std_.clone();
        passed.passed_over = Some(("docs".into(), "sensitive_paths".into()));
        assert_eq!(
            reason(&[(None, passed.clone())], &passed),
            "Review tier: standard; docs would apply, but it changes sensitive paths."
        );
        assert_eq!(
            reason(&[(None, std_.clone())], &std_),
            "Review tier: standard; no other tier's conditions hold."
        );
    }
}
