// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Owners per area: the `OWNERS.toml` files of the default branch say who
//! owns each area, and the requirement `owners` needs, for every change of
//! what would land, approvals from the owners of each area the change
//! touches. Owner approvals count only while the change's patch is the
//! one approved. The author's, the accountable person's, and bots'
//! approvals never count; an override team's members can meet any area,
//! and the one-maintainer policy's review with every file viewed meets
//! every area. Errors in owner files fail closed.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use slath_core::authz::{Action, Role, UserKind};
use slath_core::ids::{RepoId, UserId};
use slath_core::owners::{AreaKey, Resolved, Rules};
use slath_db::merge_requests::MergeRequest;
use slath_db::repos::Repo;
use slath_git::args::RefName;
use slath_git::object::{Blob, ObjectReader};

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::mr_reviews::{Requirement, met, standings};
use crate::one_maintainer::PolicyReview;
use crate::repos::RepoAccess;

/// Most paths an area lists.
const PATHS_SHOWN: usize = 10;

/// The owner files of a default branch head.
#[derive(Debug, Default)]
pub(crate) struct OwnerRules {
    pub rules: Rules,
    /// More owner files than `limits.owner_files_max`.
    pub too_many: bool,
}

/// Parsed owner files by repository and default-branch head; heads never
/// change what they name, so an entry never goes stale.
#[derive(Default)]
pub struct OwnersCache {
    entries: Mutex<HashMap<(RepoId, String), Arc<OwnerRules>>>,
}

/// Heads kept per instance.
const CACHE_ENTRIES: usize = 64;

/// One area of the merge request, over its changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerArea {
    /// "web/", "/", "db/ **/*.sql", or "unowned".
    pub area: String,
    /// Owner names as the files give them; "maintainers" for unowned paths.
    pub owners: Vec<String>,
    pub needed: u8,
    /// Owners whose approvals counted, over the changes.
    pub approved_by: Vec<String>,
    /// Override team members who met it.
    pub override_by: Vec<String>,
    /// `met`, `waiting`, or `blocking`.
    pub state: &'static str,
    /// Why it's blocking.
    pub problem: Option<String>,
    pub paths: Vec<String>,
    pub paths_count: usize,
    /// Short display IDs of the changes still waiting.
    pub changes: Vec<String>,
}

impl OwnerArea {
    /// The readiness tone of its state.
    #[must_use]
    pub fn tone(&self) -> &'static str {
        match self.state {
            "met" => "done",
            "blocking" => "blocking",
            _ => "waiting",
        }
    }

    /// Its state in words, with its owners and paths: "approved by
    /// wendy · web/a.ts, web/b.ts", "needs 2 approvals by acme/dba (1 so
    /// far) · db/1.sql".
    #[must_use]
    pub fn describe(&self) -> String {
        let mut paths = self.paths.join(", ");
        if self.paths_count > self.paths.len() {
            paths.push_str(&format!(
                " and {} more",
                self.paths_count - self.paths.len()
            ));
        }
        let state = if let Some(p) = &self.problem {
            p.clone()
        } else if self.state == "met" {
            let mut who = self.approved_by.clone();
            who.extend(
                self.override_by
                    .iter()
                    .map(|n| format!("{n} as an override")),
            );
            if who.is_empty() {
                "approved".to_owned()
            } else {
                format!("approved by {}", and(&who))
            }
        } else {
            let need = if self.needed == 1 {
                "an approval".to_owned()
            } else {
                format!("{} approvals", self.needed)
            };
            format!("needs {need} by {}", or(&self.owners))
        };
        format!("{state} · {paths}")
    }
}

/// The owners requirement and its areas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owners {
    pub areas: Vec<OwnerArea>,
    pub requirement: Requirement,
    /// The one-maintainer policy met it.
    pub by_policy: bool,
    /// The override team, by name, when one of its members met an area.
    pub override_team: Option<String>,
}

/// Who owns an area of one change, resolved to people.
#[derive(Debug, Clone)]
pub(crate) enum Owning {
    Owned {
        key: AreaKey,
        name: String,
        /// As the files name them.
        owners: Vec<String>,
        /// The people they stand for, by name.
        people: HashSet<String>,
        needed: u8,
    },
    Unowned,
    Broken {
        file: String,
        message: String,
    },
    TooMany,
}

impl Owning {
    fn key(&self) -> String {
        match self {
            Self::Owned { key, name, .. } => format!(
                "{}\u{0}{}\u{0}{name}",
                key.dir.as_deref().unwrap_or(""),
                key.table.map_or(String::new(), |t| t.to_string())
            ),
            Self::Unowned => "\u{1}unowned".to_owned(),
            Self::Broken { file, .. } => format!("\u{2}{file}"),
            Self::TooMany => "\u{3}".to_owned(),
        }
    }
}

/// One change (or the revision as a whole) with the areas it touches.
pub(crate) struct UnitOwners {
    pub label: Option<String>,
    /// Counting approvals by people, not the author or the accountable
    /// person, by name.
    pub approvers: Vec<String>,
    /// Each area with the paths of the change in it.
    pub areas: Vec<(Owning, Vec<String>)>,
}

fn and(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn or(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    }
}

/// The requirement over `units`. `maintainer` says who has the maintain
/// role, for unowned paths; `team` is the override team with its members.
pub(crate) fn evaluate(
    units: &[UnitOwners],
    maintainer: &dyn Fn(&str) -> bool,
    team: Option<(&str, &HashSet<String>)>,
    policy: Option<&PolicyReview>,
) -> Owners {
    let complete_policy = policy.is_some_and(PolicyReview::complete);
    let mut areas: BTreeMap<String, OwnerArea> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut used_team = false;
    for u in units {
        for (owning, paths) in &u.areas {
            let key = owning.key();
            let entry = areas.entry(key.clone()).or_insert_with(|| {
                order.push(key.clone());
                let (area, owners, needed, problem) = match owning {
                    Owning::Owned {
                        name,
                        owners,
                        people,
                        needed,
                        ..
                    } => (
                        name.clone(),
                        owners.clone(),
                        *needed,
                        people
                            .is_empty()
                            .then(|| format!("{name} has no owners who can approve.")),
                    ),
                    Owning::Unowned => (
                        "unowned".to_owned(),
                        vec!["maintainers".to_owned()],
                        1,
                        None,
                    ),
                    Owning::Broken { file, message } => (
                        file.trim_end_matches(slath_core::owners::FILE).to_owned(),
                        Vec::new(),
                        1,
                        Some(format!(
                            "{file} has errors on the default branch: {message}"
                        )),
                    ),
                    Owning::TooMany => (
                        "all".to_owned(),
                        Vec::new(),
                        1,
                        Some(
                            "The default branch has more owner files than this server reads."
                                .to_owned(),
                        ),
                    ),
                };
                OwnerArea {
                    area,
                    owners,
                    needed,
                    approved_by: Vec::new(),
                    override_by: Vec::new(),
                    state: "met",
                    problem,
                    paths: Vec::new(),
                    paths_count: 0,
                    changes: Vec::new(),
                }
            });
            for p in paths {
                if !entry.paths.contains(p) {
                    entry.paths_count += 1;
                    if entry.paths.len() < PATHS_SHOWN {
                        entry.paths.push(p.clone());
                    }
                }
            }
            if entry.problem.is_some() {
                entry.state = "blocking";
                continue;
            }
            let owns = |n: &str| match owning {
                Owning::Owned { people, .. } => people.contains(n),
                _ => maintainer(n),
            };
            let by: Vec<&String> = u.approvers.iter().filter(|n| owns(n)).collect();
            for n in &by {
                if !entry.approved_by.contains(n) {
                    entry.approved_by.push((*n).clone());
                }
            }
            if by.len() >= usize::from(entry.needed) || complete_policy {
                continue;
            }
            if let Some((_, members)) = team
                && let Some(n) = u.approvers.iter().find(|n| members.contains(*n))
            {
                if !entry.override_by.contains(n) {
                    entry.override_by.push(n.clone());
                }
                used_team = true;
                continue;
            }
            entry.state = "waiting";
            if let Some(l) = &u.label
                && !entry.changes.contains(l)
            {
                entry.changes.push(l.clone());
            }
        }
    }
    let areas: Vec<OwnerArea> = order.iter().filter_map(|k| areas.remove(k)).collect();
    let blocking: Vec<&OwnerArea> = areas.iter().filter(|a| a.state == "blocking").collect();
    let waiting: Vec<&OwnerArea> = areas.iter().filter(|a| a.state == "waiting").collect();
    let by_policy = complete_policy && blocking.is_empty() && !areas.is_empty();
    let requirement = if let Some(b) = blocking.first() {
        Requirement {
            key: "owners",
            state: "unmet",
            tone: "blocking",
            reason: b.problem.clone().unwrap_or_default(),
            fix: Some("Fix the owner file on the default branch".to_owned()),
        }
    } else if !waiting.is_empty() {
        let each: Vec<String> = waiting
            .iter()
            .map(|a| {
                let have = a.approved_by.len().min(usize::from(a.needed));
                let need = if a.needed == 1 {
                    "an approval".to_owned()
                } else {
                    format!("{} approvals", a.needed)
                };
                let so_far = if have > 0 {
                    format!(" ({have} so far)")
                } else {
                    String::new()
                };
                let mut s = format!("{} needs {need} by {}{so_far}", a.area, or(&a.owners));
                if !a.changes.is_empty() && units.len() > 1 {
                    s.push_str(&format!(" on {}", a.changes.join(", ")));
                }
                s
            })
            .collect();
        let fix = match waiting.as_slice() {
            [one] => format!("Ask {} to review", or(&one.owners)),
            _ => "Ask the owners to review".to_owned(),
        };
        let mut reason = format!(
            "{} of {} touched {} {}: {}.",
            waiting.len(),
            areas.len(),
            if areas.len() == 1 { "area" } else { "areas" },
            if waiting.len() == 1 {
                "needs its owners"
            } else {
                "need their owners"
            },
            each.join("; ")
        );
        if let Some(p) = policy.filter(|p| p.review.is_some()) {
            reason.push_str(&format!(
                " Under the one-maintainer policy, {}'s review counts once every file is viewed.",
                p.name
            ));
        }
        Requirement {
            key: "owners",
            state: "unmet",
            tone: "waiting",
            reason,
            fix: Some(fix),
        }
    } else if by_policy {
        met(
            "owners",
            format!(
                "Reviewed by {} under the one-maintainer policy with every file viewed, for every touched area.",
                policy.map(|p| p.name.as_str()).unwrap_or_default()
            ),
        )
    } else if areas.is_empty() {
        met("owners", "No changed file needs an owner.")
    } else {
        let each: Vec<String> = areas
            .iter()
            .map(|a| {
                let mut who = a.approved_by.clone();
                who.extend(a.override_by.iter().map(|n| {
                    format!(
                        "{n} as an override ({})",
                        team.map(|(t, _)| t).unwrap_or_default()
                    )
                }));
                format!("{} by {}", a.area, and(&who))
            })
            .collect();
        met(
            "owners",
            format!("Owners approved every touched area: {}.", each.join("; ")),
        )
    };
    Owners {
        areas,
        requirement,
        by_policy,
        override_team: used_team.then(|| team.map(|(t, _)| t.to_owned())).flatten(),
    }
}

impl Services {
    /// The owner files of `repo`'s default branch, parsed once per head.
    pub(crate) async fn owner_rules(&self, repo: &Repo) -> Result<Arc<OwnerRules>> {
        let dir = self.repo_path(repo.id);
        let Ok(name) = RefName::branch(repo.default_branch.as_bytes()) else {
            return Ok(Arc::default());
        };
        let Some(head) = slath_git::refs::read(&self.runner, &dir, &name)
            .await
            .map_err(ServiceError::internal)?
        else {
            return Ok(Arc::default());
        };
        let key = (repo.id, head.as_str().to_owned());
        if let Some(hit) = self
            .owners_cache
            .entries
            .lock()
            .ok()
            .and_then(|e| e.get(&key).cloned())
        {
            return Ok(hit);
        }
        let files: Vec<_> = slath_git::browse::tree_files(&self.runner, &dir, &head)
            .await
            .map_err(ServiceError::internal)?
            .into_iter()
            .filter(|f| {
                std::str::from_utf8(&f.path).is_ok_and(|p| slath_core::owners::dir_of(p).is_some())
            })
            .collect();
        let loaded = if files.len() > self.config.limits.owner_files_max {
            OwnerRules {
                rules: Rules::default(),
                too_many: true,
            }
        } else {
            let mut reader = ObjectReader::open(&self.runner, &dir)
                .await
                .map_err(ServiceError::internal)?;
            let mut texts: Vec<(String, Option<String>)> = Vec::new();
            let mut too_large = Vec::new();
            for f in &files {
                let path = String::from_utf8_lossy(&f.path).into_owned();
                match reader
                    .read_blob(&f.oid, slath_core::owners::MAX_FILE_BYTES)
                    .await
                    .map_err(ServiceError::internal)?
                {
                    Blob::TooLarge { .. } => too_large.push(path),
                    Blob::Data(d) => texts.push((path, String::from_utf8(d).ok())),
                }
            }
            let mut rules =
                Rules::from_files(texts.iter().map(|(p, t)| (p.as_str(), t.as_deref())));
            for p in too_large {
                rules.insert_error(
                    &p,
                    format!(
                        "The file is larger than {} KiB.",
                        slath_core::owners::MAX_FILE_BYTES / 1024
                    ),
                );
            }
            OwnerRules {
                rules,
                too_many: false,
            }
        };
        let loaded = Arc::new(loaded);
        if let Ok(mut e) = self.owners_cache.entries.lock() {
            if e.len() >= CACHE_ENTRIES {
                e.clear();
            }
            e.insert(key, loaded.clone());
        }
        Ok(loaded)
    }

    /// The people `names` stand for (users and members of the repository
    /// organization's teams), by name, without bots.
    async fn owner_people(
        &self,
        repo: &Repo,
        names: &[String],
        cache: &mut HashMap<String, Vec<String>>,
    ) -> Result<HashSet<String>> {
        let mut out = HashSet::new();
        for n in names {
            if !cache.contains_key(n) {
                let people = match n.split_once('/') {
                    Some((org, team)) if org.eq_ignore_ascii_case(&repo.namespace) => {
                        match slath_db::orgs::resolve_namespace(&self.pool, org).await? {
                            Some((_, _, slath_db::orgs::NamespaceKind::Org(o))) => {
                                match slath_db::teams::find(&self.pool, o, team).await? {
                                    Some(t) => {
                                        let mut v = Vec::new();
                                        for (id, name) in
                                            slath_db::teams::members(&self.pool, t.id).await?
                                        {
                                            if self.is_person(id).await? {
                                                v.push(name);
                                            }
                                        }
                                        v
                                    }
                                    None => Vec::new(),
                                }
                            }
                            _ => Vec::new(),
                        }
                    }
                    Some(_) => Vec::new(),
                    None => match slath_db::users::get_by_name(&self.pool, n).await? {
                        Some(u) if u.kind != UserKind::Bot => vec![u.name],
                        _ => Vec::new(),
                    },
                };
                cache.insert(n.clone(), people);
            }
            out.extend(cache[n].iter().cloned());
        }
        Ok(out)
    }

    async fn is_person(&self, id: UserId) -> Result<bool> {
        Ok(slath_db::users::get(&self.pool, id)
            .await?
            .is_some_and(|u| u.kind != UserKind::Bot))
    }

    /// The owners requirement of what lands, for the changes `needs`
    /// says need it; `None` when none does.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn owners_requirement(
        &self,
        a: &RepoAccess,
        m: &MergeRequest,
        lands: &MergeRequest,
        eff: &crate::protections::Effective,
        upto: Option<usize>,
        needs: &(dyn Fn(Option<uuid::Uuid>) -> bool + Sync),
        policy: Option<&PolicyReview>,
    ) -> Result<Option<Owners>> {
        let units = self.landing_units(m, lands, upto).await?;
        if !units.iter().any(|u| needs(u.id)) {
            return Ok(None);
        }
        let rules = self.owner_rules(&a.repo).await?;
        let classes = self.path_classes(a.repo.id, &a.repo.default_branch).await;
        // Owner approvals count only while the patch is the approved one.
        let mut h = self.history(m, m.revisions).await?;
        h.dismiss_stale = true;
        let reviews = slath_db::mr_reviews::list(&self.pool, m.id).await?;
        let order: Vec<uuid::Uuid> = units.iter().filter_map(|u| u.id).collect();
        let all = standings(&reviews, &h, &order);
        let (eligible, names) = self.eligible_reviewers(a, m, eff, &reviews).await?;
        let accountable = self.accountable(m).await?.id();
        let mut people_cache = HashMap::new();
        let mut roles: HashMap<String, bool> = HashMap::new();
        let mut out = Vec::new();
        for u in units.iter().filter(|u| needs(u.id)) {
            let standing = all.iter().find(|s| s.change == u.id);
            let mut approvers = Vec::new();
            for (who, _) in standing.map(|s| s.approvals.as_slice()).unwrap_or_default() {
                if !eligible.get(who).copied().unwrap_or(false)
                    || Some(*who) == accountable
                    || !self.is_person(*who).await?
                {
                    continue;
                }
                let Some(n) = names.get(who) else { continue };
                if !roles.contains_key(n) {
                    let user = slath_db::users::get(&self.pool, *who).await?;
                    let role = match user {
                        Some(user) => self
                            .repo_access_by_id(
                                &crate::notifications::user_subject(*who, &user),
                                a.repo.id,
                                Action::RepoRead,
                            )
                            .await
                            .ok()
                            .and_then(|x| x.ctx.role),
                        None => None,
                    };
                    roles.insert(n.clone(), role.is_some_and(|r| r >= Role::Maintain));
                }
                approvers.push(n.clone());
            }
            let facts = self
                .mr_diff_facts(&a.repo, m, u.base.as_ref(), &u.head)
                .await?;
            let mut by_area: Vec<(Owning, Vec<String>)> = Vec::new();
            for p in &facts.paths {
                let in_classes: Vec<String> = facts
                    .classes
                    .iter()
                    .filter(|c| c.paths.contains(p))
                    .map(|c| c.class.clone())
                    .collect();
                let folded = in_classes
                    .iter()
                    .any(|c| classes.get(c).is_some_and(|c| c.fold));
                let owning = if rules.too_many {
                    Owning::TooMany
                } else {
                    match rules.rules.resolve(p, &in_classes, folded) {
                        Resolved::Excluded => continue,
                        Resolved::Unowned => Owning::Unowned,
                        Resolved::Broken { file, message } => Owning::Broken { file, message },
                        Resolved::Owned(area) => {
                            let people = self
                                .owner_people(&a.repo, &area.owners, &mut people_cache)
                                .await?;
                            Owning::Owned {
                                key: area.key,
                                name: area.name,
                                owners: area.owners,
                                people,
                                needed: area.approvals,
                            }
                        }
                    }
                };
                let k = owning.key();
                match by_area.iter_mut().find(|(o, _)| o.key() == k) {
                    Some((_, ps)) => ps.push(p.clone()),
                    None => by_area.push((owning, vec![p.clone()])),
                }
            }
            out.push(UnitOwners {
                label: u.label.clone(),
                approvers,
                areas: by_area,
            });
        }
        let team = match eff.owners_override {
            Some(t) => match slath_db::teams::full_name(&self.pool, t).await? {
                Some(name) => {
                    let mut members = HashSet::new();
                    for (id, n) in slath_db::teams::members(&self.pool, t).await? {
                        if self.is_person(id).await? {
                            members.insert(n);
                        }
                    }
                    Some((name, members))
                }
                None => None,
            },
            None => None,
        };
        let maintainer = |n: &str| roles.get(n).copied().unwrap_or(false);
        Ok(Some(evaluate(
            &out,
            &maintainer,
            team.as_ref().map(|(n, m)| (n.as_str(), m)),
            policy,
        )))
    }
}

impl Services {
    /// The areas the whole diff of revision `seq` of `m` touches, with
    /// their owner names, in diff order; empty without owner files.
    async fn revision_areas(
        &self,
        repo: &Repo,
        m: &MergeRequest,
        seq: i32,
        rules: &OwnerRules,
    ) -> Result<Vec<(AreaKey, Vec<String>)>> {
        let Some(rev) = slath_db::merge_requests::revisions(&self.pool, m.id)
            .await?
            .into_iter()
            .find(|r| r.seq == seq)
        else {
            return Ok(Vec::new());
        };
        let parse = |s: &str| slath_git::ObjectId::parse(s).map_err(ServiceError::internal);
        let base = rev.merge_base_oid.as_deref().map(parse).transpose()?;
        let head = parse(&rev.head_oid)?;
        let facts = self.mr_diff_facts(repo, m, base.as_ref(), &head).await?;
        let classes = self.path_classes(repo.id, &repo.default_branch).await;
        let mut out: Vec<(AreaKey, Vec<String>)> = Vec::new();
        for p in &facts.paths {
            let in_classes: Vec<String> = facts
                .classes
                .iter()
                .filter(|c| c.paths.contains(p))
                .map(|c| c.class.clone())
                .collect();
            let folded = in_classes
                .iter()
                .any(|c| classes.get(c).is_some_and(|c| c.fold));
            if let Resolved::Owned(a) = rules.rules.resolve(p, &in_classes, folded)
                && !out.iter().any(|(k, _)| *k == a.key)
            {
                out.push((a.key, a.owners));
            }
        }
        Ok(out)
    }

    /// Asks the owners of the areas revision `seq` touches that no earlier
    /// revision touched for a review, in the author's name: people with
    /// read access other than the author and the accountable person (no
    /// bots), and teams of the repository's organization, at most
    /// `limits.owner_requests_per_revision`, never anyone asked already.
    /// Failures are logged; the merge request stands.
    pub(crate) async fn request_owners(&self, m: &MergeRequest, seq: i32) {
        let r = async {
            let Some(author) = m.author_id else {
                return Ok::<_, ServiceError>(());
            };
            let Some(repo) = slath_db::repos::get(&self.pool, m.repo_id).await? else {
                return Ok(());
            };
            let rules = self.owner_rules(&repo).await?;
            if rules.rules.is_empty() || rules.too_many {
                return Ok(());
            }
            let now = self.revision_areas(&repo, m, seq, &rules).await?;
            let before: Vec<AreaKey> = if seq > 1 {
                self.revision_areas(&repo, m, seq - 1, &rules)
                    .await?
                    .into_iter()
                    .map(|(k, _)| k)
                    .collect()
            } else {
                Vec::new()
            };
            let accountable = self.accountable(m).await?.id();
            let asked_before = slath_db::mr_reviews::requested(&self.pool, m.id).await?;
            let max = self.config.limits.owner_requests_per_revision;
            let mut users: Vec<(UserId, String)> = Vec::new();
            let mut teams: Vec<(uuid::Uuid, String)> = Vec::new();
            for (_, owners) in now.iter().filter(|(k, _)| !before.contains(k)) {
                for n in owners {
                    if users.len() + teams.len() >= max {
                        break;
                    }
                    match n.split_once('/') {
                        Some((org, team)) if org.eq_ignore_ascii_case(&repo.namespace) => {
                            let Some((_, _, slath_db::orgs::NamespaceKind::Org(o))) =
                                slath_db::orgs::resolve_namespace(&self.pool, org).await?
                            else {
                                continue;
                            };
                            let Some(t) = slath_db::teams::find(&self.pool, o, team).await? else {
                                continue;
                            };
                            if !teams.iter().any(|(x, _)| *x == t.id)
                                && !asked_before.iter().any(|b| b.team == Some(t.id))
                            {
                                teams.push((t.id, n.clone()));
                            }
                        }
                        Some(_) => {}
                        None => {
                            let Some(u) = slath_db::users::get_by_name(&self.pool, n).await? else {
                                continue;
                            };
                            let reads = self
                                .repo_access_by_id(
                                    &crate::notifications::user_subject(u.id, &u),
                                    repo.id,
                                    Action::RepoRead,
                                )
                                .await
                                .is_ok();
                            if u.kind == UserKind::Bot
                                || Some(u.id) == m.author_id
                                || Some(u.id) == accountable
                                || !reads
                                || users.iter().any(|(x, _)| *x == u.id)
                                || asked_before.iter().any(|b| b.user == Some(u.id))
                            {
                                continue;
                            }
                            users.push((u.id, u.name));
                        }
                    }
                }
            }
            if users.is_empty() && teams.is_empty() {
                return Ok(());
            }
            let mut notify = Vec::new();
            let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
            let event = |name: &str| serde_json::json!({"user": name, "as": "owner"});
            for (u, name) in &users {
                slath_db::merge_requests::add_reviewer(&mut *tx, m.id, *u, author).await?;
                slath_db::issues::insert_event(
                    &mut *tx,
                    m.repo_id,
                    "merge_request",
                    *m.id.as_uuid(),
                    Some(author),
                    "review_requested",
                    &event(name),
                )
                .await?;
                notify.push(*u);
            }
            for (t, name) in &teams {
                slath_db::mr_reviews::request_team(&mut *tx, m.id, *t, author).await?;
                slath_db::issues::insert_event(
                    &mut *tx,
                    m.repo_id,
                    "merge_request",
                    *m.id.as_uuid(),
                    Some(author),
                    "review_requested",
                    &event(name),
                )
                .await?;
                for (u, _) in slath_db::teams::members(&mut *tx, *t).await? {
                    if Some(u) != m.author_id && Some(u) != accountable && !notify.contains(&u) {
                        notify.push(u);
                    }
                }
            }
            tx.commit().await.map_err(ServiceError::internal)?;
            self.notify_mr(
                Some(author),
                m,
                crate::notifications::MrActivity::ReviewRequested(notify),
            )
            .await;
            Ok(())
        }
        .await;
        if let Err(e) = r {
            tracing::error!(error = %e, "requesting owners' reviews failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(name: &str, owners: &[&str], people: &[&str], needed: u8) -> Owning {
        Owning::Owned {
            key: AreaKey {
                dir: Some(name.to_owned()),
                table: None,
            },
            name: name.to_owned(),
            owners: owners.iter().map(|s| (*s).to_owned()).collect(),
            people: people.iter().map(|s| (*s).to_owned()).collect(),
            needed,
        }
    }

    fn unit(label: &str, approvers: &[&str], areas: Vec<(Owning, &[&str])>) -> UnitOwners {
        UnitOwners {
            label: Some(label.to_owned()),
            approvers: approvers.iter().map(|s| (*s).to_owned()).collect(),
            areas: areas
                .into_iter()
                .map(|(o, ps)| (o, ps.iter().map(|s| (*s).to_owned()).collect()))
                .collect(),
        }
    }

    fn nobody(_: &str) -> bool {
        false
    }

    #[test]
    fn every_area_of_every_change_needs_its_owners() {
        let web = || area("web/", &["wendy"], &["wendy"], 1);
        let db = || area("db/ **/*.sql", &["acme/dba"], &["carol", "dave"], 2);
        let units = [
            unit("aaaaaaaa", &["wendy"], vec![(web(), &["web/a.ts"])]),
            unit("bbbbbbbb", &["carol"], vec![(db(), &["db/1.sql"])]),
        ];
        let o = evaluate(&units, &nobody, None, None);
        assert_eq!(o.requirement.state, "unmet");
        assert_eq!(
            o.requirement.reason,
            "1 of 2 touched areas needs its owners: db/ **/*.sql needs 2 approvals by acme/dba (1 so far) on bbbbbbbb."
        );
        assert_eq!(o.requirement.fix.as_deref(), Some("Ask acme/dba to review"));
        assert_eq!(o.areas[0].state, "met");
        let units = [
            unit("aaaaaaaa", &["wendy"], vec![(web(), &["web/a.ts"])]),
            unit("bbbbbbbb", &["carol", "dave"], vec![(db(), &["db/1.sql"])]),
        ];
        let o = evaluate(&units, &nobody, None, None);
        assert_eq!(
            o.requirement.reason,
            "Owners approved every touched area: web/ by wendy; db/ **/*.sql by carol and dave."
        );
        let units = [
            unit("aaaaaaaa", &[], vec![(web(), &["web/a.ts"])]),
            unit("bbbbbbbb", &[], vec![(db(), &["db/1.sql"])]),
        ];
        assert!(
            evaluate(&units, &nobody, None, None)
                .requirement
                .reason
                .starts_with("2 of 2 touched areas need their owners: ")
        );
        // An approval of one change doesn't count for another.
        let units = [
            unit("aaaaaaaa", &["wendy"], vec![(web(), &["web/a.ts"])]),
            unit("bbbbbbbb", &[], vec![(web(), &["web/b.ts"])]),
        ];
        let o = evaluate(&units, &nobody, None, None);
        assert_eq!(o.areas[0].state, "waiting");
        assert_eq!(o.areas[0].changes, ["bbbbbbbb"]);
    }

    #[test]
    fn unowned_paths_need_a_maintainer_and_errors_block() {
        let units = [unit("a", &["bob"], vec![(Owning::Unowned, &["x"])])];
        assert_eq!(
            evaluate(&units, &nobody, None, None).requirement.state,
            "unmet"
        );
        let units = [unit("a", &["mia"], vec![(Owning::Unowned, &["x"])])];
        assert_eq!(
            evaluate(&units, &|n| n == "mia", None, None)
                .requirement
                .state,
            "met"
        );
        let broken = Owning::Broken {
            file: "web/OWNERS.toml".into(),
            message: "Unknown key \"owner\".".into(),
        };
        let o = evaluate(
            &[unit("a", &["wendy"], vec![(broken, &["web/a"])])],
            &nobody,
            None,
            None,
        );
        assert_eq!(o.requirement.tone, "blocking");
        assert_eq!(
            o.requirement.reason,
            "web/OWNERS.toml has errors on the default branch: Unknown key \"owner\"."
        );
        let empty = area("api/", &["gone"], &[], 1);
        let o = evaluate(
            &[unit("a", &[], vec![(empty, &["api/a"])])],
            &nobody,
            None,
            None,
        );
        assert_eq!(o.requirement.reason, "api/ has no owners who can approve.");
    }

    #[test]
    fn an_override_team_can_meet_any_area() {
        let team: HashSet<String> = ["dave".to_owned()].into();
        let units = [unit(
            "a",
            &["dave"],
            vec![(area("web/", &["wendy"], &["wendy"], 1), &["web/a"])],
        )];
        let o = evaluate(&units, &nobody, Some(("acme/leads", &team)), None);
        assert_eq!(o.requirement.state, "met");
        assert_eq!(o.override_team.as_deref(), Some("acme/leads"));
        assert_eq!(
            o.requirement.reason,
            "Owners approved every touched area: web/ by dave as an override (acme/leads)."
        );
    }
}
