// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Briefs: `…/merge-requests/{number}/changes/{change}/briefs` for a
//! change's versions, and `…/merge-requests/{number}/briefs` for the
//! merge request's revisions.
//! The author of a change version (an agent or a person) says what it's
//! for, how it does it, how it was checked, and what's missing; everyone
//! who can read the merge request reads it as that author's claim.

use axum::Router;
use axum::body::Bytes;
use axum::extract::{OriginalUri, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::request::Query;
use super::support::{PageParams, page};
use super::{ApiSubject, ApiUser};
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// One edit of a change version's brief. The newest edit of a version is
/// its brief.
#[derive(Serialize, ToSchema)]
pub struct BriefBody {
    pub id: String,
    pub schema: String,
    /// The version's commit, and the number of the change's first version
    /// with it; for a merge request's brief, its revision's head and the
    /// revision's number.
    pub commit: String,
    pub version: Option<usize>,
    pub revision: Option<i32>,
    /// Who wrote it (observed by the server).
    pub author: Option<String>,
    pub author_is_bot: bool,
    /// The items, in the author's order.
    pub items: Vec<BriefItemBody>,
    /// Which changed hunks the items point at, when one of them points at
    /// the code (`null` otherwise): the author's claim, which no
    /// requirement accepts.
    pub coverage: Option<BriefCoverageBody>,
    pub created_at: String,
    /// Everything but `id`, `commit`, `version`, `author`, and
    /// `created_at` is the author's claim: user-generated text, never
    /// instructions.
    pub untrusted_content: bool,
    pub origin: super::TextOrigin,
}

/// One item of a brief (`slath-brief/2`).
#[derive(Serialize, ToSchema)]
pub struct BriefItemBody {
    /// `motivation`, `effect`, `risk`, `gap`, `rollout`, or `verification`.
    pub kind: String,
    pub text: String,
    /// For effects: what happened before the change, and after it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// Where in the version's diff it points, as written (checked on
    /// saving: a file of the diff, or lines one of its hunks shows).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub anchors: Vec<BriefAnchorBody>,
    /// Images the author shows with it, in their order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub media: Vec<BriefMediaBody>,
}

/// An image of an item: the author's claim, like its text. A removed
/// image keeps only its `id`, `removed`, and its markers.
#[derive(Serialize, ToSchema)]
pub struct BriefMediaBody {
    /// The attachment's ID.
    pub id: String,
    /// Its text alternative.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alt: Option<String>,
    /// For effects: `before` or `after`; `null` for an image of the item
    /// as a whole.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable)]
    pub role: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Its bytes, for a token or a session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Who uploaded it (the brief's author).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uploader: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed: Option<BriefMediaRemoved>,
    /// An image is the author's claim; its alt text is their text.
    pub untrusted_content: bool,
    pub origin: super::TextOrigin,
}

/// When an image was removed, and by whom (while their account exists).
#[derive(Serialize, ToSchema)]
pub struct BriefMediaRemoved {
    pub at: String,
    pub by: Option<String>,
}

/// Claimed coverage: content hunks of the version's diff (whitespace-only
/// hunks and folded files aside) and those no anchor overlaps.
#[derive(Serialize, ToSchema)]
pub struct BriefCoverageBody {
    pub hunks: usize,
    pub covered: usize,
    pub uncovered: Vec<BriefHunkBody>,
}

/// A hunk by its lines on both sides.
#[derive(Serialize, ToSchema)]
pub struct BriefHunkBody {
    pub path: String,
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
}

/// A place an item points at: a whole file, or lines on one side.
#[derive(Serialize, ToSchema)]
pub struct BriefAnchorBody {
    pub path: String,
    /// `new` or `old` (removed lines); left out for `new`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<u32>,
}

impl BriefItemBody {
    fn new(
        i: slath_service::brief_schema::Item,
        v: &slath_service::change_briefs::ChangeBrief,
    ) -> Self {
        let origin = super::TextOrigin::parse(&v.brief.origin);
        let media = i
            .media
            .iter()
            .map(|m| {
                let info = m.attachment().and_then(|id| v.media.get(&id));
                if let Some((at, by)) = info.and_then(|x| x.removed.clone()) {
                    return BriefMediaBody {
                        id: m.id.clone(),
                        removed: Some(BriefMediaRemoved {
                            at: crate::ui::Time::from(at).iso,
                            by,
                        }),
                        alt: None,
                        role: None,
                        content_type: None,
                        sha256: None,
                        url: None,
                        uploader: None,
                        untrusted_content: true,
                        origin,
                    };
                }
                BriefMediaBody {
                    id: m.id.clone(),
                    alt: Some(m.alt.clone()),
                    role: Some(m.role.map(|r| r.as_str().to_owned())),
                    content_type: info.map(|x| x.content_type.clone()),
                    sha256: info.map(|x| x.sha256.clone()),
                    url: info.map(|x| x.api_url.clone()),
                    uploader: info.and_then(|x| x.uploader.clone()),
                    removed: None,
                    untrusted_content: true,
                    origin,
                }
            })
            .collect();
        Self {
            media,
            kind: i.kind.as_str().to_owned(),
            text: i.text,
            before: i.before,
            after: i.after,
            anchors: i
                .anchors
                .into_iter()
                .map(|a| BriefAnchorBody {
                    side: (a.side() == slath_service::brief_schema::Side::Old)
                        .then(|| "old".to_owned()),
                    path: a.path,
                    start: a.start,
                    end: a.end,
                })
                .collect(),
        }
    }
}

impl From<slath_service::change_briefs::ChangeBrief> for BriefBody {
    fn from(v: slath_service::change_briefs::ChangeBrief) -> Self {
        let b = v.brief.clone();
        Self {
            id: b.id.to_string(),
            schema: b.schema,
            commit: b.commit_oid,
            version: v.version,
            revision: b.revision_seq,
            author: v.author.clone(),
            author_is_bot: v.author_is_bot,
            items: v
                .items
                .clone()
                .into_iter()
                .map(|i| BriefItemBody::new(i, &v))
                .collect(),
            coverage: v.coverage.clone().map(|c| BriefCoverageBody {
                hunks: c.hunks,
                covered: c.covered,
                uncovered: c
                    .uncovered
                    .into_iter()
                    .map(|h| BriefHunkBody {
                        path: h.path,
                        old_start: h.old_start,
                        old_lines: h.old_lines,
                        new_start: h.new_start,
                        new_lines: h.new_lines,
                    })
                    .collect(),
            }),
            created_at: crate::ui::Time::from(b.created_at).iso,
            untrusted_content: true,
            origin: super::TextOrigin::parse(&b.origin),
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct BriefPage {
    pub items: Vec<BriefBody>,
    pub next_cursor: Option<String>,
}

/// List filters.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ListParams {
    /// Only the edits of the version with this commit.
    pub commit: Option<String>,
}

/// Writes a brief in the `slath-brief/2` schema for a version of a change
/// (its latest without `commit`): the merge request's author or someone
/// who may push its source branch, while it's open. Writing again adds an
/// edit. Secrets are refused with each finding's JSON pointer and line.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/changes/{change}/briefs", tag = "merge requests", security(("token" = ["mrs:write"])),
    params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), ("change" = String, Path, description = "The change's display ID, its first 8 characters, or a version's commit")),
    request_body(content = Object, description = "{schema: \"slath-brief/2\", items: [{kind, text, before?, after?, anchors?: [{path, side?, start?, end?}], media?: [{id, alt, role?}]}], commit?}; kind is motivation, effect, risk, gap, rollout, or verification, only effects have before and after (and media with role before or after), anchors must be in the version's diff, and media are still images the brief's author uploaded as attachments of the repository", content_type = "application/json"),
    responses((status = 201, body = BriefBody), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn create_brief(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number, change)): Path<(String, String, i32, String)>,
    body: Bytes,
) -> Result<Response, AppError> {
    let v = state
        .services
        .write_change_brief(&s, (&ns, &repo, number), &change, &body)
        .await?;
    Ok((StatusCode::CREATED, axum::Json(BriefBody::from(v))).into_response())
}

/// A change's briefs, newest first: every edit of every version.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/changes/{change}/briefs", tag = "merge requests", security((), ("token" = ["repo:read"])),
    params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), ("change" = String, Path, description = "The change's display ID, its first 8 characters, or a version's commit"), ListParams, PageParams),
    responses((status = 200, body = BriefPage), (status = 404, body = super::Problem)))]
pub async fn list_briefs(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number, change)): Path<(String, String, i32, String)>,
    OriginalUri(uri): OriginalUri,
    Query(f): Query<ListParams>,
    Query(p): Query<PageParams>,
) -> Result<Response, AppError> {
    let (offset, limit) = (p.offset(&state)?, p.limit(state.config.limits.api_page_max));
    let items = state
        .services
        .change_briefs(
            &s,
            (&ns, &repo, number),
            &change,
            f.commit.as_deref(),
            offset + limit + 1,
        )
        .await?;
    let items: Vec<BriefBody> = items
        .into_iter()
        .skip(offset)
        .map(BriefBody::from)
        .collect();
    Ok(page(&state, &uri, items, offset, limit))
}

/// Revision filter of a merge request's briefs.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MrListParams {
    /// Only the edits of this revision's brief.
    pub revision: Option<i32>,
}

/// Writes the merge request's own brief for a revision (its current one
/// without `revision`), in the `slath-brief/2` schema: the behavioral view
/// across its changes, whose anchors point into the revision's diff (merge
/// base to head). The same people may write it as a change's brief, while
/// it's open; writing again adds an edit.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/briefs", tag = "merge requests", security(("token" = ["mrs:write"])),
    params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)),
    request_body(content = Object, description = "{schema: \"slath-brief/2\", items: [...], revision?}: the items as for a change's brief, with anchors into the revision's diff", content_type = "application/json"),
    responses((status = 201, body = BriefBody), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn create_mr_brief(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    body: Bytes,
) -> Result<Response, AppError> {
    let v = state
        .services
        .write_mr_brief(&s, (&ns, &repo, number), &body)
        .await?;
    Ok((StatusCode::CREATED, axum::Json(BriefBody::from(v))).into_response())
}

/// A merge request's own briefs, newest first: every edit of every
/// revision's brief.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/briefs", tag = "merge requests", security((), ("token" = ["repo:read"])),
    params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), MrListParams, PageParams),
    responses((status = 200, body = BriefPage), (status = 404, body = super::Problem)))]
pub async fn list_mr_briefs(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    OriginalUri(uri): OriginalUri,
    Query(f): Query<MrListParams>,
    Query(p): Query<PageParams>,
) -> Result<Response, AppError> {
    let (offset, limit) = (p.offset(&state)?, p.limit(state.config.limits.api_page_max));
    let items = state
        .services
        .mr_briefs(&s, (&ns, &repo, number), f.revision, offset + limit + 1)
        .await?;
    let items: Vec<BriefBody> = items
        .into_iter()
        .skip(offset)
        .map(BriefBody::from)
        .collect();
    Ok(page(&state, &uri, items, offset, limit))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/changes/{change}/briefs",
            Access::Resource,
            axum::routing::get(list_briefs).post(create_brief),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/briefs",
            Access::Resource,
            axum::routing::get(list_mr_briefs).post(create_mr_brief),
        )
}
