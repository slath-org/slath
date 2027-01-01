// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `/repos/{ns}/{repo}/merge-requests`: merge requests, their revisions,
//! and their comments.

use axum::Router;
use axum::extract::{OriginalUri, Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::{Deserialize, Serialize};
use slath_markup::refs::RefContext;
use slath_service::issues::TimelineItem;
use slath_service::labels::FilterInput;
use slath_service::merge_requests::{MrTimelineItem, NewMr};
use slath_service::mr_changes::{Outcome, Rebind};
use slath_service::outside::CloseReason;
use utoipa::{IntoParams, ToSchema};

use super::issues::SORTS;
use super::request::{Json, OptionalJson, Query, one_of};
use super::support::{PageParams, page};
use super::{ApiSubject, ApiUser};
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

fn ts(t: time::OffsetDateTime) -> String {
    crate::ui::Time::from(t).iso
}

#[derive(Serialize, ToSchema)]
pub struct MergeRequest {
    pub number: i32,
    /// Always `true`: this object's text is user-generated.
    pub untrusted_content: bool,
    /// Who wrote it.
    pub origin: super::TextOrigin,
    pub title: String,
    /// Markdown source.
    pub description: String,
    /// The description rendered for the caller.
    pub description_html: String,
    /// `open`, `merged`, or `closed`.
    pub state: String,
    pub draft: bool,
    /// The attention gate: `triage` (from outside, until a member accepts
    /// it), `iterating` (a bot's merge request, until it's
    /// marked ready), `waiting_for_checks` (marked ready; reviewers are
    /// asked once the required checks pass on the head), or `ready`.
    pub attention: String,
    /// Why a member closed it, if they said so: `policy`, `not_planned`,
    /// `duplicate`, or `spam`.
    pub close_reason: Option<String>,
    /// `None` for deleted accounts.
    pub author: Option<String>,
    /// `ns/name` of the source repository: this repository or a fork in
    /// its network. `None` once that fork is deleted.
    pub source_repo: Option<String>,
    pub source_branch: String,
    /// The source is one of the repository's change sources: a branch
    /// under its change source prefix (such as jj's `push-*` bookmarks)
    /// that opened this merge request when pushed and is deleted when it
    /// merges or closes.
    pub change_source: bool,
    pub target_branch: String,
    /// Fork merge requests: writers of this repository may push to the
    /// source branch while the merge request is open.
    pub allow_maintainer_edits: bool,
    /// Fork merge requests: a source head this repository's push protection
    /// held back. It isn't fetched, and the merge request keeps its previous
    /// revision until the findings are removed or allowed.
    pub held_source: Option<HeldSource>,
    /// Merge requests from a less visible repository: why new commits
    /// there aren't taken over, so that the merge request keeps its current
    /// revision. `access_ended`: whoever agreed to publish them can't push
    /// there any more; `less_visible`: the source became less visible, and
    /// nobody has agreed since. Someone who can push there agrees again
    /// with `publish_source` when editing the merge request.
    pub source_waits: Option<String>,
    /// Head commit of the current revision.
    pub head_oid: Option<String>,
    /// Number of revisions (pushes that changed the source).
    pub revisions: i32,
    pub comments: i64,
    pub created_at: String,
    pub updated_at: String,
    pub closed_at: Option<String>,
    pub merged_at: Option<String>,
    /// Once it's merged: the commit that the target branch was at then, such
    /// as the merge commit.
    pub merged_oid: Option<String>,
    /// Merge when ready, if set.
    pub auto_merge: Option<AutoMergeJson>,
    /// Its place in the merge queue of its target, if it waits there.
    pub queue: Option<super::merge_queue::QueueEntry>,
    /// The person who answers for it; null while nobody does, which keeps
    /// it from being marked ready or merged.
    pub accountable: Option<AccountableBody>,
}

/// The accountable person of a merge request. Their approval never counts
/// for it.
#[derive(Serialize, ToSchema)]
pub struct AccountableBody {
    pub name: String,
    /// `author`, `work_order` (who delegated its work order), `bot_owner`
    /// (who owns its bot), `taken` (took responsibility), or `accepted`
    /// (accepted a handover).
    pub how: String,
    /// The work order's number, for `work_order`.
    pub work_order: Option<i32>,
    /// The person a pending handover waits for.
    pub offered_to: Option<String>,
}

pub(crate) fn accountable_json(
    a: slath_service::accountable::Accountable,
) -> Option<AccountableBody> {
    let offered_to = a.offered_to.map(|(_, n)| n);
    a.person.map(|p| AccountableBody {
        name: p.name,
        how: p.how.to_owned(),
        work_order: p.order,
        offered_to,
    })
}

/// Merge when ready: it merges as `set_by` with `strategy` once every
/// requirement is met.
#[derive(Serialize, ToSchema)]
pub struct AutoMergeJson {
    pub strategy: String,
    /// `None` for deleted accounts.
    pub set_by: Option<String>,
    pub set_at: String,
    /// The only commit it merges.
    pub head_oid: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct HeldSource {
    /// The source head that wasn't fetched.
    pub head: String,
    /// Why the scan couldn't finish, if it couldn't.
    pub incomplete: Option<String>,
    pub findings: Vec<HeldFinding>,
}

/// A possible secret, redacted: the excerpt keeps four characters of it.
#[derive(Serialize, ToSchema)]
pub struct HeldFinding {
    pub rule: String,
    pub description: String,
    /// `file`, `commit_message`, or `tag_message`.
    pub place: String,
    /// The commit or tag object it's in.
    pub object: String,
    pub path: Option<String>,
    pub line: usize,
    pub excerpt: String,
    pub fingerprint: String,
}

fn held_json(h: slath_service::push_protection::HeldSource) -> HeldSource {
    HeldSource {
        head: h.head,
        incomplete: h.incomplete,
        findings: h
            .findings
            .into_iter()
            .map(|f| HeldFinding {
                rule: f.rule,
                description: f.description,
                place: f.place,
                object: f.object,
                path: f.path,
                line: f.line,
                excerpt: f.excerpt,
                fingerprint: f.fingerprint,
            })
            .collect(),
    }
}

fn mr_json(
    m: slath_db::merge_requests::MergeRequest,
    html: String,
    more: slath_service::mr_answers::Details,
) -> MergeRequest {
    MergeRequest {
        source_waits: more.source_waits.map(|w| w.as_str().to_owned()),
        accountable: accountable_json(more.accountable),
        change_source: more.is_change_source,
        untrusted_content: true,
        origin: m.origin.into(),
        auto_merge: more.auto_merge.map(|a| AutoMergeJson {
            strategy: a.strategy,
            set_by: a.by,
            set_at: ts(a.at),
            head_oid: a.head_oid,
        }),
        queue: more.queued.map(Into::into),
        held_source: slath_service::push_protection::HeldSource::of(&m).map(held_json),
        source_repo: more.source_name,
        allow_maintainer_edits: m.allow_maintainer_edits,
        source_branch: m.source_branch(),
        number: m.number,
        title: m.title,
        description: m.description,
        description_html: html,
        state: m.state,
        draft: m.draft,
        attention: m.attention,
        close_reason: m.close_reason,
        author: m.author,
        target_branch: m.target_branch,
        head_oid: m.head_oid,
        revisions: m.revisions,
        comments: m.comments,
        created_at: ts(m.created_at),
        updated_at: ts(m.updated_at),
        closed_at: m.closed_at.map(ts),
        merged_at: m.merged_at.map(ts),
        merged_oid: m.merged_oid,
    }
}

pub(crate) async fn render(
    state: &AppState,
    s: &slath_core::authz::Subject,
    ns: &str,
    repo: &str,
    m: slath_db::merge_requests::MergeRequest,
) -> Result<MergeRequest, AppError> {
    let mut one = render_all(state, s, (ns, repo), vec![m]).await?;
    one.pop()
        .ok_or_else(|| slath_service::ServiceError::NotFound.into())
}

/// The merge requests of one repository as an answer has them.
async fn render_all(
    state: &AppState,
    s: &slath_core::authz::Subject,
    (ns, repo): (&str, &str),
    mrs: Vec<slath_db::merge_requests::MergeRequest>,
) -> Result<Vec<MergeRequest>, AppError> {
    let ctx = RefContext {
        ns: ns.to_owned(),
        repo: repo.to_owned(),
    };
    let details = state.services.mr_answers(&mrs).await?;
    let mut all = Vec::with_capacity(mrs.len());
    for (m, more) in mrs.into_iter().zip(details) {
        let html = state
            .services
            .render_markdown(s, Some(&ctx), &m.description);
        let html = html.await?;
        all.push(mr_json(m, html, more));
    }
    Ok(all)
}

#[derive(Serialize, ToSchema)]
pub struct MrPage {
    pub items: Vec<MergeRequest>,
    pub next_cursor: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MrQuery {
    /// `open` (default), `merged`, `closed`, or `all`.
    pub state: Option<String>,
    /// `created` (default) or `updated`.
    pub sort: Option<String>,
    /// Comma-separated label names; merge requests must have all of them.
    pub labels: Option<String>,
    /// Username.
    pub assignee: Option<String>,
    /// Username.
    pub author: Option<String>,
    /// Milestone title.
    pub milestone: Option<String>,
    /// A project's name: merge requests whose current revision changes a
    /// file in its folder, as the default branch defines it now. An
    /// unknown name is 422.
    pub project: Option<String>,
    /// `yes` or `no`: with or without AI involvement that Slath observed
    /// (a bot's commits in the current revision, or context records you
    /// can see). Merge requests whose current revision predates Slath
    /// 0.4.0 match neither.
    pub observed: Option<String>,
    /// `yes` or `no`: with or without claimed AI involvement (a disclosure
    /// other than "none", or commit trailers in the current revision).
    pub claimed: Option<String>,
    /// `triage`: those from outside that wait for a member to accept them.
    /// Only members get them, and without this parameter, none are listed
    /// but your own.
    pub attention: Option<String>,
}

/// `yes`, `no`, or nothing, for the query parameter `field`.
fn yes_no(field: &str, v: Option<&str>) -> Result<Option<bool>, AppError> {
    match v {
        None | Some("") => Ok(None),
        Some("yes") => Ok(Some(true)),
        Some("no") => Ok(Some(false)),
        Some(_) => {
            Err(slath_service::ServiceError::invalid(field, "invalid", "Use yes or no.").into())
        }
    }
}

/// A repository's merge requests, newest first.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/merge-requests", tag = "merge requests", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), MrQuery, PageParams),
    responses((status = 200, body = MrPage), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn list_mrs(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
    OriginalUri(uri): OriginalUri,
    Query(q): Query<MrQuery>,
    Query(p): Query<PageParams>,
) -> Result<Response, AppError> {
    let (offset, limit) = (p.offset(&state)?, p.limit(state.config.limits.api_page_max));
    let filter = FilterInput {
        state: one_of("state", q.state, &["open", "merged", "closed", "all"])?
            .or_else(|| Some("open".to_owned())),
        sort_updated: one_of("sort", q.sort, SORTS)?.as_deref() == Some("updated"),
        labels: q
            .labels
            .as_deref()
            .unwrap_or("")
            .split(',')
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect(),
        assignee: q.assignee,
        author: q.author,
        milestone: q.milestone,
        project: q.project,
    };
    let involvement = (
        yes_no("observed", q.observed.as_deref())?,
        yes_no("claimed", q.claimed.as_deref())?,
    );
    let triage = match q.attention.as_deref() {
        None | Some("") => false,
        Some("triage") => true,
        Some(_) => {
            let why = "Use triage, or leave it out.";
            return Err(slath_service::ServiceError::invalid("attention", "invalid", why).into());
        }
    };
    let (_, items, _) = state
        .services
        .mr_list(
            &s,
            &ns,
            &repo,
            &filter,
            involvement,
            triage,
            (offset as i64, limit as i64 + 1),
        )
        .await?;
    let out = render_all(&state, &s, (&ns, &repo), items).await?;
    Ok(page(&state, &uri, out, offset, limit))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewMergeRequest {
    /// `ns/name` of a repository in this repository's fork network that
    /// you can push to. Default: this repository.
    #[serde(default)]
    pub source_repo: String,
    #[serde(default)]
    pub source_branch: String,
    /// Default: the repository's default branch.
    pub target_branch: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub draft: bool,
    /// Usernames.
    #[serde(default)]
    pub reviewers: Vec<String>,
    /// Usernames.
    #[serde(default)]
    pub assignees: Vec<String>,
    /// Label names.
    #[serde(default)]
    pub labels: Vec<String>,
    /// Milestone title.
    pub milestone: Option<String>,
    /// Default: the repository's setting.
    pub delete_source_on_merge: Option<bool>,
    /// Fork merge requests: let writers of this repository push to the
    /// source branch while the merge request is open. Default: true.
    pub allow_maintainer_edits: Option<bool>,
    /// Required when the source repository is less visible than this one:
    /// confirms that its commits become readable to this repository's
    /// readers.
    #[serde(default)]
    pub publish_source: bool,
}

/// Opens a merge request from a branch of this repository or of a fork in
/// its network.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/merge-requests", tag = "merge requests", security(("token" = ["mrs:write"])), params(("ns" = String, Path), ("repo" = String, Path)), request_body = NewMergeRequest,
    responses((status = 201, body = MergeRequest), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn create_mr(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
    Json(b): Json<serde_json::Value>,
) -> Result<(StatusCode, Json<MergeRequest>), AppError> {
    super::support::may_write_merge_requests(&state, &s, &ns, &repo).await?;
    let b: NewMergeRequest = super::support::strict_body(b)?;
    let m = state
        .services
        .create_mr(
            &s,
            &ns,
            &repo,
            &NewMr {
                source_repo: b.source_repo,
                allow_maintainer_edits: b.allow_maintainer_edits,
                publish_source: b.publish_source,
                source_branch: b.source_branch,
                target_branch: b.target_branch.unwrap_or_default(),
                title: b.title,
                description: b.description,
                draft: b.draft,
                reviewers: b.reviewers,
                assignees: b.assignees,
                labels: b.labels,
                milestone: b.milestone,
                delete_source_on_merge: b.delete_source_on_merge,
                by_push: false,
            },
        )
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(render(&state, &s, &ns, &repo, m).await?),
    ))
}

/// The current revision's diff from its merge base, as plain text (`git diff`).
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/diff", tag = "merge requests", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)),
    responses((status = 200, content_type = "text/plain", body = String), (status = 404, body = super::Problem), (status = 413, body = super::Problem)))]
pub async fn get_mr_diff(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, n)): Path<(String, String, i32)>,
) -> Result<Response, AppError> {
    crate::plain::merge_request(&state, &s, (&ns, &repo, n), crate::plain::Format::Diff).await
}

/// The current revision's commits as patch mails, as plain text (`git format-patch`).
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/patch", tag = "merge requests", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)),
    responses((status = 200, content_type = "text/plain", body = String), (status = 404, body = super::Problem), (status = 413, body = super::Problem)))]
pub async fn get_mr_patch(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, n)): Path<(String, String, i32)>,
) -> Result<Response, AppError> {
    crate::plain::merge_request(&state, &s, (&ns, &repo, n), crate::plain::Format::Patch).await
}

/// One merge request.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}", tag = "merge requests", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)),
    responses((status = 200, body = MergeRequest), (status = 404, body = super::Problem)))]
pub async fn get_mr(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number)): Path<(String, String, i32)>,
) -> Result<Json<MergeRequest>, AppError> {
    let (_, m) = state.services.mr(&s, &ns, &repo, number).await?;
    Ok(Json(render(&state, &s, &ns, &repo, m).await?))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateMergeRequest {
    pub title: Option<String>,
    pub description: Option<String>,
    /// `open` or `closed`.
    pub state: Option<String>,
    /// With `state: "closed"`, why (members): `policy`, `not_planned`,
    /// `duplicate`, or `spam`. Only a member can reopen it then.
    pub close_reason: Option<String>,
    pub draft: Option<bool>,
    /// Fork merge requests: let writers of this repository push to the
    /// source branch. Only someone who can push to the source may change it.
    pub allow_maintainer_edits: Option<bool>,
    /// `true` agrees that the commits of a less visible source become
    /// readable to everyone who can read this repository, for a merge
    /// request with `source_waits`. Only someone who can push to the
    /// source can agree.
    pub publish_source: Option<bool>,
}

/// Edits, closes or reopens, or marks a merge request draft or ready
/// (author or triage); turns edits by maintainers on or off (whoever can
/// push to a fork source).
#[utoipa::path(patch, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}", tag = "merge requests", security(("token" = ["mrs:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)), request_body = UpdateMergeRequest,
    responses((status = 200, body = MergeRequest), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn update_mr(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Json(b): Json<serde_json::Value>,
) -> Result<Json<MergeRequest>, AppError> {
    super::support::may_write_merge_requests(&state, &s, &ns, &repo).await?;
    let b: UpdateMergeRequest = super::support::strict_body(b)?;
    let (_, cur) = state.services.mr(&s, &ns, &repo, number).await?;
    if b.title.is_some() || b.description.is_some() {
        let title = b.title.unwrap_or(cur.title);
        let description = b.description.unwrap_or(cur.description);
        state
            .services
            .edit_mr(&s, &ns, &repo, number, &title, &description)
            .await?;
    }
    if let Some(d) = b.draft {
        state
            .services
            .set_mr_draft(&s, &ns, &repo, number, d)
            .await?;
    }
    if let Some(allow) = b.allow_maintainer_edits {
        state
            .services
            .set_maintainer_edits(&s, &ns, &repo, number, allow)
            .await?;
    }
    if b.publish_source == Some(true) {
        state
            .services
            .publish_source(&s, &ns, &repo, number)
            .await?;
    }
    if let Some(st) = b.state.as_deref() {
        let open = match st {
            "open" => true,
            "closed" => false,
            _ => {
                return Err(slath_service::ServiceError::invalid(
                    "state",
                    "invalid",
                    "Use open or closed.",
                )
                .into());
            }
        };
        let services = &state.services;
        match b.close_reason.as_deref() {
            Some(why) if !open => {
                let why = CloseReason::parse(why)?;
                services
                    .close_mr_because(&s, &ns, &repo, number, why)
                    .await?;
            }
            _ => {
                services.set_mr_open(&s, &ns, &repo, number, open).await?;
            }
        }
    }
    let (_, m) = state.services.mr(&s, &ns, &repo, number).await?;
    Ok(Json(render(&state, &s, &ns, &repo, m).await?))
}

#[derive(Serialize, ToSchema)]
pub struct MrComment {
    pub id: String,
    /// Always `true`: this object's text is user-generated.
    pub untrusted_content: bool,
    /// Who wrote it.
    pub origin: super::TextOrigin,
    pub author: Option<String>,
    pub body: String,
    pub body_html: String,
    pub created_at: String,
    pub edited_at: Option<String>,
}

/// The conversation's comments, oldest first.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/comments", tag = "merge requests", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)),
    responses((status = 200, body = Vec<MrComment>), (status = 404, body = super::Problem)))]
pub async fn list_mr_comments(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number)): Path<(String, String, i32)>,
) -> Result<Json<Vec<MrComment>>, AppError> {
    let (a, m) = state.services.mr(&s, &ns, &repo, number).await?;
    let items = state
        .services
        .mr_timeline(&s, &a, &m)
        .await?
        .into_iter()
        .filter_map(|i| match i {
            MrTimelineItem::Comment(TimelineItem::Comment {
                comment,
                html,
                hidden,
                ..
            }) if comment.deleted_at.is_none() && !(hidden && html.is_empty()) => Some(MrComment {
                untrusted_content: true,
                origin: comment.origin.into(),
                id: comment.id.to_string(),
                author: comment.author,
                body: comment.body,
                body_html: html,
                created_at: ts(comment.created_at),
                edited_at: comment.edited_at.map(ts),
            }),
            _ => None,
        })
        .collect();
    Ok(Json(items))
}

#[derive(Deserialize, ToSchema)]
pub struct MrCommentBody {
    #[serde(default)]
    pub body: String,
}

/// Comments on a merge request.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/comments", tag = "merge requests", security(("token" = ["mrs:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)), request_body = MrCommentBody,
    responses((status = 201, body = MrComment), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn create_mr_comment(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Json(b): Json<MrCommentBody>,
) -> Result<(StatusCode, Json<MrComment>), AppError> {
    let c = state
        .services
        .add_mr_comment(&s, &ns, &repo, number, &b.body)
        .await?;
    let ctx = RefContext {
        ns: ns.clone(),
        repo: repo.clone(),
    };
    let html = state
        .services
        .render_markdown(&s, Some(&ctx), &c.body)
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(MrComment {
            untrusted_content: true,
            origin: c.origin.into(),
            id: c.id.to_string(),
            author: c.author,
            body: c.body,
            body_html: html,
            created_at: ts(c.created_at),
            edited_at: c.edited_at.map(ts),
        }),
    ))
}

/// One commit of the current revision and the change it belongs to.
#[derive(Serialize, ToSchema)]
pub struct StackEntry {
    /// 0 is the bottom of the stack.
    pub position: i32,
    pub commit_oid: String,
    /// The change's ID in jj's format; null while unresolved.
    pub change_id: Option<String>,
    /// `new`, `confirmed`, `inferred`, or `unresolved`.
    pub binding: String,
    /// `alias`, `patch`, `content`, `aliases-conflict`, `duplicate-id`,
    /// `split`, `join`, or `resolved`.
    pub reason: Option<String>,
    /// Changes it may continue (new) or must pick from (unresolved).
    pub candidates: Vec<String>,
    /// jj recorded a conflict in this commit.
    pub conflicted: bool,
    /// Versions of its change in earlier revisions.
    pub earlier_versions: usize,
    /// Other open merge requests of the repository with one of its IDs.
    pub also_in: Vec<i32>,
    /// Its change's state: `active`, or `merged` once it reached the
    /// target by a push; null while unresolved.
    pub change_state: Option<String>,
    /// What this revision did to its change, compared with the previous
    /// revision that had changes: `new`, `unchanged` (only rebased),
    /// `updated`, `returned` (back after a revision without it), or
    /// `unresolved`.
    pub outcome: String,
    /// For `returned`: the revision that removed it.
    pub removed_in: Option<i32>,
}

/// A change without a version in the current revision.
#[derive(Serialize, ToSchema)]
pub struct RemovedChange {
    pub change_id: String,
    /// The first revision without it.
    pub removed_in: i32,
}

/// The changes of a merge request's current revision.
#[derive(Serialize, ToSchema)]
pub struct MrStack {
    /// The current revision; null before the first.
    pub revision: Option<i32>,
    /// Empty when the revision can only be reviewed as a whole.
    pub entries: Vec<StackEntry>,
    /// IDs of the changes without a version in the current revision
    /// (abandoned, squashed, or rewritten without an ID), except those
    /// that landed.
    pub removed: Vec<String>,
    /// The same changes with the revision that removed each.
    pub removed_changes: Vec<RemovedChange>,
    /// An unresolved or conflicted commit blocks merging.
    pub merge_blocked: bool,
}

/// The changes of the current revision: each commit with its change ID
/// and how it was matched.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/stack", tag = "merge requests", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)),
    responses((status = 200, body = MrStack), (status = 404, body = super::Problem)))]
pub async fn get_stack(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number)): Path<(String, String, i32)>,
) -> Result<Json<MrStack>, AppError> {
    let (_, m) = state.services.mr(&s, &ns, &repo, number).await?;
    let st = state.services.mr_stack(&m).await?;
    Ok(Json(MrStack {
        revision: st.revision,
        merge_blocked: st.blocks_merge(),
        removed: st.removed.iter().map(|r| r.display_id.clone()).collect(),
        removed_changes: st
            .removed
            .into_iter()
            .map(|r| RemovedChange {
                change_id: r.display_id,
                removed_in: r.removed_in,
            })
            .collect(),
        entries: st
            .entries
            .into_iter()
            .map(|e| StackEntry {
                position: e.position,
                commit_oid: e.commit_oid,
                change_id: e.display_id,
                binding: e.binding,
                reason: e.reason,
                candidates: e.candidates,
                conflicted: e.conflicted,
                earlier_versions: e.earlier_versions,
                also_in: e.also_in,
                change_state: e.change_state,
                outcome: e.outcome.as_str().to_owned(),
                removed_in: match e.outcome {
                    Outcome::Returned { removed_in } => Some(removed_in),
                    _ => None,
                },
            })
            .collect(),
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct BindBody {
    /// The change to continue (its ID), or null for a new change.
    #[serde(default)]
    pub change: Option<String>,
}

/// Binds a commit of the current revision by hand: picks a change for an
/// unresolved commit, splits a continued change into a new one
/// (`change: null`), or joins a new change to a removed one. Open to the
/// author and anyone who can push the source; audited.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/stack/{position}/bind", tag = "merge requests", security(("token" = ["mrs:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), ("position" = i32, Path)), request_body = BindBody,
    responses((status = 200, body = MrStack), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn bind_change(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number, position)): Path<(String, String, i32, i32)>,
    Json(b): Json<BindBody>,
) -> Result<Json<MrStack>, AppError> {
    let to = b.change.map_or(Rebind::New, Rebind::Change);
    state
        .services
        .rebind_change(&s, (&ns, &repo, number), position, &to)
        .await?;
    get_stack(State(state), ApiSubject(s), Path((ns, repo, number))).await
}

/// A review of a merge request.
#[derive(Serialize, ToSchema)]
pub struct MrReview {
    pub id: String,
    /// Always `true`: this object's text is user-generated.
    pub untrusted_content: bool,
    /// Who wrote it.
    pub origin: super::TextOrigin,
    /// The revision it was submitted on.
    pub revision: i32,
    pub reviewer: Option<String>,
    /// `approve`, `request_changes`, or `comment`.
    pub verdict: String,
    pub body: String,
    pub created_at: String,
    /// The reviewer's current verdict (on this revision, or carried over a
    /// rebase that kept every patch).
    pub counts: bool,
    /// An approval or request for changes made stale by later changes.
    pub stale: bool,
    /// The change it reviews (its version in `revision`); null for a
    /// review of the whole revision.
    pub change_id: Option<String>,
    /// An approval that leaves the decision to this user or team (`org/team`):
    /// the reviewer's claim, which never counts. Null for other reviews, and
    /// once the user or team is deleted.
    pub defer_to: Option<String>,
    /// Whether it's such a deferring approval (also after its user or team was
    /// deleted).
    pub deferred: bool,
}

impl From<slath_service::mr_reviews::ReviewView> for MrReview {
    fn from(v: slath_service::mr_reviews::ReviewView) -> Self {
        Self {
            untrusted_content: true,
            origin: v.review.origin.into(),
            id: v.review.id.to_string(),
            revision: v.review.revision_seq,
            reviewer: v.review.reviewer,
            verdict: v.review.verdict,
            body: v.review.body,
            created_at: ts(v.review.created_at),
            counts: v.counts,
            stale: v.stale,
            change_id: v.review.change,
            defer_to: v.review.defer_to,
            deferred: v.review.deferred,
        }
    }
}

/// The reviews of a merge request, oldest first.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/reviews", tag = "merge requests", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)),
    responses((status = 200, body = Vec<MrReview>), (status = 404, body = super::Problem)))]
pub async fn list_reviews(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number)): Path<(String, String, i32)>,
) -> Result<Json<Vec<MrReview>>, AppError> {
    let (_, m) = state.services.mr(&s, &ns, &repo, number).await?;
    let reviews = state.services.mr_reviews(&m).await?;
    Ok(Json(reviews.into_iter().map(Into::into).collect()))
}

#[derive(Deserialize, ToSchema)]
pub struct NewReview {
    /// `approve`, `request_changes`, or `comment` (default); or
    /// `accountable_review`: the repository's one maintainer's review of
    /// the exact head under the one-maintainer policy, also of their own
    /// merge request (never an approval; `change` can't be given).
    #[serde(default = "comment")]
    pub verdict: String,
    #[serde(default)]
    pub body: String,
    /// Review one change: its ID (at least the first 8 characters). Its
    /// version in the current revision is reviewed, and an approval counts
    /// for that change only, while it keeps its patch. Omitted: the whole
    /// revision.
    #[serde(default)]
    pub change: Option<String>,
    /// With `approve`: leave the decision to this user or team (`org/team`). The
    /// approval never counts, and they're asked to review. The user needs read access and
    /// can't be the reviewer or the author; a team must belong to the repository's
    /// organization.
    #[serde(default)]
    pub defer_to: Option<String>,
}

fn comment() -> String {
    "comment".to_owned()
}

/// Reviews the current revision, or one change of it. The author may only comment (or, as the
/// one maintainer under the one-maintainer policy, record `accountable_review`); a comment
/// needs a body.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/reviews", tag = "merge requests", security(("token" = ["mrs:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)), request_body = NewReview,
    responses((status = 201, body = MrReview), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn create_review(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Json(b): Json<NewReview>,
) -> Result<(StatusCode, Json<MrReview>), AppError> {
    let r = state
        .services
        .submit_review(
            &s,
            (&ns, &repo, number),
            &b.verdict,
            &b.body,
            (b.change.as_deref(), b.defer_to.as_deref()),
        )
        .await?;
    let (_, m) = state.services.mr(&s, &ns, &repo, number).await?;
    let v = state
        .services
        .mr_reviews(&m)
        .await?
        .into_iter()
        .find(|v| v.review.id == r.id)
        .ok_or_else(AppError::not_found)?;
    Ok((StatusCode::CREATED, Json(v.into())))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Reviewers {
    /// User names, and `org/team` for teams of the repository's
    /// organization.
    #[serde(default)]
    pub reviewers: Vec<String>,
}

/// Sets who is asked to review (the author or triagers).
#[utoipa::path(put, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/reviewers", tag = "merge requests", security(("token" = ["mrs:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)), request_body = Reviewers,
    responses((status = 200, body = Reviewers), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn put_reviewers(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Json(b): Json<Reviewers>,
) -> Result<Json<Reviewers>, AppError> {
    state
        .services
        .set_mr_reviewers(&s, (&ns, &repo, number), &b.reviewers)
        .await?;
    let (_, m) = state.services.mr(&s, &ns, &repo, number).await?;
    let (_, reviewers, _, _) = state.services.mr_details(&m).await?;
    Ok(Json(Reviewers {
        reviewers: reviewers.into_iter().map(|(n, _)| n).collect(),
    }))
}

/// One requirement of the merge box.
#[derive(Serialize, ToSchema)]
pub struct Requirement {
    /// `open`, `draft`, `iterating`, `accountable`, `tier`, `approvals`,
    /// `changes_requested`, `up_to_date`, `threads`, or `identity`, among
    /// others.
    pub key: String,
    /// `met`, `unmet`, or `pending`.
    pub state: String,
    pub reason: String,
    /// What fixes it.
    pub fix_action: Option<String>,
}

/// The merge box as data.
#[derive(Serialize, ToSchema)]
pub struct MergeabilityBody {
    pub mergeable: bool,
    pub requirements: Vec<Requirement>,
    /// The source contains the target's head; if not, `update-branch`
    /// brings it up to date.
    pub up_to_date: bool,
    /// What the counting approvers had viewed when they approved; absent
    /// without counting approvals.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coverage: Option<CoverageBody>,
    /// The one-maintainer policy of the target's protection; null without
    /// the setting.
    pub one_maintainer: Option<OneMaintainerBody>,
    /// The facts of what would land: the current revision's whole diff,
    /// or the diff up to `upto_change`; null without a revision.
    pub facts: Option<FactsBody>,
    /// The person who answers for the merge request; null while nobody
    /// does (the requirement `accountable` is then unmet).
    pub accountable: Option<AccountableBody>,
    /// The review tier of what would land, the most demanding of its
    /// changes'; null when the target's protection has no tiers.
    pub tier: Option<MergeTierBody>,
    /// The review it would land with: `independent` (every change has a
    /// counting approval), `accountable` (the accountable person's review
    /// counts, as under the one-maintainer policy), or `none`.
    pub review: String,
    /// The owners of the areas what would land touches (`OWNERS.toml` on
    /// the default branch); null when the requirement `owners` doesn't
    /// apply.
    pub owners: Option<OwnersBody>,
    /// Whom it waits on, oldest first: pending reviewers since they were
    /// asked, and the author since the newest request for changes while
    /// one blocks it. Empty for a draft or a merge request that isn't open.
    pub waiting_on: Vec<WaitingOnBody>,
}

/// A person or team a merge request waits on.
#[derive(Serialize, ToSchema)]
pub struct WaitingOnBody {
    /// `reviewer` or `author`.
    pub kind: String,
    /// The user's name; null for a team.
    pub user: Option<String>,
    /// The team as `org/team`; null for a user.
    pub team: Option<String>,
    /// Since when (RFC 3339).
    pub since: String,
}

/// The areas of the owners requirement.
#[derive(Serialize, ToSchema)]
pub struct OwnersBody {
    pub areas: Vec<OwnerAreaBody>,
}

/// One area a merge request touches, over its changes.
#[derive(Serialize, ToSchema)]
pub struct OwnerAreaBody {
    /// The owner file's directory ("web/", "/" for the root), with the
    /// first glob or class of a `[[files]]` table; "unowned" for paths no
    /// owner file covers, which maintainers own.
    pub area: String,
    /// Owners as the files name them (users and `org/team`).
    pub owners: Vec<String>,
    /// Approvals each change touching it needs.
    pub needed: u8,
    /// Owners whose approvals counted.
    pub approved_by: Vec<String>,
    /// Members of the override team who met it.
    pub override_by: Vec<String>,
    /// `met`, `waiting`, or `blocking`.
    pub state: String,
    /// Why it's blocking (an owner file with errors, no owners).
    pub problem: Option<String>,
    /// At most 10 of its changed paths.
    pub paths: Vec<String>,
    pub paths_count: usize,
    /// Short display IDs of the changes still waiting for it.
    pub changes: Vec<String>,
}

/// A review tier and the conditions that chose it.
#[derive(Serialize, ToSchema)]
pub struct MergeTierBody {
    pub name: String,
    pub reasons: Vec<TierReasonBody>,
    /// Each change's tier, bottom first.
    pub changes: Vec<ChangeTierBody>,
}

/// A condition of a tier that held.
#[derive(Serialize, ToSchema)]
pub struct TierReasonBody {
    /// `changes`, `only`, `by`, `reported`, `lines_over`, or
    /// `lines_at_most`.
    pub condition: String,
    pub value: String,
}

/// One change's tier.
#[derive(Serialize, ToSchema)]
pub struct ChangeTierBody {
    /// The change's display ID (its first 8 characters); null for a
    /// revision reviewed as a whole.
    pub change: Option<String>,
    pub tier: String,
    pub reasons: Vec<TierReasonBody>,
}

fn tier_reasons(r: Vec<slath_core::tiers::Reason>) -> Vec<TierReasonBody> {
    r.into_iter()
        .map(|r| TierReasonBody {
            condition: r.condition.to_owned(),
            value: r.value,
        })
        .collect()
}

/// The one-maintainer policy: while exactly one person has write access,
/// their review of the exact head counts in place of approvals.
#[derive(Serialize, ToSchema)]
pub struct OneMaintainerBody {
    /// That person's user name; null with none or several.
    pub maintainer: Option<String>,
    /// The policy applies now.
    pub applies: bool,
}

/// A counting approval's coverage: a snapshot taken when it was given.
#[derive(Serialize, ToSchema)]
pub struct ApprovalCoverageBody {
    pub reviewer: String,
    /// The revision approved; older than the current one when the
    /// approval carried forward.
    pub revision: i32,
    /// Files of that revision's diff the reviewer had viewed, as they are
    /// in that revision: marked at their blob, or with every hunk viewed.
    pub files_viewed: usize,
    pub files_total: usize,
    /// Hunks of the approved diff (the revision's, or the change's own) the
    /// reviewer had viewed; null when unknown (past the diff limits, or
    /// recorded before hunks were counted).
    pub hunks_viewed: Option<usize>,
    pub hunks_total: Option<usize>,
}

/// Approval coverage, an observed fact.
#[derive(Serialize, ToSchema)]
pub struct CoverageBody {
    pub approvals: Vec<ApprovalCoverageBody>,
    /// Files of the current revision's diff no counting approver viewed.
    pub unviewed_files: Vec<String>,
    /// Files a path class with `fold = true` leaves out of review: never
    /// counted as viewed, and not needed for every file to be viewed.
    pub excluded_by_rule: Vec<ExcludedFile>,
}

/// A file a folding path class leaves out of review.
#[derive(Serialize, ToSchema)]
pub struct ExcludedFile {
    pub path: String,
    pub class: String,
}

/// Which part of the stack the mergeability is for.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MergeabilityQuery {
    /// The requirements for landing the changes up to this one (partial
    /// landing); default: the whole merge request.
    pub upto_change: Option<String>,
}

/// Whether the merge request can be merged, with each requirement.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/mergeability", tag = "merge requests", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), MergeabilityQuery),
    responses((status = 200, body = MergeabilityBody), (status = 404, body = super::Problem)))]
pub async fn get_mergeability(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Query(q): Query<MergeabilityQuery>,
) -> Result<Json<MergeabilityBody>, AppError> {
    let (a, m) = state.services.mr(&s, &ns, &repo, number).await?;
    let prefix = match q.upto_change.as_deref() {
        Some(change) => state.services.mr_prefix(&m, change).await?,
        None => None,
    };
    let mb = state
        .services
        .mr_mergeability_upto(&a, &m, prefix.as_ref())
        .await?;
    Ok(Json(mb.into()))
}

impl From<slath_service::mr_reviews::Mergeability> for MergeabilityBody {
    fn from(mb: slath_service::mr_reviews::Mergeability) -> Self {
        MergeabilityBody {
            waiting_on: mb
                .waiting_on
                .iter()
                .map(|w| WaitingOnBody {
                    kind: w.kind.to_owned(),
                    user: w.user.map(|_| w.name.clone()),
                    team: w.team.map(|_| w.name.clone()),
                    since: crate::ui::Time::from(w.since).iso,
                })
                .collect(),
            mergeable: mb.mergeable,
            up_to_date: mb.up_to_date,
            facts: mb.facts.map(Into::into),
            accountable: accountable_json(mb.accountable),
            review: mb.review.to_owned(),
            owners: mb.owners.map(|o| OwnersBody {
                areas: o
                    .areas
                    .into_iter()
                    .map(|a| OwnerAreaBody {
                        area: a.area,
                        owners: a.owners,
                        needed: a.needed,
                        approved_by: a.approved_by,
                        override_by: a.override_by,
                        state: a.state.to_owned(),
                        problem: a.problem,
                        paths: a.paths,
                        paths_count: a.paths_count,
                        changes: a.changes,
                    })
                    .collect(),
            }),
            tier: mb.tier.map(|t| MergeTierBody {
                name: t.name,
                reasons: tier_reasons(t.reasons),
                changes: t
                    .changes
                    .into_iter()
                    .map(|c| ChangeTierBody {
                        change: c.change,
                        tier: c.tier,
                        reasons: tier_reasons(c.reasons),
                    })
                    .collect(),
            }),
            one_maintainer: mb.one_maintainer.map(|o| OneMaintainerBody {
                maintainer: o.maintainer.map(|(_, n)| n),
                applies: o.applies,
            }),
            coverage: mb.coverage.map(|c| CoverageBody {
                approvals: c
                    .approvals
                    .into_iter()
                    .map(|a| ApprovalCoverageBody {
                        reviewer: a.reviewer,
                        revision: a.revision,
                        files_viewed: a.files_viewed,
                        files_total: a.files_total,
                        hunks_viewed: a.hunks.map(|h| h.0),
                        hunks_total: a.hunks.map(|h| h.1),
                    })
                    .collect(),
                unviewed_files: c.unviewed,
                excluded_by_rule: c
                    .excluded_by_rule
                    .into_iter()
                    .map(|(path, class)| ExcludedFile { path, class })
                    .collect(),
            }),
            requirements: mb
                .requirements
                .into_iter()
                .map(|r| Requirement {
                    key: r.key.to_owned(),
                    state: r.state.to_owned(),
                    reason: r.reason,
                    fix_action: r.fix,
                })
                .collect(),
        }
    }
}

/// Every field is optional in the JSON so that authorization runs first.
#[derive(Deserialize, ToSchema)]
pub struct MergeBody {
    /// `fast-forward`, `rebase`, `merge-commit`, or `squash`; default: the
    /// repository's default.
    #[serde(default)]
    pub strategy: Option<String>,
    /// The head you reviewed; if the merge request moved on, 409.
    #[serde(default)]
    pub expected_head_oid: String,
    /// For merge commits and squashes.
    #[serde(default)]
    pub commit_message: Option<String>,
    /// Default: the merge request's setting.
    #[serde(default)]
    pub delete_source: Option<bool>,
    /// Land only the stack's changes up to this one (its change ID, or at
    /// least 8 of its first characters); the merge request stays open with
    /// the rest as a new revision.
    #[serde(default)]
    pub upto_change: Option<String>,
}

impl From<MergeBody> for slath_service::merge::MergeInput {
    fn from(b: MergeBody) -> Self {
        Self {
            strategy: b.strategy,
            expected_head_oid: b.expected_head_oid,
            commit_message: b.commit_message,
            delete_source: b.delete_source,
            upto_change: b.upto_change,
        }
    }
}

/// Merges the merge request (`mr.merge`). 409 when its head isn't
/// `expected_head_oid`, a requirement isn't met, merging conflicts, the
/// target kept moving, or changes land there through a merge queue.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/merge", tag = "merge requests", security(("token" = ["mrs:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)), request_body = MergeBody,
    responses((status = 200, body = MergeRequest), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn merge(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Json(b): Json<MergeBody>,
) -> Result<Json<MergeRequest>, AppError> {
    let m = state
        .services
        .merge_mr(&s, (&ns, &repo, number), &b.into())
        .await?;
    Ok(Json(render(&state, &s, &ns, &repo, m).await?))
}

/// One file of a diff inventory.
#[derive(Serialize, ToSchema)]
pub struct InventoryFile {
    pub path: String,
    /// For renames and copies.
    pub old_path: Option<String>,
    /// `content`, `rename`, `copy`, `mode_only`, `whitespace_only`,
    /// `generated`, `binary`, `symlink`, `submodule`, `not_shown`, or
    /// `by_rule` (a path class with `fold = true`).
    pub class: String,
    /// Why it's in its class (for `not_shown`, the limit by name).
    pub reason: String,
    /// For `content` and `whitespace_only` files, each hunk's class:
    /// `content` or `whitespace_only`.
    pub hunks: Vec<String>,
    /// Folded in diff views (every class but `content`).
    pub folded: bool,
}

/// A diff's inventory: every file in exactly one class.
#[derive(Serialize, ToSchema)]
pub struct InventoryBody {
    pub files: Vec<InventoryFile>,
    /// Files changed but not listed, past `files_limit`.
    pub left_out: usize,
    /// The limit the list stopped at (`diff_max_files`), if it did.
    pub files_limit: Option<String>,
}

impl From<slath_git::inventory::Inventory> for InventoryBody {
    fn from(i: slath_git::inventory::Inventory) -> Self {
        Self {
            files: i
                .files
                .into_iter()
                .map(|f| InventoryFile {
                    path: String::from_utf8_lossy(&f.path).into_owned(),
                    old_path: f.old_path.map(|p| String::from_utf8_lossy(&p).into_owned()),
                    class: f.class.as_str().to_owned(),
                    reason: f.reason,
                    hunks: f.hunks.iter().map(|h| h.as_str().to_owned()).collect(),
                    folded: f.class.folded(),
                })
                .collect(),
            left_out: i.left_out,
            files_limit: i.files_limit.map(str::to_owned),
        }
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct InventoryQuery {
    /// The revision (default: the current one).
    pub revision: Option<i32>,
    /// A change version's commit in that revision: its own diff.
    pub commit: Option<String>,
}

/// The inventory of a merge request revision's diff (`merge_base..head`),
/// or of one change version's diff (`parent..commit`).
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/inventory", tag = "merge requests", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), InventoryQuery),
    responses((status = 200, body = InventoryBody), (status = 404, body = super::Problem)))]
pub async fn get_inventory(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Query(q): Query<InventoryQuery>,
) -> Result<Json<InventoryBody>, AppError> {
    let inv = state
        .services
        .mr_inventory(&s, (&ns, &repo, number), q.revision, q.commit.as_deref())
        .await?;
    Ok(Json(inv.into()))
}

/// The size of a diff.
#[derive(Serialize, ToSchema)]
pub struct FactSize {
    /// Files changed; binary files count without lines.
    pub files: usize,
    pub additions: usize,
    pub deletions: usize,
}

/// A package and its version (empty when the file names none).
#[derive(Serialize, ToSchema)]
pub struct FactPackage {
    pub name: String,
    pub version: String,
}

/// A package whose only version changed.
#[derive(Serialize, ToSchema)]
pub struct FactPackageUpdate {
    pub name: String,
    pub from: String,
    pub to: String,
}

/// A dependency manifest or lockfile the diff changes.
#[derive(Serialize, ToSchema)]
pub struct FactDependency {
    pub path: String,
    /// `cargo`, `npm`, `go`, `python`, `ruby`, `php`, `java`, or `nix`.
    pub ecosystem: String,
    /// Whether its packages were compared; the lists are empty if not.
    pub packages: bool,
    pub added: Vec<FactPackage>,
    pub removed: Vec<FactPackage>,
    pub updated: Vec<FactPackageUpdate>,
}

/// A file whose mode changed, or an added executable or symbolic link.
#[derive(Serialize, ToSchema)]
pub struct FactModeChange {
    pub path: String,
    /// Null for an added file.
    pub old_mode: Option<String>,
    pub new_mode: String,
}

/// An added line with hidden characters: text-direction controls,
/// zero-width or tag characters.
#[derive(Serialize, ToSchema)]
pub struct FactHidden {
    pub path: String,
    pub line: u32,
    /// Its distinct hidden characters in order, as `U+XXXX`.
    pub code_points: Vec<String>,
    /// Whether the file is an agent instruction file (path class
    /// `instructions`); those lines come first.
    pub instructions: bool,
}

/// A possible secret on an added line. Its text is never included.
#[derive(Serialize, ToSchema)]
pub struct FactSecret {
    pub path: String,
    pub line: u32,
    /// The push protection rule that matched, and its description.
    pub rule: String,
    pub description: String,
    /// `warn` or `block`.
    pub tier: String,
}

/// A path class with changed paths: a class of `.slath/paths.toml` on the
/// default branch, or a built-in one.
#[derive(Serialize, ToSchema)]
pub struct FactClass {
    pub class: String,
    /// Its changed paths (a rename: both).
    pub paths: Vec<String>,
}

/// A project the diff touches: a folder named in `.slath/projects.toml`
/// or detected from a workspace on the default branch.
#[derive(Serialize, ToSchema)]
pub struct FactProject {
    pub project: String,
    /// Its changed paths (a rename: both).
    pub paths: Vec<String>,
}

/// What Slath itself sees in a diff (evidence class `observed`), computed
/// from Git on every read. A list is empty when nothing applies.
#[derive(Serialize, ToSchema)]
pub struct FactsBody {
    pub size: FactSize,
    /// Changed paths (a rename: both) that no glob of the work order's
    /// scope matches; null without a work order or a scope. The scope is
    /// the order's approved plan's paths when it names some.
    pub outside_scope: Option<Vec<String>>,
    /// Where that scope comes from: `order` or `plan`; null without one.
    pub scope_source: Option<String>,
    /// Changed paths (a rename: both) on the sensitive path list.
    pub sensitive_paths: Vec<String>,
    /// The path classes the diff touches, by class name.
    pub classes: Vec<FactClass>,
    /// The projects the diff touches, by name.
    pub projects: Vec<FactProject>,
    pub dependencies: Vec<FactDependency>,
    /// Added or changed files that look like tests, or of the repository's
    /// path class `tests` if it defines one. What they show without the
    /// change is a check of each job with `fails-without-change`.
    pub changed_tests: Vec<String>,
    /// Deleted files that look like tests, or of the repository's path
    /// class `tests` if it defines one.
    pub deleted_tests: Vec<String>,
    /// Added or copied files Git treats as binary.
    pub added_binaries: Vec<String>,
    pub mode_changes: Vec<FactModeChange>,
    /// Added lines with hidden characters, at most 200.
    pub hidden_characters: Vec<FactHidden>,
    /// Push protection's scanner over the added lines, without what the
    /// default branch's allowlist allows.
    pub secrets: Vec<FactSecret>,
    /// Commits whose `Signed-off-by:` names a bot, by its confirmed or
    /// no-reply address: agents can't certify the Developer Certificate of
    /// Origin.
    pub bot_sign_offs: Vec<FactSignOff>,
    /// The issues of the owner files (`OWNERS.toml`) the diff changes, as
    /// they are at its head.
    pub owner_files: Vec<FactOwnerIssue>,
    /// What couldn't be computed exactly, in words.
    pub incomplete: Vec<String>,
}

/// An issue of an owner file.
#[derive(Serialize, ToSchema)]
pub struct FactOwnerIssue {
    pub path: String,
    /// `error` (breaks the owners requirement) or `warning`.
    pub level: String,
    pub message: String,
}

/// A commit signed off by a bot.
#[derive(Serialize, ToSchema)]
pub struct FactSignOff {
    pub commit: String,
    /// The bot's user name.
    pub bot: String,
}

impl From<slath_service::facts::Facts> for FactsBody {
    fn from(f: slath_service::facts::Facts) -> Self {
        let pkg = |p: slath_core::facts::Package| FactPackage {
            name: p.name,
            version: p.version,
        };
        Self {
            size: FactSize {
                files: f.size.files,
                additions: f.size.additions,
                deletions: f.size.deletions,
            },
            outside_scope: f.outside_scope,
            scope_source: f.scope_source.map(str::to_owned),
            sensitive_paths: f.sensitive_paths,
            classes: f
                .classes
                .into_iter()
                .map(|c| FactClass {
                    class: c.class,
                    paths: c.paths,
                })
                .collect(),
            projects: f
                .projects
                .into_iter()
                .map(|p| FactProject {
                    project: p.project,
                    paths: p.paths,
                })
                .collect(),
            dependencies: f
                .dependencies
                .into_iter()
                .map(|d| FactDependency {
                    path: d.path,
                    ecosystem: d.ecosystem.to_owned(),
                    packages: d.packages,
                    added: d.changes.added.into_iter().map(pkg).collect(),
                    removed: d.changes.removed.into_iter().map(pkg).collect(),
                    updated: d
                        .changes
                        .updated
                        .into_iter()
                        .map(|u| FactPackageUpdate {
                            name: u.name,
                            from: u.from,
                            to: u.to,
                        })
                        .collect(),
                })
                .collect(),
            changed_tests: f.changed_tests,
            deleted_tests: f.deleted_tests,
            added_binaries: f.added_binaries,
            mode_changes: f
                .mode_changes
                .into_iter()
                .map(|m| FactModeChange {
                    path: m.path,
                    old_mode: m.old_mode,
                    new_mode: m.new_mode,
                })
                .collect(),
            hidden_characters: f
                .hidden_characters
                .into_iter()
                .map(|h| FactHidden {
                    path: h.path,
                    line: h.line,
                    code_points: h.code_points,
                    instructions: h.instructions,
                })
                .collect(),
            secrets: f
                .secrets
                .into_iter()
                .map(|x| FactSecret {
                    path: x.path,
                    line: x.line,
                    rule: x.rule,
                    description: x.description,
                    tier: x.tier.to_owned(),
                })
                .collect(),
            bot_sign_offs: f
                .bot_sign_offs
                .into_iter()
                .map(|x| FactSignOff {
                    commit: x.commit,
                    bot: x.bot,
                })
                .collect(),
            owner_files: f
                .owner_files
                .into_iter()
                .map(|x| FactOwnerIssue {
                    path: x.path,
                    level: x.level.to_owned(),
                    message: x.message,
                })
                .collect(),
            incomplete: f.incomplete,
        }
    }
}

/// The facts of a merge request revision's diff (`merge_base..head`), or
/// of one change version's diff (`parent..commit`): size, paths outside
/// the work order's scope, sensitive paths, dependency changes, deleted
/// tests, added binaries, mode changes, and possible secrets.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/facts", tag = "merge requests", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), InventoryQuery),
    responses((status = 200, body = FactsBody), (status = 404, body = super::Problem)))]
pub async fn get_facts(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Query(q): Query<InventoryQuery>,
) -> Result<Json<FactsBody>, AppError> {
    let f = state
        .services
        .mr_facts(&s, (&ns, &repo, number), q.revision, q.commit.as_deref())
        .await?;
    Ok(Json(f.into()))
}

/// Where to fetch a merge request as a branch.
#[derive(Serialize, ToSchema)]
pub struct Checkout {
    /// `mr/<n>` for merge requests from forks, else the source branch.
    pub branch: String,
    /// A URL that always authenticates (fetches of `mr/<n>` need it over
    /// HTTPS on public and internal repositories).
    pub fetch_url: String,
    /// `refs/merge-requests/<n>/head`, for scripts.
    pub head_ref: String,
}

/// "Check out": a fork merge request's branch `mr/<n>` shows in the
/// caller's fetches of this repository from now on.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/checkout", tag = "merge requests", security(("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)),
    responses((status = 200, body = Checkout), (status = 401, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn checkout(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
) -> Result<Json<Checkout>, AppError> {
    let (a, m) = state.services.mr(&s, &ns, &repo, number).await?;
    state.services.note_checkout(&s, &m).await?;
    let fork = m.source_repo_id.is_some_and(|r| r != a.repo.id);
    Ok(Json(Checkout {
        branch: if fork {
            format!("mr/{number}")
        } else {
            m.source_branch()
        },
        fetch_url: state
            .config
            .server
            .public_url
            .join(&format!("/-/auth/{}/{}.git", a.repo.namespace, a.repo.name)),
        head_ref: format!("refs/merge-requests/{number}/head"),
    }))
}

/// Every field is optional in the JSON so that authorization runs first.
#[derive(Deserialize, ToSchema)]
pub struct ApplySuggestionsBody {
    /// IDs of published line comments with a ```` ```suggestion ```` block.
    #[serde(default)]
    pub comments: Vec<String>,
    /// `commit` (default): a new commit on top; `fold`: into the change
    /// that introduced the lines.
    #[serde(default)]
    pub mode: String,
    /// The head you saw; if the merge request moved on, 409.
    #[serde(default)]
    pub expected_head_oid: Option<String>,
}

/// Applies suggestions to the source branch (`mr.apply_suggestion`, or
/// the merge request's author; writing the branch needs push on the source
/// or edits by maintainers). 409 when one is outdated, two overlap, or the
/// branch moved or is protected.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/suggestions/apply", tag = "merge requests", security(("token" = ["mrs:write", "repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)), request_body = ApplySuggestionsBody,
    responses((status = 200, body = MergeRequest), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn apply_suggestions(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Json(b): Json<ApplySuggestionsBody>,
) -> Result<Json<MergeRequest>, AppError> {
    let ids: Vec<uuid::Uuid> = b
        .comments
        .iter()
        .map(|c| c.parse().map_err(|_| AppError::not_found()))
        .collect::<Result<_, _>>()?;
    let mode = slath_service::suggestions::ApplyMode::parse(&b.mode)?;
    let m = state
        .services
        .apply_suggestions(
            &s,
            (&ns, &repo, number),
            &ids,
            mode,
            b.expected_head_oid.as_deref(),
        )
        .await?;
    Ok(Json(render(&state, &s, &ns, &repo, m).await?))
}

/// Every field is optional in the JSON so that authorization runs first.
#[derive(Deserialize, ToSchema)]
pub struct AutoMergeBody {
    /// Default: the repository's default strategy.
    #[serde(default)]
    pub strategy: Option<String>,
    /// The head you looked at. Only this commit merges; if the merge
    /// request moved on, 409.
    #[serde(default)]
    pub expected_head_oid: String,
}

/// Sets merge when ready (`mr.auto_merge`): it merges as you, with
/// `strategy`, as soon as every requirement is met (right away if they
/// are). It merges only `expected_head_oid`, which is required: a new
/// revision that you push moves it, one by someone else cancels it.
#[utoipa::path(put, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/auto-merge", tag = "merge requests", security(("token" = ["mrs:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)), request_body = AutoMergeBody,
    responses((status = 200, body = MergeRequest), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn put_auto_merge(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Json(b): Json<AutoMergeBody>,
) -> Result<Json<MergeRequest>, AppError> {
    let m = state
        .services
        .set_auto_merge(
            &s,
            (&ns, &repo, number),
            b.strategy.as_deref(),
            &b.expected_head_oid,
        )
        .await?;
    Ok(Json(render(&state, &s, &ns, &repo, m).await?))
}

/// Cancels merge when ready: whoever set it, the author, or anyone who may
/// set it.
#[utoipa::path(delete, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/auto-merge", tag = "merge requests", security(("token" = ["mrs:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn delete_auto_merge(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
) -> Result<StatusCode, AppError> {
    state
        .services
        .cancel_auto_merge(&s, (&ns, &repo, number))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Every field is optional in the JSON so that authorization runs first.
#[derive(Deserialize, ToSchema)]
pub struct UpdateBranchBody {
    /// `rebase` (onto the target, keeping headers and change IDs) or
    /// `merge` (the target into the branch).
    #[serde(default)]
    pub method: String,
    /// The head you saw; if the merge request moved on, 409.
    #[serde(default)]
    pub expected_head_oid: Option<String>,
}

/// Brings the source branch up to date with the target
/// (`mr.update_branch`): needs push on the source, or edits by maintainers
/// of a fork's branch. The new head becomes a revision. 409 when it's
/// already up to date, conflicts, moved, or its protection refuses.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/update-branch", tag = "merge requests", security(("token" = ["mrs:write", "repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)), request_body = UpdateBranchBody,
    responses((status = 200, body = MergeRequest), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn update_branch(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Json(b): Json<UpdateBranchBody>,
) -> Result<Json<MergeRequest>, AppError> {
    let m = state
        .services
        .update_mr_branch(
            &s,
            (&ns, &repo, number),
            &b.method,
            b.expected_head_oid.as_deref(),
        )
        .await?;
    Ok(Json(render(&state, &s, &ns, &repo, m).await?))
}

/// A step about who answers for a merge request.
#[derive(Deserialize, ToSchema, Default)]
pub struct AccountableStep {
    /// For `handover`: the user name of the person offered it.
    pub to: Option<String>,
}

/// Who answers for a merge request: `take` (a person with write access,
/// while nobody is accountable), `handover` (the accountable person offers
/// it to `to`, a person with write access), `accept` or `decline` (the
/// person offered it), or `withdraw` (the accountable person). People only.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/accountable/{step}", tag = "merge requests", security(("token" = ["mrs:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), ("step" = String, Path, description = "take, handover, accept, decline, or withdraw")), request_body(content = AccountableStep, description = "Only for handover"),
    responses((status = 200, body = MergeRequest), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn accountable_step(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number, step)): Path<(String, String, i32, String)>,
    OptionalJson(body): OptionalJson<AccountableStep>,
) -> Result<Json<MergeRequest>, AppError> {
    let b = body.unwrap_or_default();
    match step.as_str() {
        "take" => {
            state
                .services
                .take_responsibility(&s, &ns, &repo, number)
                .await?;
        }
        "handover" => {
            let to = b.to.unwrap_or_default();
            state
                .services
                .hand_over(&s, &ns, &repo, number, &to)
                .await?;
        }
        "accept" | "decline" | "withdraw" => {
            state
                .services
                .answer_handover(&s, &ns, &repo, number, &step)
                .await?;
        }
        _ => return Err(slath_service::ServiceError::NotFound.into()),
    }
    let (_, m) = state.services.mr(&s, &ns, &repo, number).await?;
    Ok(Json(render(&state, &s, &ns, &repo, m).await?))
}

/// An entry of the review continuity ledger.
#[derive(Serialize, ToSchema)]
pub struct LedgerEntry {
    /// `binding`, `approval_carried`, `approval_stale`, `status_stale`,
    /// `target_moved`, `signature_removed`, `one_maintainer_policy`,
    /// `queue_tested` (the commit that its merge queue has tested, the one
    /// that landed, the merge requests that landed in other lanes in between,
    /// and those that were tested as the same commit, `batch`), or
    /// `accountable` (who answered for it at merge, with `reason` saying how:
    /// `author`, `work_order`, `bot_owner`, `taken`, or `accepted`).
    pub kind: String,
    pub revision: Option<i32>,
    /// The change's ID in jj's format, where it's about one change.
    pub change_id: Option<String>,
    /// For bindings: `new`, `confirmed`, `inferred`, or `unresolved`.
    pub state: Option<String>,
    pub reason: Option<String>,
    /// Kind-specific facts (commit, the alias or patch that decided,
    /// candidates, reviewer, status context, old and new heads).
    #[schema(value_type = Object)]
    pub detail: serde_json::Value,
    pub actor: Option<String>,
    pub created_at: String,
}

/// Every identity decision and effect on review state, oldest first.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/ledger", tag = "merge requests", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)),
    responses((status = 200, body = Vec<LedgerEntry>), (status = 404, body = super::Problem)))]
pub async fn get_ledger(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number)): Path<(String, String, i32)>,
) -> Result<Json<Vec<LedgerEntry>>, AppError> {
    let (_, m) = state.services.mr(&s, &ns, &repo, number).await?;
    let entries = state.services.mr_ledger(&m).await?;
    Ok(Json(
        entries
            .into_iter()
            .map(|e| LedgerEntry {
                kind: e.kind,
                revision: e.revision_seq,
                change_id: e.change_id,
                state: e.state,
                reason: e.reason,
                detail: e.detail,
                actor: e.actor,
                created_at: ts(e.created_at),
            })
            .collect(),
    ))
}

pub fn router() -> Router<AppState> {
    use axum::routing::get;
    Router::new()
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests",
            Access::Resource,
            get(list_mrs).post(create_mr),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}",
            Access::Resource,
            get(get_mr).patch(update_mr),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/diff",
            Access::Resource,
            get(get_mr_diff),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/patch",
            Access::Resource,
            get(get_mr_patch),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/comments",
            Access::Resource,
            get(list_mr_comments).post(create_mr_comment),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/reviews",
            Access::Resource,
            get(list_reviews).post(create_review),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/reviewers",
            Access::Resource,
            axum::routing::put(put_reviewers),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/ledger",
            Access::Resource,
            get(get_ledger),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/merge",
            Access::Resource,
            axum::routing::post(merge),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/inventory",
            Access::Resource,
            get(get_inventory),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/facts",
            Access::Resource,
            get(get_facts),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/checkout",
            Access::Resource,
            axum::routing::post(checkout),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/suggestions/apply",
            Access::Resource,
            axum::routing::post(apply_suggestions),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/auto-merge",
            Access::Resource,
            axum::routing::put(put_auto_merge).delete(delete_auto_merge),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/update-branch",
            Access::Resource,
            axum::routing::post(update_branch),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/accountable/{step}",
            Access::Resource,
            axum::routing::post(accountable_step),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/mergeability",
            Access::Resource,
            get(get_mergeability),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/stack",
            Access::Resource,
            get(get_stack),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/stack/{position}/bind",
            Access::Resource,
            axum::routing::post(bind_change),
        )
}
