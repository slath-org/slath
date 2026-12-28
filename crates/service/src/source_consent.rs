// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Consent to publish a less visible source: a merge request from a
//! private fork into a public repository makes the fork's commits readable
//! to everyone. Someone who can push to the fork has to agree to that, and
//! their consent lasts only as long as they can: after that, the merge
//! request keeps its last revision until someone who can agrees again. The
//! timeline holds who agreed and when.

use slath_core::authz::{Action, RepoState, Subject, Visibility};
use slath_core::ids::RepoId;
use slath_db::merge_requests::MergeRequest;

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::forks::rank;
use crate::mr_answers::Seen;

/// Why a merge request takes no new commits from its source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceWaits {
    /// Whoever agreed can't push to the source any more.
    AccessEnded,
    /// Nobody agreed since the source became as little visible as it is.
    LessVisible,
}

impl SourceWaits {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AccessEnded => "access_ended",
            Self::LessVisible => "less_visible",
        }
    }
}

const EVENT: &str = "source_published";

/// The timeline's record of an agreement; `source` names the source for
/// the one that comes with opening the merge request.
pub(crate) fn agreed(source: Option<&str>, visibility: Visibility) -> serde_json::Value {
    let mut data = serde_json::json!({ "visibility": visibility });
    if let Some(s) = source {
        data["source"] = s.into();
    }
    data
}

impl Services {
    /// Why an open merge request takes no new commits from its source;
    /// `None` if it does, or the source is no less visible or gone.
    pub async fn source_waits(&self, m: &MergeRequest) -> Result<Option<SourceWaits>> {
        self.source_waits_in(&mut Seen::default(), m).await
    }

    /// [`Self::source_waits`], as part of an answer about several.
    pub(crate) async fn source_waits_in(
        &self,
        seen: &mut Seen,
        m: &MergeRequest,
    ) -> Result<Option<SourceWaits>> {
        let Some(source) = m
            .source_repo_id
            .filter(|s| *s != m.repo_id && m.state == "open")
        else {
            return Ok(None);
        };
        let Some(from) = self.seen_repo(seen, source).await? else {
            return Ok(None);
        };
        let (state, visibility) = (from.state, from.visibility);
        let into = self.seen_repo(seen, m.repo_id).await?;
        let into = into.ok_or(ServiceError::NotFound)?.visibility;
        let gone = !matches!(state, RepoState::Active | RepoState::Archived);
        if gone || rank(visibility) >= rank(into) {
            return Ok(None);
        }
        let id = *m.id.as_uuid();
        let Some((by, data)) =
            slath_db::issues::latest_event(&self.pool, "merge_request", id, EVENT).await?
        else {
            return Ok(Some(SourceWaits::LessVisible));
        };
        // They agreed to publish what was, say, internal then.
        let then: Option<Visibility> = data
            .get("visibility")
            .and_then(|v| serde_json::from_value(v.clone()).ok());
        if then.is_none_or(|v| rank(visibility) < rank(v)) {
            return Ok(Some(SourceWaits::LessVisible));
        }
        Ok((!self.user_can_push(by, source).await?).then_some(SourceWaits::AccessEnded))
    }

    /// Whether the subject may agree to publish a merge request's source:
    /// they can push to it, and open merge requests from it here.
    pub async fn may_publish_source(&self, subject: &Subject, m: &MergeRequest) -> Result<bool> {
        let Some(source) = m.source_repo_id else {
            return Ok(false);
        };
        for (repo, action) in [
            (source, Action::RepoPush),
            (m.repo_id, Action::MrCreateFork),
        ] {
            if !self.allows(subject, repo, action).await? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    async fn allows(&self, subject: &Subject, repo: RepoId, action: Action) -> Result<bool> {
        match self.repo_access_by_id(subject, repo, action).await {
            Ok(_) => Ok(true),
            Err(ServiceError::NotFound | ServiceError::Forbidden | ServiceError::Blocked) => {
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }

    /// Agrees that the commits of a merge request's source become readable
    /// to everyone who can read the target, so that it goes on. The
    /// timeline records it.
    pub async fn publish_source(
        &self,
        subject: &Subject,
        ns: &str,
        repo: &str,
        number: i32,
    ) -> Result<()> {
        let (a, m) = self.mr(subject, ns, repo, number).await?;
        self.authorize(subject, &a, Action::MrCreateFork)?;
        self.require_confirmed(subject).await?;
        if !self.may_publish_source(subject, &m).await? {
            return Err(ServiceError::Forbidden);
        }
        let (Some(source), Some(_)) = (m.source_repo_id, self.source_waits(&m).await?) else {
            return Err(ServiceError::conflict(
                "This merge request already takes new commits from its source.".to_owned(),
            ));
        };
        let from = slath_db::repos::get(&self.pool, source)
            .await?
            .ok_or(ServiceError::NotFound)?;
        let Subject::User { id: user, .. } = subject else {
            return Err(ServiceError::Unauthenticated);
        };
        slath_db::issues::insert_event(
            &self.pool,
            a.repo.id,
            "merge_request",
            *m.id.as_uuid(),
            Some(*user),
            EVENT,
            &agreed(None, from.visibility),
        )
        .await?;
        self.audit(
            subject,
            "mr.publish_source",
            crate::audit::Target::new("merge_request", Some(*m.id.as_uuid()))
                .in_repo(*a.repo.id.as_uuid()),
            serde_json::json!({"number": number, "source_repo": source.to_string()}),
        )
        .await;
        // What was pushed meanwhile.
        let job = slath_db::jobs::NewJob::new(
            "default",
            crate::merge_requests::MR_FETCH,
            serde_json::json!({"mr_id": m.id.to_string(), "pusher": null}),
        );
        slath_db::jobs::enqueue(&self.pool, &job).await?;
        Ok(())
    }
}
