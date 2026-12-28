// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `…/reports`: private reports of security problems. Whoever may not see a
//! report gets the same answer as if there were none.

use axum::Router;
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use slath_core::authz::Subject;
use slath_core::ids::ReportId;
use slath_db::reports::{Comment, Report};
use slath_service::ServiceError;
use slath_service::reports::{Reason, report_file_path};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::request::{Json, Query};
use super::support::{PageParams, page, strict_body};
use super::{ApiUser, TextOrigin};
use crate::AppState;
use crate::attachments::{AttachmentJson, NOT_CACHED, Stored, receive_file};
use crate::error::AppError;
use crate::routes::{Access, RouteExt};
use crate::ui::Time;

/// A private report of a security problem.
#[derive(Serialize, ToSchema)]
#[schema(as = Report)]
pub struct ReportJson {
    pub id: String,
    pub title: String,
    /// Markdown.
    pub body: String,
    /// Always `true`: its reporter wrote the texts.
    pub untrusted_content: bool,
    pub origin: TextOrigin,
    /// `open`, `closed`, or `published`: then it's an issue, and its texts
    /// are there.
    pub state: String,
    /// Why it's closed: `fixed`, `not_a_problem`, `duplicate`, or
    /// `withdrawn` by its reporter.
    pub reason: Option<String>,
    /// The number of the issue it has become.
    pub issue: Option<i32>,
    /// Null if the account is gone.
    pub reporter: Option<String>,
    pub comments: i64,
    /// Goes up with every change of its texts, comments, and files.
    /// Publishing takes it.
    pub version: i32,
    pub created_at: String,
    pub updated_at: String,
}

impl From<Report> for ReportJson {
    fn from(report: Report) -> Self {
        let is_there = report.state != "published";
        Self {
            id: report.id.to_string(),
            title: if is_there {
                report.title
            } else {
                String::new()
            },
            body: report.body,
            untrusted_content: true,
            origin: report.origin.into(),
            state: report.state,
            reason: report.state_reason,
            issue: report.issue,
            reporter: report.reporter,
            comments: report.comments,
            version: report.version,
            created_at: Time::from(report.created_at).iso,
            updated_at: Time::from(report.updated_at).iso,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct ReportList {
    pub items: Vec<ReportJson>,
    pub next_cursor: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct ReportComment {
    pub id: String,
    pub author: Option<String>,
    /// Markdown; empty once it's deleted.
    pub body: String,
    pub untrusted_content: bool,
    pub origin: TextOrigin,
    pub deleted: bool,
    pub created_at: String,
    pub edited_at: Option<String>,
}

impl From<Comment> for ReportComment {
    fn from(comment: Comment) -> Self {
        Self {
            id: comment.id.to_string(),
            author: comment.author,
            body: comment.body,
            untrusted_content: true,
            origin: comment.origin.into(),
            deleted: comment.deleted_at.is_some(),
            created_at: Time::from(comment.created_at).iso,
            edited_at: comment.edited_at.map(|at| Time::from(at).iso),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReportFilter {
    #[default]
    Open,
    /// Those that are closed or published.
    Closed,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReportQuery {
    #[serde(default)]
    pub state: ReportFilter,
}

fn parsed(id: &str) -> Result<ReportId, AppError> {
    id.parse().map_err(|_| AppError::not_found())
}

/// Reads a body once it's clear that the subject sees the report.
async fn body_of<T: DeserializeOwned>(
    state: &AppState,
    s: &Subject,
    (of, id): ((&str, &str), &str),
    body: serde_json::Value,
) -> Result<(ReportId, T), AppError> {
    let id = parsed(id)?;
    state.services.report(s, of, id).await?;
    Ok((id, strict_body(body)?))
}

/// The private reports that you see, the last changed first: all of them
/// with the maintain role, otherwise your own and those you were added to.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/reports", tag = "reports", security(("token" = ["reports:write"])), params(("ns" = String, Path), ("repo" = String, Path), ReportQuery, PageParams),
    responses((status = 200, body = ReportList), (status = 401, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn list_reports(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
    Query(q): Query<ReportQuery>,
    Query(p): Query<PageParams>,
    uri: Uri,
) -> Result<Response, AppError> {
    let limit = p.limit(state.config.limits.api_page_max);
    let offset = p.offset(&state)?;
    let count = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
    let is_open = q.state == ReportFilter::Open;
    let part = (count(offset), count(limit + 1));
    let found = state.services.reports(&s, (&ns, &repo), is_open, part);
    let (_, reports, _) = found.await?;
    let items: Vec<ReportJson> = reports.into_iter().map(ReportJson::from).collect();
    Ok(page(&state, &uri, items, offset, limit))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewReportBody {
    pub title: String,
    /// Markdown: what's wrong, how to see it, and what it allows.
    #[serde(default)]
    pub body: String,
}

/// Files a private report of a security problem.
///
/// Only you, the maintainers, and people they add will see it. Works where
/// the repository has turned private reports on (404 otherwise), for whoever
/// can read it. Each account can file a few within a day (429).
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/reports", tag = "reports", security(("token" = ["reports:write"])), params(("ns" = String, Path), ("repo" = String, Path)), request_body = NewReportBody,
    responses((status = 201, body = ReportJson), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem), (status = 429, body = super::Problem)))]
pub async fn create_report(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<(StatusCode, Json<ReportJson>), AppError> {
    let of = (ns.as_str(), repo.as_str());
    state.services.can_report(&s, of).await?;
    let new: NewReportBody = strict_body(body)?;
    let text = (new.title.as_str(), new.body.as_str());
    let made = state.services.create_report(&s, of, text).await?;
    Ok((StatusCode::CREATED, Json(made.into())))
}

/// One private report.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/reports/{id}", tag = "reports", security(("token" = ["reports:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path)),
    responses((status = 200, body = ReportJson), (status = 401, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn get_report(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id)): Path<(String, String, String)>,
) -> Result<Json<ReportJson>, AppError> {
    let (_, seen) = state
        .services
        .report(&s, (&ns, &repo), parsed(&id)?)
        .await?;
    Ok(Json(seen.report.into()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReportState {
    Open,
    Closed,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReportPatch {
    pub title: Option<String>,
    pub body: Option<String>,
    pub state: Option<ReportState>,
    /// Why it's closed, which `state: closed` needs. Its reporter can only
    /// withdraw it, and nobody else can do that.
    #[schema(value_type = Option<String>)]
    pub reason: Option<String>,
}

/// Changes a report's texts, closes it, or opens it again: for its reporter
/// and the maintainers.
#[utoipa::path(patch, path = "/api/v1/repos/{ns}/{repo}/reports/{id}", tag = "reports", security(("token" = ["reports:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path)), request_body = ReportPatch,
    responses((status = 200, body = ReportJson), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn update_report(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id)): Path<(String, String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<ReportJson>, AppError> {
    let of = (ns.as_str(), repo.as_str());
    let (id, patch): (_, ReportPatch) = body_of(&state, &s, (of, &id), body).await?;
    let reason = closing(&patch)?;
    let services = &state.services;
    if patch.title.is_some() || patch.body.is_some() {
        let text = (patch.title.as_deref(), patch.body.as_deref());
        services.edit_report(&s, of, id, text).await?;
    }
    if patch.state.is_some() {
        services.close_report(&s, of, id, reason).await?;
    }
    let (_, seen) = services.report(&s, of, id).await?;
    Ok(Json(seen.report.into()))
}

/// Why a report is to be closed, if it is.
fn closing(patch: &ReportPatch) -> Result<Option<Reason>, ServiceError> {
    let is_closed = patch.state == Some(ReportState::Closed);
    let reason = patch.reason.as_deref().map(Reason::parse);
    match (is_closed, reason) {
        (true, Some(Some(reason))) => Ok(Some(reason)),
        (false, None) => Ok(None),
        (true, _) => {
            let why = "Say why: `fixed`, `not_a_problem`, `duplicate`, or `withdrawn`.";
            Err(ServiceError::invalid("reason", "required", why))
        }
        (false, Some(_)) => {
            let why = "Only a report that's closed has a reason.";
            Err(ServiceError::invalid("reason", "not_closed", why))
        }
    }
}

/// The comments of a report, the oldest first.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/reports/{id}/comments", tag = "reports", security(("token" = ["reports:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path)),
    responses((status = 200, body = Vec<ReportComment>), (status = 401, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn list_report_comments(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id)): Path<(String, String, String)>,
) -> Result<Json<Vec<ReportComment>>, AppError> {
    let services = &state.services;
    let (_, seen) = services.report(&s, (&ns, &repo), parsed(&id)?).await?;
    let whole = services.whole_report(&seen).await?;
    let comments = whole.comments.into_iter().map(ReportComment::from);
    Ok(Json(comments.collect()))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReportCommentBody {
    pub body: String,
}

/// The ID of a new comment.
#[derive(Serialize, ToSchema)]
pub struct ReportCommentId {
    pub id: String,
}

/// Comments on a report.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/reports/{id}/comments", tag = "reports", security(("token" = ["reports:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path)), request_body = ReportCommentBody,
    responses((status = 201, body = ReportCommentId), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn create_report_comment(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id)): Path<(String, String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<(StatusCode, Json<ReportCommentId>), AppError> {
    let of = (ns.as_str(), repo.as_str());
    let (id, new): (_, ReportCommentBody) = body_of(&state, &s, (of, &id), body).await?;
    let made = state.services.comment_on_report(&s, of, id, &new.body);
    let id = made.await?.to_string();
    Ok((StatusCode::CREATED, Json(ReportCommentId { id })))
}

type OneOfReport = Path<(String, String, String, String)>;

/// The ID of a comment or a file.
fn part_id(id: &str) -> Result<Uuid, AppError> {
    id.parse().map_err(|_| AppError::not_found())
}

/// Changes a comment of yours.
#[utoipa::path(patch, path = "/api/v1/repos/{ns}/{repo}/reports/{id}/comments/{comment}", tag = "reports", security(("token" = ["reports:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path), ("comment" = String, Path)), request_body = ReportCommentBody,
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn update_report_comment(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id, comment)): OneOfReport,
    Json(body): Json<serde_json::Value>,
) -> Result<StatusCode, AppError> {
    let of = (ns.as_str(), repo.as_str());
    let which = (parsed(&id)?, part_id(&comment)?);
    state.services.own_report_comment(&s, of, which).await?;
    let new: ReportCommentBody = strict_body(body)?;
    let changed = state
        .services
        .change_report_comment(&s, of, which, Some(&new.body));
    changed.await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes a comment of yours.
#[utoipa::path(delete, path = "/api/v1/repos/{ns}/{repo}/reports/{id}/comments/{comment}", tag = "reports", security(("token" = ["reports:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path), ("comment" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem)))]
pub async fn delete_report_comment(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id, comment)): OneOfReport,
) -> Result<StatusCode, AppError> {
    let which = (parsed(&id)?, part_id(&comment)?);
    let deleted = state
        .services
        .change_report_comment(&s, (&ns, &repo), which, None);
    deleted.await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Somebody who was added to a report.
#[derive(Serialize, ToSchema)]
pub struct ReportPerson {
    pub name: String,
    pub added_at: String,
}

/// Who was added to a report. Its reporter and the maintainers see it
/// anyway.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/reports/{id}/people", tag = "reports", security(("token" = ["reports:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path)),
    responses((status = 200, body = Vec<ReportPerson>), (status = 401, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn list_report_people(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id)): Path<(String, String, String)>,
) -> Result<Json<Vec<ReportPerson>>, AppError> {
    let services = &state.services;
    let (_, seen) = services.report(&s, (&ns, &repo), parsed(&id)?).await?;
    let whole = services.whole_report(&seen).await?;
    let people = whole.people.into_iter().map(|person| ReportPerson {
        name: person.name,
        added_at: Time::from(person.added_at).iso,
    });
    Ok(Json(people.collect()))
}

/// Lets somebody see a report who can read the repository, for maintainers.
#[utoipa::path(put, path = "/api/v1/repos/{ns}/{repo}/reports/{id}/people/{name}", tag = "reports", security(("token" = ["reports:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path), ("name" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn add_report_person(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id, name)): OneOfReport,
) -> Result<StatusCode, AppError> {
    let added = state
        .services
        .add_to_report(&s, (&ns, &repo), parsed(&id)?, &name);
    added.await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Takes somebody off a report again, for maintainers.
#[utoipa::path(delete, path = "/api/v1/repos/{ns}/{repo}/reports/{id}/people/{name}", tag = "reports", security(("token" = ["reports:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path), ("name" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem)))]
pub async fn remove_report_person(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id, name)): OneOfReport,
) -> Result<StatusCode, AppError> {
    let removed = state
        .services
        .remove_from_report(&s, (&ns, &repo), parsed(&id)?, &name);
    removed.await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The issue that a report has become.
#[derive(Serialize, ToSchema)]
pub struct PublishedReport {
    pub issue: i32,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PublishReport {
    /// The `version` of the report that you have read, with its comments. If
    /// it's another one by now, the answer is 409 `report_changed`.
    pub expected_version: i32,
}

/// Publishes a report as an issue, with its comments, files, and history,
/// for maintainers. It can't be undone.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/reports/{id}/publish", tag = "reports", security(("token" = ["reports:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path)), request_body = PublishReport,
    responses((status = 200, body = PublishedReport), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn publish_report(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id)): Path<(String, String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<PublishedReport>, AppError> {
    let of = (ns.as_str(), repo.as_str());
    let (id, body): (_, PublishReport) = body_of(&state, &s, (of, &id), body).await?;
    let published = state
        .services
        .publish_report(&s, of, id, body.expected_version);
    let issue = published.await?;
    Ok(Json(PublishedReport { issue }))
}

/// Adds a file to a report (multipart field `file`), for its texts and
/// comments. The same rules hold as for the files of issues.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/reports/{id}/files", tag = "reports", security(("token" = ["reports:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path)),
    request_body(content_type = "multipart/form-data", description = "A `file` part."),
    responses((status = 201, body = AttachmentJson), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 413, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn add_report_file(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id)): Path<(String, String, String)>,
    req: Request,
) -> Result<(StatusCode, Json<AttachmentJson>), AppError> {
    let (services, of, id) = (&state.services, (ns.as_str(), repo.as_str()), parsed(&id)?);
    services.report_upload_access(&s, of, id).await?;
    let (name, staged) = receive_file(&state, req).await?;
    let added = services
        .add_report_file(&s, of, id, (&name, staged))
        .await?;
    let (file, warnings) = added;
    let json = Stored::from(&file).json(report_file_path(of, id, &file), &warnings);
    Ok((StatusCode::CREATED, Json(json)))
}

/// A file of a report.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/reports/{id}/files/{file}", tag = "reports", security(("token" = ["reports:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path), ("file" = String, Path)),
    responses((status = 200, description = "The file, with the headers of raw content", content_type = "application/octet-stream"), (status = 401, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn get_report_file(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id, file)): OneOfReport,
) -> Result<Response, AppError> {
    let which = (parsed(&id)?, part_id(&file)?);
    let found = state.services.report_file(&s, (&ns, &repo), which);
    let (file, content) = found.await?;
    Ok(Stored::from(&file).send(content, NOT_CACHED))
}

pub fn router() -> Router<AppState> {
    use axum::routing::{get, patch, post, put};
    let is = Access::Resource;
    Router::new()
        .route_as(
            "/api/v1/repos/{ns}/{repo}/reports",
            is,
            get(list_reports).post(create_report),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/reports/{id}",
            is,
            get(get_report).patch(update_report),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/reports/{id}/comments",
            is,
            get(list_report_comments).post(create_report_comment),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/reports/{id}/comments/{comment}",
            is,
            patch(update_report_comment).delete(delete_report_comment),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/reports/{id}/people",
            is,
            get(list_report_people),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/reports/{id}/people/{name}",
            is,
            put(add_report_person).delete(remove_report_person),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/reports/{id}/publish",
            is,
            post(publish_report),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/reports/{id}/files",
            is,
            // The blob writer counts what arrives.
            post(add_report_file).layer(DefaultBodyLimit::disable()),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/reports/{id}/files/{file}",
            is,
            get(get_report_file),
        )
}
