// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The conflicts of merge requests that clients act on, with their codes
//! and the state they are about. Members name only what a reader of the
//! merge request sees with a `GET`, never text that people wrote.

use slath_db::merge_requests::MergeRequest;

use crate::{ConflictCode, ServiceError};

/// The merge request is closed or merged.
pub(crate) fn not_open(m: &MergeRequest) -> ServiceError {
    not_open_as(m, "The merge request isn't open.")
}

/// [`not_open`] with its own text.
pub(crate) fn not_open_as(m: &MergeRequest, detail: &str) -> ServiceError {
    crate::Conflict::new(ConflictCode::NotOpen, detail)
        .with("state", m.state.clone())
        .into()
}

/// Nothing was pushed for the merge request yet.
pub(crate) fn no_revision() -> ServiceError {
    ServiceError::coded(
        ConflictCode::NoRevision,
        "The merge request has no revision yet.",
    )
}

/// `expected` isn't the merge request's head.
pub(crate) fn head_moved(m: &MergeRequest, expected: &str) -> ServiceError {
    crate::Conflict::new(
        ConflictCode::HeadMoved,
        format!(
            "The merge request changed since you looked: it's at revision {} now.",
            m.revisions
        ),
    )
    .with("expected_head_oid", expected)
    .with("head_oid", m.head_oid.clone())
    .with("revision", m.revisions)
    .into()
}

/// The merge request as read again under the target's lock isn't the one
/// a merge started with: closed, merged, or pushed to meanwhile.
pub(crate) fn changed_while_merging(
    now: Option<&MergeRequest>,
    before: &MergeRequest,
) -> ServiceError {
    match now {
        Some(now) if now.state == "open" => {
            head_moved(now, before.head_oid.as_deref().unwrap_or(""))
        }
        Some(now) => not_open(now),
        None => ServiceError::NotFound,
    }
}

/// Merging `paths` conflicts.
pub(crate) fn merge_conflicts(detail: String, paths: &[String]) -> ServiceError {
    crate::Conflict::new(ConflictCode::MergeConflicts, detail)
        .with("paths", paths.to_vec())
        .into()
}

/// The branch `refname` moved while it was updated; nothing changed.
pub(crate) fn ref_moved(refname: &str, detail: &str) -> ServiceError {
    crate::Conflict::new(ConflictCode::RefMoved, detail)
        .with("ref", refname)
        .into()
}

impl crate::Services {
    /// [`not_open`] for a write the database refused because `m` was
    /// closed or merged meanwhile: with the state it has now.
    pub(crate) async fn closed_now(&self, m: &MergeRequest) -> ServiceError {
        match slath_db::merge_requests::get_by_id(&self.pool, m.id).await {
            Ok(Some(now)) => not_open(&now),
            Ok(None) => ServiceError::NotFound,
            Err(e) => e.into(),
        }
    }
}
