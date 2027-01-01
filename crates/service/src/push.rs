// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The push pipeline: authorization of Git transport requests, the
//! pre-receive policy, and the post-receive bookkeeping.

use slath_core::authz::{Action, Credential, RepoState, Subject, UserState};
use slath_core::ids::{RepoId, SshKeyId, UserId};
use slath_db::refs::Cause;
use slath_git::args::RefName;
use slath_git::ipc::{Quarantine, RefUpdate};

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::first_branch::DefaultBranch;
use crate::repos::{RepoAccess, Resolved};

/// How a push arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Http,
    Ssh,
    Internal,
}

impl Transport {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Ssh => "ssh",
            Self::Internal => "internal",
        }
    }
}

/// What a hook token stands for: who pushes, where, and how. The
/// pre-receive policy re-checks with exactly this subject (including a
/// token's scopes and repository restriction).
#[derive(Debug, Clone)]
pub struct PushGrant {
    pub subject: Subject,
    pub repo_id: RepoId,
    pub transport: Transport,
}

impl PushGrant {
    fn user_id(&self) -> Option<UserId> {
        match &self.subject {
            Subject::User { id, .. } => Some(*id),
            _ => None,
        }
    }

    fn cause(&self) -> Cause<'static> {
        match &self.subject {
            Subject::Job { id, .. } => Cause::Job(*id),
            _ => Cause::Push(self.transport.as_str()),
        }
    }
}

/// Why a ref update was refused (also the metric label).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DenyReason {
    ReservedRef,
    NotBranchOrTag,
    InvalidRef,
    NoPermission,
    Archived,
    /// A fork whose branches are still being copied.
    NotReady,
    TagMove,
    Protected,
    /// Push protection found a secret, or couldn't finish its scan.
    Secret,
    /// A bot's push changes a sensitive path, or couldn't be checked.
    SensitivePath,
    /// A bot over its push limit.
    RateLimited,
    /// A work order's task token outside its order or budget.
    WorkOrder,
}

impl DenyReason {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReservedRef => "reserved_ref",
            Self::NotBranchOrTag => "not_branch_or_tag",
            Self::InvalidRef => "invalid_ref",
            Self::NoPermission => "no_permission",
            Self::Archived => "archived",
            Self::NotReady => "not_ready",
            Self::TagMove => "tag_move",
            Self::Protected => "protected",
            Self::Secret => "secret",
            Self::SensitivePath => "sensitive_path",
            Self::RateLimited => "rate_limited",
            Self::WorkOrder => "work_order",
        }
    }
}

/// The pre-receive verdict: the push is accepted only if `denied` is empty.
#[derive(Debug, Clone, Default)]
pub struct Verdict {
    pub messages: Vec<String>,
    pub denied: Vec<DenyReason>,
    /// The push's `refs/for/…` commands and the change sources they map
    /// to, for proc-receive and post-receive.
    pub agit: Vec<crate::agit::AgitUpdate>,
}

/// The branch where older Entire CLIs keep their checkpoints.
const ENTIRE_BRANCH: &[u8] = b"refs/heads/entire/checkpoints/v1";

/// Where a push of agent context refs is pointed instead: the API, and
/// this instance's guide for uploading Entire checkpoints.
fn context_hint(public_url: &slath_core::config::PublicUrl) -> String {
    let guide = public_url.join("/-/docs/user/briefs.html#uploading-entire-checkpoints");
    format!(
        "agent context isn’t kept in Git here; upload it with \
         POST /api/v1/repos/<ns>/<repo>/context-records (Entire checkpoints: \
         …/context-records/import/entire, see {guide})"
    )
}

fn is_zero(oid: &str) -> bool {
    oid.bytes().all(|b| b == b'0')
}

/// An SSH key that may authenticate, with its owner.
#[derive(Debug, Clone)]
pub struct SshKeyGrant {
    pub key_id: SshKeyId,
    pub key_type: String,
    pub key_base64: String,
}

impl Services {
    /// `AuthorizedKeysCommand`: the key with this exact fingerprint, if its
    /// owner can use it.
    pub async fn ssh_lookup(&self, fingerprint: &str) -> Result<Option<SshKeyGrant>> {
        if !slath_auth::ssh_key::is_fingerprint(fingerprint) {
            return Ok(None);
        }
        let Some(k) = slath_db::ssh_keys::find_by_fingerprint(&self.pool, fingerprint).await?
        else {
            // A repository's deploy key, while its repository is usable.
            let Some(d) =
                slath_db::ssh_keys::find_deploy_key(&self.pool, Some(fingerprint), None).await?
            else {
                return Ok(None);
            };
            if !self.deploy_key_usable(&d).await? {
                return Ok(None);
            }
            return Ok(Some(SshKeyGrant {
                key_id: d.id,
                key_type: d.key_type,
                key_base64: d.public_key,
            }));
        };
        if k.user_state != UserState::Active || self.bot_frozen(k.key.user_id, k.user_kind).await? {
            return Ok(None);
        }
        Ok(Some(SshKeyGrant {
            key_id: k.key.id,
            key_type: k.key.key_type,
            key_base64: k.key.public_key,
        }))
    }

    /// The subject an SSH key authenticates as (`None` for unknown or
    /// unusable keys). Records the key's use.
    pub async fn ssh_subject(&self, key_id: SshKeyId) -> Result<Option<Subject>> {
        let Some(k) = slath_db::ssh_keys::find_by_id(&self.pool, key_id).await? else {
            let Some(d) =
                slath_db::ssh_keys::find_deploy_key(&self.pool, None, Some(key_id)).await?
            else {
                return Ok(None);
            };
            if !self.deploy_key_usable(&d).await? {
                return Ok(None);
            }
            slath_db::ssh_keys::touch(&self.pool, key_id).await?;
            return Ok(Some(Subject::DeployKey {
                id: key_id,
                repo_id: d.repo_id,
                write: d.can_push,
            }));
        };
        if k.user_state != UserState::Active || self.bot_frozen(k.key.user_id, k.user_kind).await? {
            return Ok(None);
        }
        slath_db::ssh_keys::touch(&self.pool, key_id).await?;
        let is_site_admin = k.is_admin && self.admin_mfa_satisfied(k.key.user_id, None).await?;
        Ok(Some(Subject::User {
            id: k.key.user_id,
            kind: k.user_kind,
            state: k.user_state,
            is_site_admin,
            credential: Credential::SshKey { id: key_id },
        }))
    }

    /// A deploy key works while its repository exists and isn't being
    /// deleted or locked (authorization says the rest).
    async fn deploy_key_usable(&self, d: &slath_db::ssh_keys::DeployKeyRow) -> Result<bool> {
        Ok(slath_db::repos::get(&self.pool, d.repo_id)
            .await?
            .is_some_and(|r| matches!(r.state, RepoState::Active | RepoState::Archived)))
    }

    /// Authorizes a Git transport request: reading needs `repo.read`,
    /// pushing `repo.push`, or on a fork, the right to edit a merge
    /// request's branch as a maintainer of its target (pre-receive then
    /// limits the push to such branches). Renamed repositories are
    /// followed for subjects who can read them. Everything else is "not
    /// found".
    pub async fn transport_access(
        &self,
        subject: &Subject,
        namespace: &str,
        name: &str,
        write: bool,
    ) -> Result<RepoAccess> {
        let action = if write {
            Action::RepoPush
        } else {
            Action::RepoRead
        };
        let (ns, name) = match self.resolve_repo(subject, namespace, name).await? {
            Resolved::Moved { namespace, name } => (namespace, name),
            Resolved::Repo(a) => (a.repo.namespace, a.repo.name),
        };
        // A task token may push its order's branches; pre-receive checks
        // each ref.
        if write
            && matches!(
                subject,
                Subject::User {
                    credential: slath_core::authz::Credential::Task { .. },
                    ..
                }
            )
        {
            let mut a = self
                .repo_access(subject, &ns, &name, Action::RepoRead)
                .await?;
            a.ctx.task_actions = slath_core::authz::TASK_PUSH;
            self.authorize(subject, &a, Action::RepoPush)?;
            return Ok(a);
        }
        match self.repo_access(subject, &ns, &name, action).await {
            Err(e @ ServiceError::Forbidden) if write => {
                let a = self
                    .repo_access(subject, &ns, &name, Action::RepoRead)
                    .await?;
                if self
                    .maintainer_edit_grants(subject, a.repo.id)
                    .await?
                    .is_empty()
                {
                    Err(e)
                } else {
                    Ok(a)
                }
            }
            r => r,
        }
    }

    /// The pre-receive policy, for all updates of one push (all or nothing):
    /// reserved refs, branches and tags only, valid names, push permission,
    /// and the maintain role for moving or deleting tags.
    pub async fn pre_receive(
        &self,
        grant: &PushGrant,
        updates: &[RefUpdate],
        quarantine: &Quarantine,
    ) -> Verdict {
        let mut v = Verdict::default();
        // A bot stopped, suspended, or frozen since it authenticated, or
        // over its push limit.
        match self.bot_push_refusal(&grant.subject).await {
            Ok(None) => {}
            Ok(Some((reason, why))) => {
                v.denied.push(reason);
                v.messages.push(why);
                return v;
            }
            Err(e) => {
                tracing::error!(error = %e, "pre-receive: checking the pusher failed");
                v.denied.push(DenyReason::NoPermission);
                v.messages
                    .push("slath: push rejected: internal error, try again".to_owned());
                return v;
            }
        }
        // Permissions are re-checked now, with the push's own credential.
        let access = match self
            .repo_access_by_id(&grant.subject, grant.repo_id, Action::RepoRead)
            .await
        {
            Ok(a) => Some(a),
            Err(ServiceError::NotFound | ServiceError::Forbidden | ServiceError::Blocked) => None,
            Err(e) => {
                tracing::error!(error = %e, "pre-receive: loading the repository failed");
                v.denied.push(DenyReason::NoPermission);
                v.messages
                    .push("slath: push rejected: internal error, try again".to_owned());
                return v;
            }
        };
        // A task token pushes only its order's branches, within budget.
        let access = match self.task_push(&grant.subject, access, updates).await {
            Ok(crate::work_orders::TaskPush::Pass(a)) => a.map(|a| *a),
            Ok(crate::work_orders::TaskPush::Denied(why)) => {
                v.denied.push(DenyReason::WorkOrder);
                v.messages.push(why);
                return v;
            }
            Err(e) => {
                tracing::error!(error = %e, "pre-receive: checking the work order failed");
                v.denied.push(DenyReason::WorkOrder);
                v.messages
                    .push("slath: push rejected: internal error, try again".to_owned());
                return v;
            }
        };
        let can = |action| {
            access
                .as_ref()
                .is_some_and(|a| a.can(&grant.subject, action))
        };
        let archived = access
            .as_ref()
            .is_some_and(|a| a.repo.state == RepoState::Archived);
        let forking = match &access {
            Some(a) => slath_db::forks::get(&self.pool, a.repo.id)
                .await
                .map(|f| f.is_some_and(|f| f.in_progress()))
                .unwrap_or(true),
            None => false,
        };
        let rules = match &access {
            Some(a) => match slath_db::protections::list(&self.pool, a.repo.id).await {
                Ok(r) => r,
                Err(e) => {
                    tracing::error!(error = %e, "pre-receive: loading branch protection failed");
                    v.denied.push(DenyReason::Protected);
                    v.messages
                        .push("slath: push rejected: internal error, try again".to_owned());
                    return v;
                }
            },
            None => Vec::new(),
        };
        let tag_rules = match &access {
            Some(a) if updates.iter().any(|u| u.name.starts_with(b"refs/tags/")) => {
                match self.push_tag_rules(&grant.subject, a.repo.id).await {
                    Ok(r) => r,
                    Err(e) => {
                        tracing::error!(error = %e, "pre-receive: loading tag rules failed");
                        v.denied.push(DenyReason::TagMove);
                        v.messages
                            .push("slath: push rejected: internal error, try again".to_owned());
                        return v;
                    }
                }
            }
            _ => PushTagRules::default(),
        };
        let role = access.as_ref().and_then(|a| a.ctx.role);
        // Without push permission, only edits by maintainers (rule 3a).
        let edit_grants = match &access {
            Some(a) if !can(Action::RepoPush) => {
                match self.maintainer_edit_grants(&grant.subject, a.repo.id).await {
                    Ok(g) => g,
                    Err(e) => {
                        tracing::error!(error = %e, "pre-receive: checking maintainer edits failed");
                        v.denied.push(DenyReason::NoPermission);
                        v.messages
                            .push("slath: push rejected: internal error, try again".to_owned());
                        return v;
                    }
                }
            }
            _ => Vec::new(),
        };
        // Pushes to refs/for/<target> are checked as pushes of the change
        // source each one updates.
        let by_job = matches!(grant.subject, Subject::Job { .. });
        let mut mapped = Vec::with_capacity(updates.len());
        for u in updates {
            // A merge request needs an author, so jobs can't open them.
            if by_job || !u.name.starts_with(crate::agit::PREFIX) {
                mapped.push(u.clone());
                continue;
            }
            let Some(a) = &access else {
                // Not readable: denied below like any other ref.
                mapped.push(u.clone());
                continue;
            };
            match self.map_agit(a, u, quarantine).await {
                Ok(m) if mapped.iter().any(|x: &RefUpdate| x.name == m.update.name) => {
                    v.denied.push(DenyReason::NotBranchOrTag);
                    v.messages.push(format!(
                        "slath: {}: pushed twice in one push",
                        String::from_utf8_lossy(&m.update.name)
                    ));
                }
                Ok(m) => {
                    mapped.push(m.update.clone());
                    v.agit.push(m);
                }
                Err(why) => {
                    v.denied.push(DenyReason::NotBranchOrTag);
                    v.messages.push(format!(
                        "slath: {}: {why}",
                        String::from_utf8_lossy(&u.name)
                    ));
                }
            }
        }
        let updates = &mapped[..];
        let mut edits: Vec<serde_json::Value> = Vec::new();
        let mut bypassed: Vec<String> = Vec::new();
        for u in updates {
            let shown = String::from_utf8_lossy(&u.name).into_owned();
            let mut deny = |reason: DenyReason, msg: &str| {
                v.denied.push(reason);
                v.messages.push(format!("slath: {shown}: {msg}"));
            };
            let r = match RefName::parse(u.name.clone()) {
                Ok(r) => r,
                Err(why) => {
                    deny(DenyReason::InvalidRef, why);
                    continue;
                }
            };
            if r.is_reserved() {
                deny(
                    DenyReason::ReservedRef,
                    "refs/slath/ and refs/merge-requests/ are reserved",
                );
                continue;
            }
            let bytes = r.as_bytes();
            if bytes.starts_with(slath_git::refs::MR_BRANCH_PREFIX) {
                // Only maintainer edits of fork merge requests (mr/<n>).
                if archived {
                    deny(DenyReason::Archived, "the repository is archived");
                    continue;
                }
                let force = !is_zero(&u.old)
                    && !is_zero(&u.new)
                    && !self
                        .fast_forward(grant.repo_id, &u.old, &u.new, quarantine)
                        .await
                        .unwrap_or(false);
                match self
                    .mr_branch_push_check(&grant.subject, grant.repo_id, u, force)
                    .await
                {
                    Ok(edit) => edits.push(edit),
                    Err(why) => deny(DenyReason::ReservedRef, &why),
                }
                continue;
            }
            let is_tag = bytes.starts_with(b"refs/tags/");
            // Agent context never lives in Git: say where it goes instead.
            let entire_branch = bytes == ENTIRE_BRANCH
                && access
                    .as_ref()
                    .is_some_and(|a| a.repo.context_entire_import);
            if bytes.starts_with(b"refs/context/")
                || bytes.starts_with(b"refs/entire/")
                || entire_branch
            {
                deny(
                    DenyReason::ReservedRef,
                    &context_hint(&self.config.server.public_url),
                );
                continue;
            }
            if !bytes.starts_with(b"refs/heads/") && !is_tag {
                deny(
                    DenyReason::NotBranchOrTag,
                    "only branches (refs/heads/) and tags (refs/tags/) can be pushed",
                );
                continue;
            }
            // One that's there already can still be moved and deleted.
            if is_zero(&u.old) && r.looks_like_an_id() {
                deny(
                    DenyReason::InvalidRef,
                    "a branch or tag can’t be named like a commit ID",
                );
                continue;
            }
            if archived {
                deny(DenyReason::Archived, "the repository is archived");
                continue;
            }
            if forking {
                deny(
                    DenyReason::NotReady,
                    "the fork is still being created; try again in a moment",
                );
                continue;
            }
            if !can(Action::RepoPush) {
                let allowed = (!is_tag && !is_zero(&u.new))
                    .then(|| edit_grants.iter().find(|(r, _)| r.as_slice() == bytes))
                    .flatten();
                match allowed {
                    Some((_, mr)) => edits.push(serde_json::json!({
                        "ref": shown,
                        "merge_request": mr.to_string(),
                    })),
                    None if edit_grants.is_empty() => {
                        deny(
                            DenyReason::NoPermission,
                            "you don’t have permission to push to this repository",
                        );
                        continue;
                    }
                    None => {
                        deny(
                            DenyReason::NoPermission,
                            "as a maintainer of the target, you can only update the branch of an open merge request that allows edits by maintainers (no deletion, no other refs)",
                        );
                        continue;
                    }
                }
            }
            if is_tag {
                let tag = &bytes[b"refs/tags/".len()..];
                let act = if is_zero(&u.old) {
                    crate::tag_rules::TagAct::Create
                } else {
                    crate::tag_rules::TagAct::Change
                };
                let ruled = tag_rules
                    .rules
                    .iter()
                    .any(|r| crate::protections::glob_match(r.pattern.as_bytes(), tag));
                if ruled {
                    if let Some(r) = crate::tag_rules::denial(
                        &tag_rules.rules,
                        tag,
                        act,
                        role,
                        &tag_rules.member_of,
                    ) {
                        let teams = self.team_names(&r.teams).await.unwrap_or_default();
                        deny(
                            DenyReason::TagMove,
                            &crate::tag_rules::refusal(r, act, &teams),
                        );
                    }
                } else if act == crate::tag_rules::TagAct::Change && !can(Action::TagMoveOrDelete) {
                    deny(
                        DenyReason::TagMove,
                        "moving or deleting a tag needs the maintain role",
                    );
                }
                continue;
            }
            // Branch protection (strictest of all matching rules).
            let branch = &bytes[b"refs/heads/".len()..];
            let p = crate::protections::effective(&rules, branch);
            if !p.protected {
                continue;
            }
            if by_job {
                deny(
                    DenyReason::Protected,
                    "CI jobs can’t push to protected branches",
                );
                continue;
            }
            if p.denies_bot(&grant.subject) {
                deny(DenyReason::Protected, crate::protections::BOT_DENIED);
                continue;
            }
            if is_zero(&u.new) {
                if p.block_deletion {
                    deny(
                        DenyReason::Protected,
                        "deleting this protected branch is not allowed",
                    );
                    continue;
                }
            } else if !is_zero(&u.old) && p.block_force_push {
                match self
                    .fast_forward(grant.repo_id, &u.old, &u.new, quarantine)
                    .await
                {
                    Ok(true) => {}
                    Ok(false) => {
                        deny(
                            DenyReason::Protected,
                            "force pushes to this protected branch are not allowed",
                        );
                        continue;
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "pre-receive: ancestry check failed");
                        deny(
                            DenyReason::Protected,
                            "the push couldn’t be checked; try again",
                        );
                        continue;
                    }
                }
            }
            if p.nobody {
                deny(
                    DenyReason::Protected,
                    "this protected branch can only be changed through merge requests",
                );
                continue;
            }
            if p.push_role.is_some_and(|min| role.is_none_or(|r| r < min)) {
                deny(
                    DenyReason::Protected,
                    "pushing to this protected branch needs a higher role",
                );
                continue;
            }
            if p.require_mr {
                if role == Some(slath_core::authz::Role::Admin) {
                    bypassed.push(shown.clone());
                } else {
                    deny(
                        DenyReason::Protected,
                        "this protected branch requires merge requests",
                    );
                }
            }
        }
        if v.denied.is_empty() {
            self.check_sensitive_paths(grant, updates, quarantine, &mut v)
                .await;
        }
        if v.denied.is_empty() {
            self.push_protection(grant, updates, quarantine, &mut v)
                .await;
        }
        if v.denied.is_empty() && !bypassed.is_empty() {
            for b in &bypassed {
                v.messages.push(format!(
                    "slath: {b}: pushed directly to a branch that requires merge requests (admin bypass, recorded in the audit log)"
                ));
            }
            self.audit(
                &grant.subject,
                "protection.bypass",
                crate::audit::Target::repo(*grant.repo_id.as_uuid()),
                serde_json::json!({"refs": bypassed}),
            )
            .await;
        }
        if v.denied.is_empty() && !edits.is_empty() {
            self.audit(
                &grant.subject,
                "push.maintainer_edit",
                crate::audit::Target::repo(*grant.repo_id.as_uuid()),
                serde_json::json!({"refs": edits}),
            )
            .await;
        }
        if !v.denied.is_empty() {
            v.messages.push("slath: push rejected".to_owned());
        } else {
            self.record_bot_commits(grant, updates, quarantine).await;
        }
        v
    }

    /// The repository's tag rules, and which of their teams the pusher is
    /// a member of.
    async fn push_tag_rules(&self, subject: &Subject, repo: RepoId) -> Result<PushTagRules> {
        let rules = slath_db::tag_rules::list(&self.pool, repo).await?;
        let mut teams: Vec<uuid::Uuid> = rules.iter().flat_map(|r| r.teams.clone()).collect();
        teams.sort_unstable();
        teams.dedup();
        let member_of = match subject {
            Subject::User { id, .. } if !teams.is_empty() => {
                slath_db::teams::memberships_among(&self.pool, *id, &teams).await?
            }
            _ => Vec::new(),
        };
        Ok(PushTagRules { rules, member_of })
    }

    /// Records the commits a bot's accepted push brings, so pages show the
    /// bot as their committer (and author, unless a person's address is
    /// written there). Failures are logged: attribution never blocks a push.
    async fn record_bot_commits(
        &self,
        grant: &PushGrant,
        updates: &[RefUpdate],
        quarantine: &Quarantine,
    ) {
        let Subject::User {
            id,
            kind: slath_core::authz::UserKind::Bot,
            credential,
            ..
        } = &grant.subject
        else {
            return;
        };
        let how = slath_db::bot_commits::Arrival {
            order: match credential {
                slath_core::authz::Credential::Task { order_id, .. } => Some(*order_id),
                _ => None,
            },
            written_by_slath: false,
        };
        let tips: Vec<slath_git::ObjectId> = updates
            .iter()
            .filter(|u| !is_zero(&u.new))
            .filter_map(|u| slath_git::ObjectId::parse(&u.new).ok())
            .collect();
        let q = quarantine
            .object_directory
            .as_deref()
            .map(std::path::Path::new);
        let result = async {
            let commits = slath_git::scan::new_commits(
                &self.runner,
                &self.repo_path(grant.repo_id),
                q,
                &tips,
            )
            .await
            .map_err(ServiceError::internal)?;
            let oids: Vec<String> = commits.iter().map(|c| c.as_str().to_owned()).collect();
            if !oids.is_empty() {
                slath_db::bot_commits::insert(&self.pool, grant.repo_id, *id, &oids, how).await?;
            }
            Ok::<_, ServiceError>(())
        };
        if let Err(e) = result.await {
            tracing::warn!(error = %e, repo = %grant.repo_id, "recording a bot's commits failed");
        }
    }

    /// Scans what the push adds; in `block` mode, a block-rule finding or a
    /// scan that couldn't finish rejects the whole push.
    async fn push_protection(
        &self,
        grant: &PushGrant,
        updates: &[RefUpdate],
        quarantine: &Quarantine,
        v: &mut Verdict,
    ) {
        use slath_core::config::ScanMode;
        let mode = match self.push_protection_mode(grant.repo_id).await {
            Ok(m) => m,
            Err(e) => {
                tracing::error!(error = %e, "pre-receive: loading the push protection mode failed");
                v.denied.push(DenyReason::Secret);
                v.messages
                    .push("slath: push rejected: internal error, try again".to_owned());
                return;
            }
        };
        if mode == ScanMode::Off {
            return;
        }
        let tips: Vec<slath_git::ObjectId> = updates
            .iter()
            .filter(|u| !is_zero(&u.new))
            .filter_map(|u| slath_git::ObjectId::parse(&u.new).ok())
            .collect();
        let q = quarantine
            .object_directory
            .as_deref()
            .map(std::path::Path::new);
        let mut report = self.scan_push(grant.repo_id, &tips, q).await;
        let repo = match slath_db::repos::get(&self.pool, grant.repo_id).await {
            Ok(Some(r)) => r,
            other => {
                tracing::error!(result = ?other.err(), "pre-receive: loading the repository failed");
                v.denied.push(DenyReason::Secret);
                v.messages
                    .push("slath: push rejected: internal error, try again".to_owned());
                return;
            }
        };
        let links = async {
            self.apply_allowances(repo.id, &repo.default_branch, &mut report)
                .await?;
            if mode == ScanMode::Block && report.blocking().next().is_some() {
                self.rejection_links(&repo, &report).await
            } else {
                Ok(crate::push_protection::Links::default())
            }
        }
        .await;
        let links = match links {
            Ok(l) => l,
            Err(e) => {
                tracing::error!(error = %e, "pre-receive: checking allowances failed");
                v.denied.push(DenyReason::Secret);
                v.messages
                    .push("slath: push rejected: internal error, try again".to_owned());
                return;
            }
        };
        v.messages
            .extend(crate::push_protection::messages(&report, mode, &links));
        if mode == ScanMode::Block
            && (report.incomplete.is_some() || report.blocking().next().is_some())
        {
            v.denied.push(DenyReason::Secret);
        }
        if mode == ScanMode::Block && report.blocking().next().is_some() {
            // The push leaves nothing behind but this sanitized record:
            // rule IDs and fingerprints, never the secrets or excerpts.
            let mut rules: Vec<&str> = report.blocking().map(|f| f.finding.rule.as_str()).collect();
            rules.sort_unstable();
            rules.dedup();
            let mut fingerprints: Vec<&str> = report
                .blocking()
                .map(|f| f.finding.fingerprint.as_str())
                .collect();
            fingerprints.sort_unstable();
            fingerprints.dedup();
            self.audit(
                &grant.subject,
                "push.secret_rejected",
                crate::audit::Target::repo(*grant.repo_id.as_uuid()),
                serde_json::json!({
                    "transport": grant.transport.as_str(),
                    "rules": rules,
                    "fingerprints": fingerprints,
                    "count": report.blocking().count(),
                }),
            )
            .await;
        }
    }

    /// True if `new` contains `old` (a fast-forward), looking at the push's
    /// quarantined objects too.
    async fn fast_forward(
        &self,
        repo: RepoId,
        old: &str,
        new: &str,
        quarantine: &Quarantine,
    ) -> Result<bool> {
        let parse = |s: &str| {
            slath_git::object::ObjectId::parse(s)
                .map_err(|_| ServiceError::internal("invalid object ID from Git"))
        };
        let (old, new) = (parse(old)?, parse(new)?);
        let dir = self.repo_path(repo);
        let q = quarantine
            .object_directory
            .as_deref()
            .map(std::path::Path::new);
        slath_git::storage::is_ancestor(&self.runner, &dir, &old, &new, q)
            .await
            .map_err(ServiceError::internal)
    }

    /// Records a completed push in one transaction: the push event, its ref
    /// updates, the ref snapshot, and the `ref.updated` job. Never fails
    /// the push; anything missed here is repaired by the reconciler.
    /// `agit` are the push's `refs/for/…` commands as pre-receive mapped
    /// them; Git reports their change sources in `updates`.
    pub async fn post_receive(
        &self,
        grant: &PushGrant,
        updates: &[RefUpdate],
        agit: &[crate::agit::AgitUpdate],
    ) -> Vec<String> {
        // The person's Git waits for this hook, so nobody has been told yet
        // that the push is done.
        let moved: Vec<_> = updates
            .iter()
            .filter_map(|u| slath_git::args::RefName::parse(u.name.clone()).ok())
            .collect();
        slath_git::durable::sync_refs(&self.repo_path(grant.repo_id), &moved).await;
        let mut messages = Vec::new();
        // Maintainer edits through mr/<n> go on to the fork.
        for u in updates
            .iter()
            .filter(|u| u.name.starts_with(slath_git::refs::MR_BRANCH_PREFIX))
        {
            if let Some(m) = self
                .propagate_mr_branch(&grant.subject, grant.repo_id, u)
                .await
            {
                messages.push(m);
            }
        }
        // Before anything reads the files of the default branch.
        let mut default_exists = true;
        match self
            .adopt_default_branch(&grant.subject, grant.repo_id)
            .await
        {
            Ok(DefaultBranch::Exists) => {}
            Ok(DefaultBranch::Now(b)) => {
                messages.push(format!(
                    "slath: {b} is this repository’s default branch now"
                ));
            }
            Ok(DefaultBranch::Missing(b)) => {
                messages.push(format!(
                    "slath: the default branch {b} doesn’t exist yet; merge requests need it"
                ));
                default_exists = false;
            }
            Err(e) => {
                tracing::warn!(error = %e, repo = %grant.repo_id, "looking for the default branch failed")
            }
        }
        if let Err(e) = self
            .record_push(grant.repo_id, grant.user_id(), grant.cause(), updates)
            .await
        {
            tracing::error!(error = %e, repo = %grant.repo_id, "post-receive bookkeeping failed; the reconciler will repair it");
        }
        if default_exists {
            messages.extend(
                self.push_hints(grant.repo_id, &grant.subject, updates, agit)
                    .await,
            );
        }
        match self.measure_repo(grant.repo_id).await {
            Ok(size) => {
                let quota = self.config.limits.repo_soft_quota_bytes.get();
                if quota > 0 && size > quota {
                    messages.push(format!(
                        "slath: warning: this repository uses {}, more than its soft quota of {}",
                        human_bytes(size),
                        human_bytes(quota)
                    ));
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, repo = %grant.repo_id, "measuring the repository failed")
            }
        }
        messages
    }

    /// Updates a repository's recorded size from disk.
    async fn measure_repo(&self, id: RepoId) -> Result<u64> {
        let size = slath_git::storage::disk_usage(&self.runner, &self.repo_path(id))
            .await
            .map_err(ServiceError::internal)?;
        slath_db::repos::set_size(&self.pool, id, i64::try_from(size).unwrap_or(i64::MAX)).await?;
        Ok(size)
    }

    /// Writes down how refs moved.
    pub async fn record_push(
        &self,
        repo: RepoId,
        pusher: Option<UserId>,
        cause: Cause<'_>,
        updates: &[RefUpdate],
    ) -> Result<()> {
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let push_id = slath_db::refs::record_push(&mut tx, repo, pusher, cause, updates).await?;
        slath_db::jobs::enqueue(
            &mut *tx,
            &slath_db::jobs::NewJob::new(
                "default",
                crate::jobs::REF_UPDATED,
                serde_json::json!({"push_id": push_id.to_string(), "repo_id": repo.to_string()}),
            )
            .dedupe_key(format!("ref.updated:{push_id}")),
        )
        .await?;
        let (pushes, runs) = slath_db::repos::count_push_for_maintenance(&mut *tx, repo).await?;
        if pushes >= crate::jobs::MAINTENANCE_PUSHES {
            slath_db::jobs::enqueue(&mut *tx, &Self::maintenance_job(repo, runs)).await?;
        }
        tx.commit().await.map_err(ServiceError::internal)?;
        Ok(())
    }
}

/// `1536` → `1.5 KiB`.
pub(crate) fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KiB", "MiB", "GiB", "TiB"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} bytes")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Tag rules as a push checks them.
#[derive(Default)]
struct PushTagRules {
    rules: Vec<slath_db::tag_rules::TagRule>,
    /// The rules' teams the pusher is a member of.
    member_of: Vec<uuid::Uuid>,
}

#[cfg(test)]
mod size_tests {
    #[test]
    fn human_bytes_picks_a_unit() {
        assert_eq!(super::human_bytes(512), "512 bytes");
        assert_eq!(super::human_bytes(1536), "1.5 KiB");
        assert_eq!(super::human_bytes(10 * 1024 * 1024), "10.0 MiB");
    }
}
