// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The error type of every use case.
//!
//! A resource the subject may not see is reported as [`ServiceError::NotFound`],
//! never [`ServiceError::Forbidden`]: that mapping happens here, in the
//! service layer, so no surface can leak existence by accident.

use serde::Serialize;

/// One field-level validation problem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FieldError {
    pub field: String,
    /// Stable machine-readable code, e.g. `invalid_chars`.
    pub code: String,
    /// Message for people (shown next to the field).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
}

impl FieldError {
    #[must_use]
    pub fn new(field: &str, code: &str, message: impl Into<String>) -> Self {
        Self {
            field: field.to_owned(),
            code: code.to_owned(),
            message: message.into(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("not found")]
    NotFound,
    /// Only for resources the subject can see.
    #[error("forbidden")]
    Forbidden,
    /// The owner of the repository has blocked the subject.
    #[error("blocked")]
    Blocked,
    /// Authentication is required (or the credentials are invalid).
    #[error("unauthenticated")]
    Unauthenticated,
    /// The action needs a recent re-authentication (sudo mode).
    #[error("sudo mode required")]
    SudoRequired,
    /// The repository was renamed; the subject can read it under its new name.
    #[error("moved to {namespace}/{name}")]
    Moved { namespace: String, name: String },
    #[error("conflict: {0}")]
    Conflict(Conflict),
    #[error("validation failed")]
    Invalid(Vec<FieldError>),
    #[error("rate limited")]
    RateLimited { retry_after: u64 },
    /// The account is new, and has made as many of something as it may.
    #[error("{0}")]
    NewAccount(crate::new_accounts::NewAccountLimit),
    #[error("unavailable")]
    Unavailable,
    /// The feature depends on a background migration that hasn't finished.
    #[error("still computing ({0})")]
    Computing(&'static str),
    /// Logged with the request ID; never shown to clients.
    #[error("internal error: {0}")]
    Internal(String),
}

/// The conflicts a client can act on, each with its own problem code.
/// What a client does next for each is documented, never sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictCode {
    /// Any other conflict: its detail says what happened.
    Conflict,
    /// `expected_head_oid` isn't the merge request's head.
    HeadMoved,
    /// A group merge names members or heads that aren't the group's now.
    GroupChanged,
    /// A branch moved while it was updated by compare-and-swap.
    RefMoved,
    /// Something is still running; repeat after `Retry-After`.
    Busy,
    /// The merge request, issue, or order target isn't open.
    NotOpen,
    /// The merge request has no revision yet.
    NoRevision,
    /// Nobody with write access has reviewed the newest revision.
    NotReviewed,
    /// Merging, or updating the branch, conflicts.
    MergeConflicts,
    /// Requirements are unmet at merge time.
    NotMergeable,
    /// A suggestion's lines changed since it was made.
    SuggestionOutdated,
    /// Nobody is accountable for the merge request.
    Accountable,
    /// The work order has ended.
    Ended,
    /// A work order's budget is used up.
    Budget,
    /// The issue or merge request has an open work order already.
    Target,
    /// The work order asks for no plan.
    Plan,
    /// The plan version isn't the newest.
    Version,
    /// The plan version is approved already.
    Approved,
    /// Changes to this branch land through its merge queue.
    MergeQueue,
    /// The tag of a release is gone, or points elsewhere than it did.
    TagMoved,
    /// A release has other files than the caller means to publish.
    AssetsDiffer,
    /// The repository takes merge requests from its members only.
    MembersOnly,
    /// The author has as many merge requests open as people from outside can.
    TooManyOpen,
    /// The author of a merge request hasn't disclosed AI involvement yet.
    DisclosureMissing,
    /// A private report isn't the one any more that somebody wants to
    /// publish.
    ReportChanged,
}

impl ConflictCode {
    /// Every code, for the inventory that checks the documented list.
    pub const ALL: [Self; 25] = [
        Self::Conflict,
        Self::HeadMoved,
        Self::GroupChanged,
        Self::RefMoved,
        Self::Busy,
        Self::NotOpen,
        Self::NoRevision,
        Self::NotReviewed,
        Self::MergeConflicts,
        Self::NotMergeable,
        Self::SuggestionOutdated,
        Self::Accountable,
        Self::Ended,
        Self::Budget,
        Self::Target,
        Self::Plan,
        Self::Version,
        Self::Approved,
        Self::MergeQueue,
        Self::TagMoved,
        Self::AssetsDiffer,
        Self::MembersOnly,
        Self::TooManyOpen,
        Self::DisclosureMissing,
        Self::ReportChanged,
    ];

    /// The problem document's `code`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Conflict => "conflict",
            Self::HeadMoved => "head_moved",
            Self::GroupChanged => "group_changed",
            Self::RefMoved => "ref_moved",
            Self::Busy => "busy",
            Self::NotOpen => "not_open",
            Self::NoRevision => "no_revision",
            Self::NotReviewed => "not_reviewed",
            Self::MergeConflicts => "merge_conflicts",
            Self::NotMergeable => "not_mergeable",
            Self::SuggestionOutdated => "suggestion_outdated",
            Self::Accountable => "accountable",
            Self::Ended => "ended",
            Self::Budget => "budget",
            Self::Target => "target",
            Self::Plan => "plan",
            Self::Version => "version",
            Self::Approved => "approved",
            Self::MergeQueue => "merge_queue",
            Self::TagMoved => "tag_moved",
            Self::AssetsDiffer => "assets_differ",
            Self::MembersOnly => "members_only",
            Self::TooManyOpen => "too_many_open",
            Self::DisclosureMissing => "disclosure_missing",
            Self::ReportChanged => "report_changed",
        }
    }
}

/// A conflict: its code, text for people, and the state it is about.
/// Members hold only state the caller may read, never text that people
/// or bots wrote.
#[derive(Debug, Clone)]
pub struct Conflict {
    pub code: ConflictCode,
    pub detail: String,
    pub members: serde_json::Map<String, serde_json::Value>,
}

impl Conflict {
    #[must_use]
    pub fn new(code: ConflictCode, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
            members: serde_json::Map::new(),
        }
    }

    /// Adds the member `name`.
    #[must_use]
    pub fn with(mut self, name: &str, value: impl Into<serde_json::Value>) -> Self {
        self.members.insert(name.to_owned(), value.into());
        self
    }

    /// The files that conflict, if it's about files.
    pub(crate) fn paths(&self) -> Vec<String> {
        let paths = self.members.get("paths").and_then(|p| p.as_array());
        let paths = paths.into_iter().flatten().filter_map(|p| p.as_str());
        paths.map(str::to_owned).collect()
    }
}

impl std::fmt::Display for Conflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}

impl From<Conflict> for ServiceError {
    fn from(c: Conflict) -> Self {
        Self::Conflict(c)
    }
}

impl ServiceError {
    /// A conflict without a code of its own.
    #[must_use]
    pub fn conflict(detail: String) -> Self {
        Self::Conflict(Conflict::new(ConflictCode::Conflict, detail))
    }

    /// A conflict with a code from the catalog.
    #[must_use]
    pub fn coded(code: ConflictCode, detail: impl Into<String>) -> Self {
        Self::Conflict(Conflict::new(code, detail))
    }

    /// The text for people of a conflict, for pages that show it in place.
    #[must_use]
    pub fn conflict_detail(&self) -> Option<&str> {
        match self {
            Self::Conflict(c) => Some(&c.detail),
            _ => None,
        }
    }

    #[must_use]
    pub fn invalid(field: &str, code: &str, message: impl Into<String>) -> Self {
        Self::Invalid(vec![FieldError::new(field, code, message)])
    }

    pub fn internal(e: impl std::fmt::Display) -> Self {
        Self::Internal(e.to_string())
    }
}

impl From<slath_db::DbError> for ServiceError {
    fn from(e: slath_db::DbError) -> Self {
        match e {
            slath_db::DbError::Conflict(field) => Self::conflict(field.to_owned()),
            slath_db::DbError::Sqlx(sqlx::Error::PoolTimedOut) => Self::Unavailable,
            other => Self::Internal(other.to_string()),
        }
    }
}

pub type Result<T, E = ServiceError> = std::result::Result<T, E>;
