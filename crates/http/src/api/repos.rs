// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `/repos` and everything under `/repos/{ns}/{repo}`.

use axum::Router;
use axum::extract::{OriginalUri, Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use serde::{Deserialize, Serialize};
use slath_core::authz::{Action, RepoState, Role, Subject, Visibility};
use slath_db::context_records::Settings as ContextSettings;
use slath_git::ObjectReader;
use slath_git::args::RepoPath;
use slath_git::browse::{self, PathObject, RefKind};
use slath_git::object::{Blob, EntryKind, ObjectId};
use slath_service::mr_settings::MrSettings;
use slath_service::protections::CheckInput;
use slath_service::repos::{NewRepoInput, RepoAccess};
use utoipa::{IntoParams, ToSchema};

use super::request::{Json, Query};
use super::support::{PageParams, page};
use super::{ApiSubject, ApiUser};
use crate::AppState;
use crate::error::{AppError, FieldError};
use crate::routes::{Access, RouteExt};

fn ts(t: time::OffsetDateTime) -> String {
    crate::ui::Time::from(t).iso
}

fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[derive(Serialize, ToSchema)]
pub struct CloneUrls {
    pub https: String,
    pub ssh: String,
}

#[derive(Serialize, ToSchema)]
pub struct Repo {
    pub id: String,
    /// Always `true`: the description is user-generated.
    pub untrusted_content: bool,
    /// Who wrote it.
    pub origin: super::TextOrigin,
    pub namespace: String,
    pub name: String,
    /// `namespace/name`.
    pub full_name: String,
    pub description: Option<String>,
    /// `public`, `internal` (signed-in users), or `private`.
    pub visibility: String,
    pub default_branch: String,
    pub archived: bool,
    /// Whether people can report security problems privately, at
    /// `…/reports`.
    pub private_reports: bool,
    /// Whether it has issues. Where they're off, nobody can read or write
    /// any, and the ones it has are kept.
    pub issues_enabled: bool,
    /// Days without activity after which an open merge request is
    /// stalled (the merge request list's Stalled view).
    pub stalled_after_days: i16,
    /// Whose value that is: the `repository`'s own, its `organization`'s, or
    /// the `default`.
    pub stalled_after_from: String,
    /// Ages in days at which a waiting reviewer and the author get one
    /// reminder each; empty when off.
    pub review_reminder_days: Vec<i16>,
    /// The prefix of change sources: branches that open a merge request
    /// when pushed (such as jj's `push-*` bookmarks) and stay out of
    /// branch lists. Empty when turned off.
    pub change_source_prefix: String,
    /// What agent context records keep: `summary` (default) or `full`
    /// (transcripts too).
    pub context_detail: String,
    /// Entire CLI checkpoints may be imported (experimental).
    pub context_entire_import: bool,
    /// Who sees agent context records: `writers`, `readers`, or `off`.
    pub context_visibility: String,
    /// What new work orders ask for: `none`, `optional`, or `required`.
    pub work_order_plan: String,
    /// Which merge requests need a disclosure of AI involvement before
    /// they merge: `optional` (none), `outside` (outside contributors'),
    /// or `everyone`.
    pub ai_disclosure: String,
    /// Whose merge requests from people without a role it takes: `open`
    /// (everybody's), `triage` (a member accepts them first), or `members`
    /// (only those of trusted contributors).
    pub outside_merge_requests: String,
    /// How many merge requests one of them can have open at once; `null` is
    /// no limit.
    pub outside_open_max: Option<i16>,
    /// Who may show images in brief items: `everyone`, `people`, or `off`.
    pub claim_media: String,
    /// Days agent context records are kept; `null` keeps them.
    pub context_retention_days: Option<i32>,
    pub clone_urls: CloneUrls,
    pub created_at: String,
    pub updated_at: String,
    pub pushed_at: Option<String>,
}

pub(crate) fn repo_json(state: &AppState, r: &slath_db::repos::Repo) -> Repo {
    let (https, ssh) = crate::ui::repos::clone_urls(state, &r.namespace, &r.name);
    Repo {
        untrusted_content: true,
        origin: r.description_origin.into(),
        id: r.id.to_string(),
        namespace: r.namespace.clone(),
        name: r.name.clone(),
        full_name: format!("{}/{}", r.namespace, r.name),
        description: r.description.clone(),
        visibility: slath_db::repos::visibility_str(r.visibility).to_owned(),
        default_branch: r.default_branch.clone(),
        archived: r.state == RepoState::Archived,
        private_reports: r.private_reports,
        issues_enabled: r.issues_enabled,
        stalled_after_days: r.stalled_after().0,
        stalled_after_from: r.stalled_after().1.as_str().to_owned(),
        review_reminder_days: r.review_reminder_days.clone(),
        change_source_prefix: r.change_source_prefix.clone(),
        context_detail: r.context_detail.clone(),
        context_entire_import: r.context_entire_import,
        context_visibility: r.context_visibility.clone(),
        work_order_plan: r.work_order_plan.clone(),
        ai_disclosure: r.ai_disclosure.clone(),
        outside_merge_requests: r.outside_merge_requests.clone(),
        outside_open_max: r.outside_open_max,
        claim_media: r.claim_media.clone(),
        context_retention_days: r.context_retention_days,
        clone_urls: CloneUrls { https, ssh },
        created_at: ts(r.created_at),
        updated_at: ts(r.updated_at),
        pushed_at: r.pushed_at.map(ts),
    }
}

#[derive(Serialize, ToSchema)]
pub struct RepoPage {
    pub items: Vec<Repo>,
    pub next_cursor: Option<String>,
}

/// Repositories the caller can see (public ones for anonymous callers).
#[utoipa::path(get, path = "/api/v1/repos", tag = "repos", security((), ("token" = ["repo:read"])), params(PageParams),
    responses((status = 200, body = RepoPage), (status = 401, body = super::Problem)))]
pub async fn list_repos(
    State(state): State<AppState>,
    ApiSubject(subject): ApiSubject,
    OriginalUri(uri): OriginalUri,
    Query(p): Query<PageParams>,
) -> Result<Response, AppError> {
    let (offset, limit) = (p.offset(&state)?, p.limit(state.config.limits.api_page_max));
    let repos = state
        .services
        .list_visible_repos(&subject, offset, limit + 1)
        .await?;
    let items: Vec<Repo> = repos.iter().map(|r| repo_json(&state, r)).collect();
    Ok(page(&state, &uri, items, offset, limit))
}

fn visibility(v: &str) -> Result<Visibility, AppError> {
    match v {
        "public" => Ok(Visibility::Public),
        "internal" => Ok(Visibility::Internal),
        "private" => Ok(Visibility::Private),
        _ => Err(AppError::validation(vec![FieldError {
            field: "visibility".to_owned(),
            code: "invalid".to_owned(),
            message: "Use public, internal, or private.".to_owned(),
        }])),
    }
}

#[derive(Deserialize, ToSchema)]
pub struct NewRepo {
    /// Your username or an organization you belong to.
    pub namespace: String,
    pub name: String,
    pub description: Option<String>,
    /// `public`, `internal` (signed-in users), or `private`.
    pub visibility: String,
    /// Defaults to `main`.
    pub default_branch: Option<String>,
}

/// Creates a repository (`repo:write`).
#[utoipa::path(post, path = "/api/v1/repos", tag = "repos", security(("token" = ["repo:write"])), request_body = NewRepo,
    responses((status = 201, body = Repo), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn create_repo(
    State(state): State<AppState>,
    ApiUser(subject): ApiUser,
    Json(n): Json<NewRepo>,
) -> Result<Response, AppError> {
    let a = state
        .services
        .create_repo(
            &subject,
            NewRepoInput {
                namespace: n.namespace,
                name: n.name,
                description: n.description.unwrap_or_default(),
                visibility: visibility(&n.visibility)?,
                default_branch: n.default_branch.unwrap_or_default(),
            },
        )
        .await?;
    let r = repo_json(&state, &a.repo);
    let loc = format!("/api/v1/repos/{}", r.full_name);
    Ok((StatusCode::CREATED, [(header::LOCATION, loc)], Json(r)).into_response())
}

pub(super) async fn access(
    state: &AppState,
    subject: &Subject,
    ns: &str,
    repo: &str,
    action: Action,
) -> Result<RepoAccess, AppError> {
    Ok(state
        .services
        .repo_access(subject, ns, repo, action)
        .await?)
}

/// A repository.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}", tag = "repos", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path)),
    responses((status = 200, body = Repo), (status = 301, description = "Renamed; follow Location"), (status = 404, body = super::Problem)))]
pub async fn get_repo(
    State(state): State<AppState>,
    ApiSubject(subject): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Json<Repo>, AppError> {
    let a = access(&state, &subject, &ns, &repo, Action::RepoRead).await?;
    Ok(Json(repo_json(&state, &a.repo)))
}

#[derive(Deserialize, ToSchema)]
pub struct UpdateRepo {
    pub description: Option<String>,
    pub default_branch: Option<String>,
    /// `public`, `internal` (signed-in users), or `private`.
    pub visibility: Option<String>,
    /// A new name; the old one keeps redirecting readers.
    pub name: Option<String>,
    pub archived: Option<bool>,
    /// Whether people can report security problems privately.
    pub private_reports: Option<bool>,
    /// Turns issues on or off. The ones it has are kept.
    pub issues_enabled: Option<bool>,
    /// From 1 to 365; `null` is no value of its own, so its organization's
    /// counts, or 14.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<i64>, nullable)]
    pub stalled_after_days: Option<Option<i64>>,
    /// Up to 3 ages in days (1 to 60, ascending) at which a waiting
    /// reviewer and the author get one reminder each; `[]` turns them off.
    pub review_reminder_days: Option<Vec<i16>>,
    /// Empty turns change sources off; otherwise up to 32 letters, digits,
    /// and `-_./`, ending in `-`, `_`, or `/`.
    pub change_source_prefix: Option<String>,
    /// `summary` or `full`: whether agent context records may carry
    /// transcripts. Applies to new uploads.
    pub context_detail: Option<String>,
    /// Accept Entire CLI checkpoints at `…/context-records/import/entire`
    /// (experimental).
    pub context_entire_import: Option<bool>,
    /// Who sees agent context records: `writers` (push permission, the
    /// person who asked, and the bot's owner), `readers` (everyone who
    /// can read the code), or `off` (no new records).
    pub context_visibility: Option<String>,
    /// Days agent context records are kept, 1 to 3650; `null` keeps them.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<i32>, nullable)]
    pub context_retention_days: Option<Option<i32>>,
    /// Whether new work orders ask their bot for a plan first: `none`
    /// (the default), `optional`, or `required`.
    pub work_order_plan: Option<String>,
    /// Which merge requests need a disclosure of AI involvement:
    /// `optional`, `outside` (outside contributors'), or `everyone`.
    pub ai_disclosure: Option<String>,
    /// Whose merge requests from people without a role it takes: `open`,
    /// `triage`, or `members`.
    pub outside_merge_requests: Option<String>,
    /// How many merge requests one of them can have open at once, from 1 to
    /// 100; `null` is no limit.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<i64>, nullable)]
    pub outside_open_max: Option<Option<i64>>,
    /// Who may show images in brief items: `everyone` (the default),
    /// `people` (bots' briefs with images are refused), or `off`.
    pub claim_media: Option<String>,
}

/// Tells a field sent as `null` (`Some(None)`) from one left out (`None`).
pub(super) fn present<'de, T, D>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

impl UpdateRepo {
    /// The settings for merge requests, if it has any.
    fn mr_settings<'a>(&'a self, r: &'a slath_db::repos::Repo) -> Option<MrSettings<'a>> {
        let s = MrSettings {
            stalled_after_days: self.stalled_after_days,
            review_reminder_days: self.review_reminder_days.clone().map(Ok),
            change_source_prefix: self.change_source_prefix.as_deref(),
            ai_disclosure: self.ai_disclosure.as_deref(),
            // Of these two, one that's left out stays as it is.
            outside: (self.outside_merge_requests.is_some() || self.outside_open_max.is_some())
                .then(|| {
                    let takes = self.outside_merge_requests.as_deref();
                    let most = self.outside_open_max;
                    (
                        takes.unwrap_or(&r.outside_merge_requests),
                        most.unwrap_or(r.outside_open_max.map(Into::into)),
                    )
                }),
        };
        (s != MrSettings::default()).then_some(s)
    }

    /// The settings for work orders and what agents upload, if it has any.
    fn context_settings(&self) -> Option<ContextSettings<'_>> {
        let s = ContextSettings {
            detail: self.context_detail.as_deref(),
            entire_import: self.context_entire_import,
            visibility: self.context_visibility.as_deref(),
            retention_days: self.context_retention_days,
            work_order_plan: self.work_order_plan.as_deref(),
            claim_media: self.claim_media.as_deref(),
        };
        (s != ContextSettings::default()).then_some(s)
    }
}

/// Changes a repository's settings (admins, `repo:write`). If one of the
/// values is refused, none is saved.
#[utoipa::path(patch, path = "/api/v1/repos/{ns}/{repo}", tag = "repos", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path)), request_body = UpdateRepo,
    responses((status = 200, body = Repo), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn update_repo(
    State(state): State<AppState>,
    ApiUser(subject): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
    Json(u): Json<UpdateRepo>,
) -> Result<Json<Repo>, AppError> {
    let mut a = access(&state, &subject, &ns, &repo, Action::RepoRead).await?;
    let svc = &state.services;
    // Unarchive before and archive after the other changes: an archived
    // repository refuses every other change.
    let was_archived = a.repo.state == RepoState::Archived;
    let new_visibility = u.visibility.as_deref().map(visibility).transpose()?;
    if u.archived == Some(false) && was_archived {
        svc.set_repo_archived(&subject, &a, false).await?;
        a = svc
            .repo_access_by_id(&subject, a.repo.id, Action::RepoRead)
            .await?;
    }
    // All of them are checked before the first is saved.
    let for_mrs = match u.mr_settings(&a.repo) {
        Some(s) => Some(svc.check_mr_settings(&subject, &a, s)?),
        None => None,
    };
    let context = u.context_settings();
    if let Some(s) = &context {
        svc.check_context_settings(&subject, &a, s)?;
    }
    if let Some(v) = new_visibility {
        svc.check_visibility(&subject, false, &a, v).await?;
    }
    if let Some(n) = &u.name {
        svc.check_new_name(&subject, &a, n).await?;
    }
    if u.description.is_some() || u.default_branch.is_some() {
        let d = u.description.as_deref().or(a.repo.description.as_deref());
        let b = u.default_branch.as_deref();
        let b = b.unwrap_or(&a.repo.default_branch);
        svc.update_repo_settings(&subject, &a, d.unwrap_or_default(), b)
            .await?;
    }
    if let Some(on) = u.private_reports {
        svc.set_private_reports(&subject, (&ns, &repo), on).await?;
    }
    if let Some(on) = u.issues_enabled {
        svc.set_issues_enabled(&subject, &a, on).await?;
    }
    if let Some(s) = for_mrs {
        svc.save_mr_settings(&subject, &a, s).await?;
    }
    if let Some(s) = &context {
        svc.set_context_settings(&subject, &a, s).await?;
    }
    if let Some(v) = new_visibility {
        svc.set_repo_visibility(&subject, false, &a, v).await?;
    }
    if let Some(n) = &u.name {
        svc.rename_repo(&subject, &a, n).await?;
    }
    if u.archived == Some(true) && !was_archived {
        svc.set_repo_archived(&subject, &a, true).await?;
    }
    let a = svc
        .repo_access_by_id(&subject, a.repo.id, Action::RepoRead)
        .await?;
    Ok(Json(repo_json(&state, &a.repo)))
}

/// Deletes a repository (admins, `repo:write`). It disappears at once and
/// can be restored by a site administrator for a few days.
#[utoipa::path(delete, path = "/api/v1/repos/{ns}/{repo}", tag = "repos", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn delete_repo(
    State(state): State<AppState>,
    ApiUser(subject): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let a = access(&state, &subject, &ns, &repo, Action::RepoRead).await?;
    state.services.delete_repo(&subject, false, &a).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, ToSchema)]
pub struct GitRef {
    pub name: String,
    pub commit: String,
}

#[derive(Serialize, ToSchema)]
pub struct GitRefPage {
    pub items: Vec<GitRef>,
    pub next_cursor: Option<String>,
}

async fn refs(
    state: &AppState,
    subject: &Subject,
    ns: &str,
    repo: &str,
    uri: &axum::http::Uri,
    p: &PageParams,
    // Tags with their filter; branches without.
    tags: Option<&TagQuery>,
) -> Result<Response, AppError> {
    let kind = if tags.is_some() {
        RefKind::Tag
    } else {
        RefKind::Branch
    };
    let a = access(state, subject, ns, repo, Action::RepoRead).await?;
    let filter = match tags {
        Some(q) => Some(
            state
                .services
                .tag_filter(&a, q.prefix.as_deref(), q.project.as_deref())
                .await?,
        ),
        None => None,
    };
    let (offset, limit) = (p.offset(state)?, p.limit(state.config.limits.api_page_max));
    let list = browse::list_refs(
        &state.runner,
        &state.services.repo_path(a.repo.id),
        kind,
        5000,
        &a.repo.change_source_prefix,
    )
    .await
    .map_err(|e| AppError::internal(&e))?;
    let trust = state.services.content_trust_filter(subject).await?;
    let items: Vec<GitRef> = list
        .into_iter()
        .filter(|r| {
            kind != RefKind::Branch
                || !trust
                    .as_ref()
                    .is_some_and(|f| f.hides_branch(&lossy(&r.name)))
        })
        .filter(|r| filter.as_ref().is_none_or(|f| f.keeps(&lossy(&r.name))))
        .skip(offset)
        .take(limit + 1)
        .map(|r| GitRef {
            name: lossy(&r.name),
            commit: r.commit.as_str().to_owned(),
        })
        .collect();
    Ok(page(state, uri, items, offset, limit))
}

/// Branches, newest first.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/branches", tag = "repos", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), PageParams),
    responses((status = 200, body = GitRefPage), (status = 404, body = super::Problem)))]
pub async fn list_branches(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
    OriginalUri(uri): OriginalUri,
    Query(p): Query<PageParams>,
) -> Result<Response, AppError> {
    refs(&state, &s, &ns, &repo, &uri, &p, None).await
}

/// Which tags to list.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TagQuery {
    /// Only tags whose name starts with this.
    pub prefix: Option<String>,
    /// Only tags of this project of the default branch: `<name>@…`,
    /// `<name>/…`, `<name>-v…`, or `<root>/…`.
    pub project: Option<String>,
}

/// Tags, newest first.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/tags", tag = "repos", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), PageParams, TagQuery),
    responses((status = 200, body = GitRefPage), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn list_tags(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
    OriginalUri(uri): OriginalUri,
    Query(p): Query<PageParams>,
    Query(t): Query<TagQuery>,
) -> Result<Response, AppError> {
    refs(&state, &s, &ns, &repo, &uri, &p, Some(&t)).await
}

#[derive(Serialize, ToSchema)]
pub struct Commit {
    pub oid: String,
    pub parents: Vec<String>,
    pub author_name: String,
    pub author_email: String,
    pub authored_at: String,
    pub subject: String,
}

#[derive(Serialize, ToSchema)]
pub struct CommitPage {
    pub items: Vec<Commit>,
    pub next_cursor: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CommitQuery {
    /// Branch, tag, or commit ID (default: the default branch).
    #[serde(rename = "ref")]
    pub reference: Option<String>,
    /// Only commits touching this path.
    pub path: Option<String>,
}

fn unix(t: i64) -> String {
    ts(time::OffsetDateTime::from_unix_timestamp(t).unwrap_or(time::OffsetDateTime::UNIX_EPOCH))
}

pub(super) async fn resolve(
    state: &AppState,
    s: &Subject,
    a: &RepoAccess,
    reference: &str,
) -> Result<browse::RefPath, AppError> {
    if state
        .services
        .content_trust_hides_branch(s, reference)
        .await?
    {
        return Err(AppError::not_found());
    }
    let r = browse::resolve_ref_path(
        &state.runner,
        &state.services.repo_path(a.repo.id),
        reference.as_bytes(),
    )
    .await
    .map_err(|e| AppError::internal(&e))?
    .ok_or_else(AppError::not_found)?;
    if !r.path.is_root() {
        return Err(AppError::not_found());
    }
    readable_commit(state, s, a, &r.commit).await?;
    Ok(r)
}

/// Refuses a commit the subject's content trust hides, as if missing.
async fn readable_commit(
    state: &AppState,
    s: &Subject,
    a: &RepoAccess,
    oid: &ObjectId,
) -> Result<(), AppError> {
    if state
        .services
        .content_trust_hides_commit(s, a.repo.id, oid)
        .await?
    {
        return Err(AppError::not_found());
    }
    Ok(())
}

pub(super) fn repo_path(path: Option<&str>) -> Result<RepoPath, AppError> {
    RepoPath::parse(path.unwrap_or("").trim_matches('/').as_bytes().to_vec())
        .map_err(|_| AppError::not_found())
}

/// History of a ref, optionally limited to a path.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/commits", tag = "repos", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), CommitQuery, PageParams),
    responses((status = 200, body = CommitPage), (status = 404, body = super::Problem)))]
pub async fn list_commits(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
    OriginalUri(uri): OriginalUri,
    Query(q): Query<CommitQuery>,
    Query(p): Query<PageParams>,
) -> Result<Response, AppError> {
    let a = access(&state, &s, &ns, &repo, Action::RepoRead).await?;
    let r = resolve(
        &state,
        &s,
        &a,
        q.reference.as_deref().unwrap_or(&a.repo.default_branch),
    )
    .await?;
    let path = repo_path(q.path.as_deref())?;
    let (offset, limit) = (p.offset(&state)?, p.limit(state.config.limits.api_page_max));
    let log = browse::log(
        &state.runner,
        &state.services.repo_path(a.repo.id),
        &r.commit,
        &path,
        offset,
        limit + 1,
    )
    .await
    .map_err(|e| AppError::internal(&e))?;
    let items: Vec<Commit> = log
        .into_iter()
        .map(|e| Commit {
            oid: e.oid.as_str().to_owned(),
            parents: e.parents.iter().map(|p| p.as_str().to_owned()).collect(),
            author_name: e.author_name,
            author_email: e.author_email,
            authored_at: unix(e.author_time),
            subject: e.subject,
        })
        .collect();
    Ok(page(&state, &uri, items, offset, limit))
}

#[derive(Serialize, ToSchema)]
pub struct ChangedFile {
    pub path: String,
    pub old_path: Option<String>,
    /// `added`, `deleted`, `modified`, `renamed`, or `copied`.
    pub status: String,
    pub additions: u32,
    pub deletions: u32,
    pub binary: bool,
    /// The file's class in the diff inventory: `content`, `rename`,
    /// `copy`, `mode_only`, `whitespace_only`, `generated`, `binary`,
    /// `symlink`, `submodule`, or `not_shown`.
    pub class: String,
    /// Why it's in its class.
    pub reason: String,
}

#[derive(Serialize, ToSchema)]
pub struct CommitDetail {
    pub oid: String,
    /// At most 1,000.
    pub parents: Vec<String>,
    pub author_name: String,
    pub authored_at: String,
    pub committer_name: String,
    pub message: String,
    /// The message is longer: `message` is its start, up to the
    /// instance's limit for shown files.
    pub message_truncated: bool,
    pub files: Vec<ChangedFile>,
    /// The change list was cut off at the instance's diff limits.
    pub truncated: bool,
    /// Files changed but not listed, past `files_limit`.
    pub left_out: usize,
    /// The limit the list stopped at (`diff_max_files`), if it did.
    pub files_limit: Option<String>,
}

/// A commit's diff against its first parent, as plain text (`git diff`).
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/commits/{oid}/diff", tag = "repos", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("oid" = String, Path)),
    responses((status = 200, content_type = "text/plain", body = String), (status = 404, body = super::Problem), (status = 413, body = super::Problem)))]
pub async fn get_commit_diff(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, oid)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let a = access(&state, &s, &ns, &repo, Action::RepoRead).await?;
    if let Ok(id) = ObjectId::parse(oid.as_bytes()) {
        readable_commit(&state, &s, &a, &id).await?;
    }
    crate::plain::commit(&state, &a, &oid, crate::plain::Format::Diff).await
}

/// A commit as a patch mail, as plain text (`git format-patch`).
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/commits/{oid}/patch", tag = "repos", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("oid" = String, Path)),
    responses((status = 200, content_type = "text/plain", body = String), (status = 404, body = super::Problem), (status = 413, body = super::Problem)))]
pub async fn get_commit_patch(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, oid)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let a = access(&state, &s, &ns, &repo, Action::RepoRead).await?;
    if let Ok(id) = ObjectId::parse(oid.as_bytes()) {
        readable_commit(&state, &s, &a, &id).await?;
    }
    crate::plain::commit(&state, &a, &oid, crate::plain::Format::Patch).await
}

/// A commit with the files it changes (compared with its first parent).
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/commits/{oid}", tag = "repos", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("oid" = String, Path)),
    responses((status = 200, body = CommitDetail), (status = 404, body = super::Problem)))]
pub async fn get_commit(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, oid)): Path<(String, String, String)>,
) -> Result<Json<CommitDetail>, AppError> {
    let a = access(&state, &s, &ns, &repo, Action::RepoRead).await?;
    let git_dir = state.services.repo_path(a.repo.id);
    let oid = ObjectId::parse(oid.as_bytes()).map_err(|_| AppError::not_found())?;
    let oid = browse::resolve_commit(&state.runner, &git_dir, oid.as_str().as_bytes())
        .await
        .map_err(|e| AppError::internal(&e))?
        .ok_or_else(AppError::not_found)?;
    readable_commit(&state, &s, &a, &oid).await?;
    let mut reader = ObjectReader::open(&state.runner, &git_dir)
        .await
        .map_err(|e| AppError::internal(&e))?;
    let c = reader
        .read_raw_commit(&oid)
        .await
        .map_err(|e| AppError::internal(&e))?;
    let parents: Vec<ObjectId> = c
        .parents()
        .filter_map(|p| ObjectId::parse(p).ok())
        .collect();
    let (out, too_big) = browse::commit_diff(
        &state.runner,
        &git_dir,
        parents.first(),
        &oid,
        64 * 1024 * 1024,
    )
    .await
    .map_err(|e| AppError::internal(&e))?;
    let limits = &state.config.limits;
    let diff = slath_git::diff::parse(&out, limits.diff_max_files, limits.diff_max_lines);
    let inventory = state
        .services
        .diff_inventory(a.repo.id, parents.first(), &oid)
        .await?;
    let who = |h: &[u8]| -> (String, i64) {
        let s = String::from_utf8_lossy(h);
        let name = s.split(" <").next().unwrap_or("").to_owned();
        let t = s
            .rsplit('>')
            .next()
            .and_then(|r| r.split_whitespace().next())
            .and_then(|t| t.parse().ok())
            .unwrap_or(0);
        (name, t)
    };
    let (author, at) = who(c.header(b"author").unwrap_or_default());
    let (committer, _) = who(c.header(b"committer").unwrap_or_default());
    let max = limits.commit_subject_max_bytes.as_usize();
    let name = |name: &str| match crate::ui::browse::cut_text(name, max) {
        (start, true) => format!("{start}…"),
        (all, false) => all.to_owned(),
    };
    let message = lossy(&c.message);
    let (message, message_truncated) =
        crate::ui::browse::cut_text(&message, limits.render_max_file_bytes.as_usize());
    Ok(Json(CommitDetail {
        oid: oid.as_str().to_owned(),
        parents: parents
            .iter()
            .take(browse::MAX_PARENTS)
            .map(|p| p.as_str().to_owned())
            .collect(),
        author_name: name(&author),
        authored_at: unix(at),
        committer_name: name(&committer),
        message: message.to_owned(),
        message_truncated,
        files: diff
            .files
            .iter()
            .zip(&inventory.files)
            .map(|(f, e)| ChangedFile {
                class: e.class.as_str().to_owned(),
                reason: e.reason.clone(),
                path: lossy(f.path()),
                old_path: matches!(
                    f.status,
                    slath_git::diff::Status::Renamed | slath_git::diff::Status::Copied
                )
                .then(|| lossy(&f.old_path)),
                status: format!("{:?}", f.status).to_ascii_lowercase(),
                additions: f.additions,
                deletions: f.deletions,
                binary: f.binary,
            })
            .collect(),
        truncated: diff.truncated || too_big,
        left_out: inventory.left_out,
        files_limit: inventory.files_limit.map(str::to_owned),
    }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PathQuery {
    /// Path inside the repository (default: the root).
    pub path: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct TreeEntry {
    pub name: String,
    pub path: String,
    /// `dir`, `file`, `executable`, `symlink`, or `submodule`.
    #[serde(rename = "type")]
    pub kind: String,
    pub oid: String,
}

#[derive(Serialize, ToSchema)]
pub struct Tree {
    pub commit: String,
    pub path: String,
    pub entries: Vec<TreeEntry>,
}

/// The entries of a directory at a ref.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/tree/{ref}", tag = "repos", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("ref" = String, Path, description = "Branch, tag, or commit ID (percent-encode slashes)"), PathQuery),
    responses((status = 200, body = Tree), (status = 404, body = super::Problem)))]
pub async fn get_tree(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, reference)): Path<(String, String, String)>,
    Query(q): Query<PathQuery>,
) -> Result<Json<Tree>, AppError> {
    let a = access(&state, &s, &ns, &repo, Action::RepoRead).await?;
    let r = resolve(&state, &s, &a, &reference).await?;
    let path = repo_path(q.path.as_deref())?;
    let mut reader = ObjectReader::open(&state.runner, &state.services.repo_path(a.repo.id))
        .await
        .map_err(|e| AppError::internal(&e))?;
    let Some(PathObject::Tree(entries)) = browse::lookup_path(&mut reader, &r.commit, &path)
        .await
        .map_err(|e| AppError::internal(&e))?
    else {
        return Err(AppError::not_found());
    };
    let base = lossy(path.as_bytes());
    Ok(Json(Tree {
        commit: r.commit.as_str().to_owned(),
        entries: entries
            .iter()
            .map(|e| TreeEntry {
                name: lossy(&e.name),
                path: if base.is_empty() {
                    lossy(&e.name)
                } else {
                    format!("{base}/{}", lossy(&e.name))
                },
                kind: match e.kind() {
                    EntryKind::Tree => "dir",
                    EntryKind::File => "file",
                    EntryKind::Executable => "executable",
                    EntryKind::Symlink => "symlink",
                    EntryKind::Submodule => "submodule",
                }
                .to_owned(),
                oid: e.oid.as_str().to_owned(),
            })
            .collect(),
        path: base,
    }))
}

#[derive(Serialize, ToSchema)]
pub struct BlobContent {
    pub commit: String,
    pub path: String,
    pub oid: String,
    pub size: u64,
    /// `utf-8` or `base64`.
    pub encoding: String,
    pub content: String,
}

/// A file's content at a ref (up to the instance's render limit).
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/blob/{ref}", tag = "repos", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("ref" = String, Path), PathQuery),
    responses((status = 200, body = BlobContent), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn get_blob(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, reference)): Path<(String, String, String)>,
    Query(q): Query<PathQuery>,
) -> Result<Json<BlobContent>, AppError> {
    let a = access(&state, &s, &ns, &repo, Action::RepoRead).await?;
    let r = resolve(&state, &s, &a, &reference).await?;
    let path = repo_path(q.path.as_deref())?;
    let mut reader = ObjectReader::open(&state.runner, &state.services.repo_path(a.repo.id))
        .await
        .map_err(|e| AppError::internal(&e))?;
    let Some(PathObject::Blob { entry }) = browse::lookup_path(&mut reader, &r.commit, &path)
        .await
        .map_err(|e| AppError::internal(&e))?
    else {
        return Err(AppError::not_found());
    };
    if entry.kind() == EntryKind::Submodule {
        return Err(AppError::not_found());
    }
    let limit = state.config.limits.render_max_file_bytes.as_usize();
    let data = match reader
        .read_blob(&entry.oid, limit)
        .await
        .map_err(|e| AppError::internal(&e))?
    {
        Blob::Data(d) => d,
        Blob::TooLarge { .. } => {
            return Err(AppError::validation(vec![FieldError {
                field: "path".to_owned(),
                code: "too_large".to_owned(),
                message: "The file is too large; use the raw endpoint of the web UI.".to_owned(),
            }]));
        }
    };
    let (encoding, content) = match std::str::from_utf8(&data) {
        Ok(t) if !slath_markup::is_binary(&data) => ("utf-8", t.to_owned()),
        _ => (
            "base64",
            base64::engine::general_purpose::STANDARD.encode(&data),
        ),
    };
    Ok(Json(BlobContent {
        commit: r.commit.as_str().to_owned(),
        path: lossy(path.as_bytes()),
        oid: entry.oid.as_str().to_owned(),
        size: data.len() as u64,
        encoding: encoding.to_owned(),
        content,
    }))
}

#[derive(Serialize, ToSchema)]
pub struct Collaborator {
    pub username: String,
    /// `read`, `write`, `maintain`, or `admin`.
    pub role: String,
}

#[derive(Serialize, ToSchema)]
pub struct CollaboratorPage {
    pub items: Vec<Collaborator>,
    pub next_cursor: Option<String>,
}

/// A repository's collaborators (admins).
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/collaborators", tag = "repos", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), PageParams),
    responses((status = 200, body = CollaboratorPage), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn list_collaborators(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
    OriginalUri(uri): OriginalUri,
    Query(p): Query<PageParams>,
) -> Result<Response, AppError> {
    let a = access(&state, &s, &ns, &repo, Action::RepoRead).await?;
    let (offset, limit) = (p.offset(&state)?, p.limit(state.config.limits.api_page_max));
    let items: Vec<Collaborator> = state
        .services
        .list_collaborators(&s, &a)
        .await?
        .into_iter()
        .skip(offset)
        .take(limit + 1)
        .map(|c| Collaborator {
            username: c.name,
            role: slath_db::repos::role_str(c.role).to_owned(),
        })
        .collect();
    Ok(page(&state, &uri, items, offset, limit))
}

#[derive(Deserialize, ToSchema)]
pub struct PutCollaborator {
    /// `read`, `write`, `maintain`, or `admin`.
    pub role: String,
}

/// Adds a collaborator or changes their role (admins).
#[utoipa::path(put, path = "/api/v1/repos/{ns}/{repo}/collaborators/{user}", tag = "repos", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("user" = String, Path)), request_body = PutCollaborator,
    responses((status = 200, body = Collaborator), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn put_collaborator(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, user)): Path<(String, String, String)>,
    Json(c): Json<PutCollaborator>,
) -> Result<Json<Collaborator>, AppError> {
    let a = access(&state, &s, &ns, &repo, Action::RepoRead).await?;
    let role: Role = c.role.parse().map_err(|_| {
        AppError::validation(vec![FieldError {
            field: "role".to_owned(),
            code: "invalid".to_owned(),
            message: "Use read, write, maintain, or admin.".to_owned(),
        }])
    })?;
    state.services.set_collaborator(&s, &a, &user, role).await?;
    Ok(Json(Collaborator {
        username: user,
        role: c.role,
    }))
}

/// Removes a collaborator (admins).
#[utoipa::path(delete, path = "/api/v1/repos/{ns}/{repo}/collaborators/{user}", tag = "repos", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("user" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn delete_collaborator(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, user)): Path<(String, String, String)>,
) -> Result<StatusCode, AppError> {
    let a = access(&state, &s, &ns, &repo, Action::RepoRead).await?;
    state.services.remove_collaborator(&s, &a, &user).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, ToSchema)]
pub struct ProtectionRule {
    pub id: String,
    /// Glob on the short branch name (`*` doesn't cross `/`).
    pub pattern: String,
    pub block_force_push: bool,
    pub block_deletion: bool,
    pub require_mr: bool,
    /// `write`, `maintain`, `admin`, or `nobody`.
    pub push_role: String,
    /// Approvals by people with write access, other than the author.
    pub required_approvals: i32,
    /// New changes dismiss approvals (a rebase that changes nothing else doesn't).
    pub dismiss_stale_approvals: bool,
    pub require_resolved_threads: bool,
    /// The target must be an ancestor of the source.
    pub require_up_to_date: bool,
    pub bots_count_as_approvers: bool,
    /// Status contexts that must be `success` on the commit that lands.
    pub required_status_contexts: Vec<String>,
    /// Per context, the users or bots whose statuses count, and `slath` for
    /// Slath's own CI (none listed: anyone allowed, except the author and
    /// the author's bots).
    pub status_reporters: std::collections::BTreeMap<String, Vec<String>>,
    /// Per context, what it applies to; a context without an entry is
    /// always required.
    pub status_applies_to: std::collections::BTreeMap<String, AppliesToBody>,
    /// The required contexts that `skipped` meets, too.
    pub status_skipped_ok: Vec<String>,
    /// Statuses on the head also count for rebase and merge commits.
    pub statuses_on_head_ok: bool,
    /// Any new revision makes earlier approvals stale, even a rebase.
    pub dismiss_approvals_on_new_revision: bool,
    /// Bots that may merge into and push to matching branches; other bots
    /// can't (bots must be listed by every matching rule).
    pub bot_merge_allowlist: Vec<String>,
    /// A bot's merge request marked ready reaches its reviewers only once
    /// the required checks pass on its head.
    pub ready_waits_for_checks: bool,
    /// The one-maintainer policy: while exactly one person has write
    /// access, their review of the exact head counts in place of approvals.
    pub single_maintainer: bool,
    /// Facts of a merge request's diff that need an approval by a person:
    /// `outside_scope`, `dependencies`, `deleted_tests`, `added_binaries`,
    /// `mode_changes`, `hidden_characters`, `secrets`, `bot_sign_offs`.
    pub fact_rules: Vec<String>,
    /// Every changed file must have been viewed by a counting approver.
    pub require_viewed_files: bool,
    /// Path classes whose changes need an approval by one of the listed
    /// users or members of the listed teams (`org/team`).
    pub class_rules: Vec<ClassRuleBody>,
    /// Review tiers, most demanding first; `standard` stands for this
    /// rule's own requirements (last when it isn't listed). Empty: no tiers.
    pub tiers: Vec<TierBody>,
    /// The status that proposes one of the tiers; null for none.
    pub proposed_tier: Option<ProposedTierBody>,
    /// The owners of every area a merge request touches approve
    /// (`OWNERS.toml` files on the default branch).
    pub require_owners: bool,
    /// `org/team` whose members may approve for any owner; null for none.
    pub owners_override: Option<String>,
    /// Changes land one after the other through the merge queue, where an
    /// entry may wait this many minutes for its checks; null: no queue.
    pub merge_queue_minutes: Option<i32>,
    /// Changes to different projects are tested and land independently
    /// there, so what lands can differ from what was tested by other
    /// projects.
    pub merge_queue_lanes: bool,
    /// The status whose `affected_targets` make changes wait for each other
    /// as well; null for none.
    pub merge_queue_targets: Option<QueueTargetsBody>,
    /// When more wait there than can be tested at once, so many are tested
    /// as one commit; null: each on its own.
    pub merge_queue_batch: Option<i32>,
}

/// A review tier, or the `standard` marker (a name and nothing else).
/// Tiers above `standard` match when any condition holds, tiers below only
/// when all hold.
#[derive(Serialize, Deserialize, ToSchema, Default)]
pub struct TierBody {
    /// 1–40 of `a-z`, `0-9`, and `-`, starting with a letter.
    pub name: String,
    /// Facts (`sensitive_paths`, `outside_scope`, `dependencies`,
    /// `deleted_tests`, `added_binaries`, `mode_changes`,
    /// `hidden_characters`, `secrets`, `bot_sign_offs`) and path classes;
    /// any of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<String>,
    /// Path classes every changed path is in one of.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only: Vec<String>,
    /// Kinds of author: `person`, `bot`, `work_order`,
    /// `outside_contributor`, `first_time_contributor`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub by: Vec<String>,
    /// Status contexts reported as failing (tiers above `standard` only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reported: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines_over: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines_at_most: Option<u32>,
    /// Counting approvals each change of the tier needs (0–20); required
    /// except for `standard`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approvals: Option<u8>,
    /// Status contexts required on the commit that lands, each with the
    /// user or bot names whose statuses count (empty: anyone allowed).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<TierCheckBody>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub every_file_viewed: bool,
    /// The owners of every touched area approve.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub owners: bool,
    /// The accountable person reviews a bot's work (never an approval).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub accountable_review: bool,
}

/// A status context a tier requires, and whose statuses count.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct TierCheckBody {
    pub context: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reporters: Vec<String>,
}

impl From<slath_core::tiers::Tier> for TierBody {
    fn from(t: slath_core::tiers::Tier) -> Self {
        Self {
            name: t.name,
            changes: t.changes,
            only: t.only,
            by: t.by,
            reported: t.reported,
            lines_over: t.lines_over,
            lines_at_most: t.lines_at_most,
            approvals: t.approvals,
            checks: t
                .checks
                .into_iter()
                .map(|c| TierCheckBody {
                    context: c.context,
                    reporters: c.reporters,
                })
                .collect(),
            every_file_viewed: t.every_file_viewed,
            owners: t.owners,
            accountable_review: t.accountable_review,
        }
    }
}

impl From<TierBody> for slath_core::tiers::Tier {
    fn from(t: TierBody) -> Self {
        Self {
            name: t.name,
            changes: t.changes,
            only: t.only,
            by: t.by,
            reported: t.reported,
            lines_over: t.lines_over,
            lines_at_most: t.lines_at_most,
            approvals: t.approvals,
            checks: t
                .checks
                .into_iter()
                .map(|c| slath_core::tiers::Check {
                    context: c.context,
                    reporters: c.reporters,
                })
                .collect(),
            every_file_viewed: t.every_file_viewed,
            owners: t.owners,
            accountable_review: t.accountable_review,
        }
    }
}

/// What a required context applies to: it's required only when what
/// would land changes a path in one of these projects or path classes (as
/// the default branch defines them), or matching one of these globs. A
/// name the default branch doesn't define keeps the context required.
#[derive(Serialize, Deserialize, ToSchema, Default)]
pub struct AppliesToBody {
    #[serde(default)]
    pub projects: Vec<String>,
    #[serde(default)]
    pub classes: Vec<String>,
    /// Globs of the sensitive-path syntax (`**`, `*`, `?`).
    #[serde(default)]
    pub paths: Vec<String>,
}

impl From<slath_core::check_scope::AppliesTo> for AppliesToBody {
    fn from(a: slath_core::check_scope::AppliesTo) -> Self {
        Self {
            projects: a.projects,
            classes: a.classes,
            paths: a.paths,
        }
    }
}

impl From<AppliesToBody> for slath_core::check_scope::AppliesTo {
    fn from(a: AppliesToBody) -> Self {
        Self {
            projects: a.projects,
            classes: a.classes,
            paths: a.paths,
        }
    }
}

/// A path class and who must approve changes to it: one of these users,
/// or a member of one of these teams (`org/team`).
#[derive(Serialize, Deserialize, ToSchema)]
pub struct ClassRuleBody {
    pub class: String,
    pub approvers: Vec<String>,
}

/// A status that proposes a review tier: its latest report on the commit
/// that lands has to be `success`, and its description a tier's name. Slath
/// records the proposal when the merge request lands, to compare it with
/// what becomes of the change (`GET …/landings/outcomes`). It never applies
/// it.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct ProposedTierBody {
    pub context: String,
    /// Names of the users or bots whose reports count; empty: anyone's who
    /// may report statuses, but never the author's or their bots'.
    #[serde(default)]
    pub reporters: Vec<String>,
}

/// A status that a build tool reports on the head of a merge request, with
/// the targets that it affects. It has to be `success`.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct QueueTargetsBody {
    pub context: String,
    /// Names of the users or bots whose reports count; empty: anyone's who
    /// may report statuses, but never the author's or their bots'.
    #[serde(default)]
    pub reporters: Vec<String>,
}

impl ProtectionRule {
    async fn load(
        state: &AppState,
        p: slath_db::protections::Protection,
    ) -> Result<Self, AppError> {
        let status_reporters = state.services.reporter_names(&p).await?;
        let bot_merge_allowlist = state.services.bot_merger_names(&p).await?;
        let class_rules = state
            .services
            .class_rule_names(&p)
            .await?
            .into_iter()
            .map(|(class, approvers)| ClassRuleBody { class, approvers })
            .collect();
        let tiers = state
            .services
            .tier_names(&p)
            .await?
            .into_iter()
            .map(TierBody::from)
            .collect();
        let proposed_tier = state.services.proposer_names(&p).await?;
        let proposed_tier =
            proposed_tier.map(|(context, reporters)| ProposedTierBody { context, reporters });
        let targets = state.services.queue_target_names(&p).await?;
        let merge_queue_targets =
            targets.map(|(context, reporters)| QueueTargetsBody { context, reporters });
        let owners_override = state.services.owners_override_name(&p).await?;
        let status_applies_to = slath_service::protections::applies_to_of(&p)
            .into_iter()
            .map(|(c, a)| (c, a.into()))
            .collect();
        Ok(Self {
            status_reporters,
            status_applies_to,
            bot_merge_allowlist,
            class_rules,
            tiers,
            proposed_tier,
            owners_override,
            merge_queue_targets,
            ..p.into()
        })
    }
}

impl From<slath_db::protections::Protection> for ProtectionRule {
    fn from(p: slath_db::protections::Protection) -> Self {
        Self {
            required_status_contexts: p.required_status_contexts.clone(),
            status_reporters: std::collections::BTreeMap::new(),
            status_applies_to: std::collections::BTreeMap::new(),
            status_skipped_ok: p.status_skipped_ok.clone(),
            bot_merge_allowlist: Vec::new(),
            statuses_on_head_ok: p.statuses_on_head_ok,
            dismiss_approvals_on_new_revision: p.dismiss_approvals_on_new_revision,
            ready_waits_for_checks: p.ready_waits_for_checks,
            single_maintainer: p.single_maintainer,
            fact_rules: p.fact_rules.clone(),
            require_viewed_files: p.require_viewed_files,
            class_rules: Vec::new(),
            tiers: Vec::new(),
            proposed_tier: None,
            require_owners: p.require_owners,
            owners_override: None,
            merge_queue_minutes: p.merge_queue_minutes,
            merge_queue_lanes: p.merge_queue_lanes,
            merge_queue_targets: None,
            merge_queue_batch: p.merge_queue_batch,
            id: p.id.to_string(),
            pattern: p.pattern,
            block_force_push: p.block_force_push,
            block_deletion: p.block_deletion,
            require_mr: p.require_mr,
            push_role: p.push_role,
            required_approvals: p.required_approvals,
            dismiss_stale_approvals: p.dismiss_stale_approvals,
            require_resolved_threads: p.require_resolved_threads,
            require_up_to_date: p.require_up_to_date,
            bots_count_as_approvers: p.bots_count_as_approvers,
        }
    }
}

/// A deploy key: an SSH key of this repository for machines.
#[derive(Serialize, ToSchema)]
pub struct DeployKey {
    pub id: String,
    pub title: String,
    pub key_type: String,
    /// `SHA256:` fingerprint as `ssh-keygen -l` prints it.
    pub fingerprint: String,
    /// It may push; otherwise it only reads.
    pub can_push: bool,
    /// Who added it (`None` once their account is gone).
    pub added_by: Option<String>,
    pub created_at: String,
    pub last_used_at: Option<String>,
}

impl From<slath_db::ssh_keys::DeployKeyRow> for DeployKey {
    fn from(k: slath_db::ssh_keys::DeployKeyRow) -> Self {
        Self {
            id: k.id.to_string(),
            title: k.title,
            key_type: k.key_type,
            fingerprint: k.fingerprint,
            can_push: k.can_push,
            added_by: k.added_by,
            created_at: ts(k.created_at),
            last_used_at: k.last_used_at.map(ts),
        }
    }
}

/// The repository's deploy keys (admins).
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/keys", tag = "repos", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path)),
    responses((status = 200, body = Vec<DeployKey>), (status = 401, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn list_deploy_keys(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Json<Vec<DeployKey>>, AppError> {
    let (_, keys) = state.services.deploy_keys(&s, &ns, &repo).await?;
    Ok(Json(keys.into_iter().map(Into::into).collect()))
}

#[derive(Deserialize, ToSchema)]
pub struct NewDeployKey {
    /// Defaults to the key's comment.
    #[serde(default)]
    pub title: Option<String>,
    /// One `authorized_keys` line: `<type> <base64> [comment]`.
    #[serde(default)]
    pub key: String,
    /// Allow pushing; default: read-only.
    #[serde(default)]
    pub can_push: bool,
}

/// Adds a deploy key (admins). A key already in use by anyone is refused.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/keys", tag = "repos", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path)), request_body = NewDeployKey,
    responses((status = 201, body = DeployKey), (status = 401, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn add_deploy_key(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
    Json(k): Json<NewDeployKey>,
) -> Result<Response, AppError> {
    let key = state
        .services
        .add_deploy_key(
            &s,
            false,
            (&ns, &repo),
            k.title.as_deref().unwrap_or(""),
            &k.key,
            k.can_push,
        )
        .await?;
    Ok((StatusCode::CREATED, Json(DeployKey::from(key))).into_response())
}

/// Removes a deploy key (admins).
#[utoipa::path(delete, path = "/api/v1/repos/{ns}/{repo}/keys/{id}", tag = "repos", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn remove_deploy_key(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id)): Path<(String, String, String)>,
) -> Result<StatusCode, AppError> {
    let id = id.parse().map_err(|_| AppError::not_found())?;
    state
        .services
        .remove_deploy_key(&s, false, (&ns, &repo), id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A repository's sensitive paths.
#[derive(Serialize, ToSchema)]
pub struct SensitivePathsBody {
    /// Built in; they always apply.
    pub defaults: Vec<&'static str>,
    /// Added for every repository by the instance's administrators
    /// (`[sensitive_paths] extra`); they always apply too.
    pub instance: Vec<String>,
    /// The repository's own globs (`**`, `*`, `?`).
    pub paths: Vec<String>,
}

impl From<slath_core::sensitive_paths::SensitivePaths> for SensitivePathsBody {
    fn from(s: slath_core::sensitive_paths::SensitivePaths) -> Self {
        Self {
            defaults: slath_core::sensitive_paths::DEFAULTS.to_vec(),
            instance: s.instance().to_vec(),
            paths: s.extra().to_vec(),
        }
    }
}

/// Files bots can't change and merge requests need a maintainer's approval
/// for: the built-in defaults and the repository's own globs.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/sensitive-paths", tag = "repos", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path)),
    responses((status = 200, body = SensitivePathsBody), (status = 404, body = super::Problem)))]
pub async fn get_sensitive_paths(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Json<SensitivePathsBody>, AppError> {
    Ok(Json(
        state
            .services
            .repo_sensitive_paths(&s, &ns, &repo)
            .await?
            .into(),
    ))
}

/// A path class in effect.
#[derive(Serialize, ToSchema)]
pub struct PathClassBody {
    pub name: String,
    /// Whether Slath defines it; `.slath/paths.toml` can only add to it.
    pub built_in: bool,
    /// Its built-in globs.
    pub built_in_globs: Vec<String>,
    /// The globs `.slath/paths.toml` adds.
    pub file_globs: Vec<String>,
    /// Whether its files fold in diffs.
    pub fold: bool,
    /// What a reviewer should check in its files (at most 1 KiB of plain
    /// text from `.slath/paths.toml`); nothing enforces it.
    pub description: Option<String>,
    /// Files of the default branch's tree in the class.
    pub files: usize,
}

/// An entry of `.slath/paths.toml` that doesn't apply, and why.
#[derive(Serialize, ToSchema)]
pub struct PathClassError {
    /// The class's table, or null for the whole file.
    pub class: Option<String>,
    pub message: String,
}

/// A class the tree suggests, with the globs that would define it. It
/// changes nothing until a merge request adds it to `.slath/paths.toml`.
#[derive(Serialize, ToSchema)]
pub struct PathClassProposal {
    pub name: String,
    pub globs: Vec<String>,
}

/// The path classes of a repository: the built-in ones and those of
/// `.slath/paths.toml` on its default branch.
#[derive(Serialize, ToSchema)]
pub struct PathClassesBody {
    pub classes: Vec<PathClassBody>,
    pub errors: Vec<PathClassError>,
    pub proposals: Vec<PathClassProposal>,
    /// Whether the default branch has `.slath/paths.toml`.
    pub has_file: bool,
    /// Whether the tree had more files than `limits.path_classes_tree_max_files`;
    /// the counts and proposals then cover only those.
    pub files_cut: bool,
}

impl From<slath_service::path_classes::PathClassesView> for PathClassesBody {
    fn from(v: slath_service::path_classes::PathClassesView) -> Self {
        Self {
            classes: v
                .classes
                .into_iter()
                .map(|c| PathClassBody {
                    name: c.class.name,
                    built_in: c.class.built_in,
                    built_in_globs: c.class.built_in_globs,
                    file_globs: c.class.file_globs,
                    fold: c.class.fold,
                    description: c.class.description,
                    files: c.files,
                })
                .collect(),
            errors: v
                .errors
                .into_iter()
                .map(|e| PathClassError {
                    class: e.class,
                    message: e.message,
                })
                .collect(),
            proposals: v
                .proposals
                .into_iter()
                .map(|p| PathClassProposal {
                    name: p.name.to_owned(),
                    globs: p.globs,
                })
                .collect(),
            has_file: v.has_file,
            files_cut: v.files_cut,
        }
    }
}

/// The repository's path classes as its default branch defines them, with
/// the errors of `.slath/paths.toml` and the classes its tree suggests.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/path-classes", tag = "repos", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path)),
    responses((status = 200, body = PathClassesBody), (status = 404, body = super::Problem)))]
pub async fn get_path_classes(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Json<PathClassesBody>, AppError> {
    Ok(Json(
        state
            .services
            .repo_path_classes(&s, &ns, &repo)
            .await?
            .into(),
    ))
}

/// The owner files of the default branch and what they cover.
#[derive(Serialize, ToSchema)]
pub struct OwnersBody {
    /// Every owner file with its errors (which break the owners
    /// requirement) and warnings.
    pub files: Vec<OwnerFileBody>,
    /// Folders whose files no owner file covers, with their numbers of
    /// files; at most 100.
    pub unowned: Vec<UnownedBody>,
    /// More folders are unowned than listed.
    pub unowned_cut: bool,
    /// The tree had more files than were looked at.
    pub files_cut: bool,
    /// Named owners who can't approve anymore.
    pub stale: Vec<StaleOwnerBody>,
    /// From review history, not rules: per top-level folder without an
    /// owner file, the people whose approvals counted on merged changes
    /// there in the last 90 days.
    pub suggestions: Vec<OwnerSuggestionBody>,
    /// The default branch's `CODEOWNERS` file, which can be converted;
    /// null without one.
    pub codeowners: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct OwnerFileBody {
    pub path: String,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub struct UnownedBody {
    pub folder: String,
    pub files: usize,
}

#[derive(Serialize, ToSchema)]
pub struct StaleOwnerBody {
    pub name: String,
    pub why: String,
    pub files: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub struct OwnerSuggestionBody {
    pub folder: String,
    pub people: Vec<SuggestedOwnerBody>,
}

#[derive(Serialize, ToSchema)]
pub struct SuggestedOwnerBody {
    pub name: String,
    /// Merged merge requests whose changes there they approved.
    pub approvals: usize,
}

impl From<slath_service::owner_checks::OwnersView> for OwnersBody {
    fn from(v: slath_service::owner_checks::OwnersView) -> Self {
        Self {
            files: v
                .files
                .into_iter()
                .map(|(path, issues)| OwnerFileBody {
                    path,
                    errors: issues
                        .iter()
                        .filter(|i| i.level == "error")
                        .map(|i| i.message.clone())
                        .collect(),
                    warnings: issues
                        .iter()
                        .filter(|i| i.level != "error")
                        .map(|i| i.message.clone())
                        .collect(),
                })
                .collect(),
            unowned: v
                .unowned
                .into_iter()
                .map(|u| UnownedBody {
                    folder: u.folder,
                    files: u.files,
                })
                .collect(),
            unowned_cut: v.unowned_cut,
            files_cut: v.files_cut,
            stale: v
                .stale
                .into_iter()
                .map(|x| StaleOwnerBody {
                    name: x.name,
                    why: x.why,
                    files: x.files,
                })
                .collect(),
            suggestions: v
                .suggestions
                .into_iter()
                .map(|x| OwnerSuggestionBody {
                    folder: x.folder,
                    people: x
                        .people
                        .into_iter()
                        .map(|(name, approvals)| SuggestedOwnerBody { name, approvals })
                        .collect(),
                })
                .collect(),
            codeowners: v.codeowners,
        }
    }
}

/// The owner files of the default branch: their errors and warnings,
/// unowned folders, stale owners, and suggestions from review history.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/owners", tag = "repos", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path)),
    responses((status = 200, body = OwnersBody), (status = 404, body = super::Problem)))]
pub async fn get_owners(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Json<OwnersBody>, AppError> {
    Ok(Json(
        state.services.repo_owners(&s, &ns, &repo).await?.into(),
    ))
}

/// Converts the default branch's `CODEOWNERS` into owner files and opens
/// a merge request with them and a report of what doesn't convert
/// exactly (people with write access, not bots). 404 without a
/// `CODEOWNERS` file.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/owners/from-codeowners", tag = "repos", security(("token" = ["repo:write", "mrs:write"])), params(("ns" = String, Path), ("repo" = String, Path)),
    responses((status = 201, body = super::merge_requests::MergeRequest), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn propose_owners(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<(StatusCode, Json<super::merge_requests::MergeRequest>), AppError> {
    let m = state
        .services
        .propose_owners_from_codeowners(&s, &ns, &repo)
        .await?;
    let body = super::merge_requests::render(&state, &s, &ns, &repo, m).await?;
    Ok((StatusCode::CREATED, Json(body)))
}

/// The repository's own sensitive paths to set.
#[derive(Deserialize, ToSchema)]
pub struct PutSensitivePaths {
    /// At most 100 globs of at most 255 bytes; they replace the current ones.
    #[serde(default)]
    pub paths: Vec<String>,
}

/// Replaces the repository's own sensitive paths (admins); the defaults
/// always apply. Audited.
#[utoipa::path(put, path = "/api/v1/repos/{ns}/{repo}/sensitive-paths", tag = "repos", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path)), request_body = PutSensitivePaths,
    responses((status = 200, body = SensitivePathsBody), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn put_sensitive_paths(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
    Json(b): Json<PutSensitivePaths>,
) -> Result<Json<SensitivePathsBody>, AppError> {
    Ok(Json(
        state
            .services
            .set_sensitive_paths(&s, &ns, &repo, &b.paths)
            .await?
            .into(),
    ))
}

/// A repository's branch protection rules (admins).
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/protections", tag = "repos", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path)),
    responses((status = 200, body = Vec<ProtectionRule>), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn list_protections(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Json<Vec<ProtectionRule>>, AppError> {
    let mut out = Vec::new();
    for r in state.services.protections(&s, &ns, &repo).await? {
        out.push(ProtectionRule::load(&state, r).await?);
    }
    Ok(Json(out))
}

/// Every field is optional in the JSON so that authorization runs before
/// validation (a missing pattern is a 422 only for those allowed to ask).
#[derive(Deserialize, ToSchema)]
pub struct PostProtection {
    #[serde(default)]
    pub pattern: String,
    #[serde(default = "yes")]
    pub block_force_push: bool,
    #[serde(default = "yes")]
    pub block_deletion: bool,
    #[serde(default)]
    pub require_mr: bool,
    /// `write` (default), `maintain`, `admin`, or `nobody`.
    #[serde(default = "write")]
    pub push_role: String,
    /// Default 1.
    #[serde(default = "one")]
    pub required_approvals: i32,
    #[serde(default = "yes")]
    pub dismiss_stale_approvals: bool,
    #[serde(default)]
    pub require_resolved_threads: bool,
    #[serde(default)]
    pub require_up_to_date: bool,
    #[serde(default)]
    pub bots_count_as_approvers: bool,
    #[serde(default)]
    pub required_status_contexts: Vec<String>,
    /// Per context, user or bot names whose statuses count; `slath` stands
    /// for Slath's own CI.
    #[serde(default)]
    pub status_reporters: std::collections::BTreeMap<String, Vec<String>>,
    /// Per required context, what it applies to: at most 20 projects,
    /// path classes, and globs together. An entry for a context that
    /// isn't required, a bad name, or a bad glob is 422
    /// `status_applies_to`. Names the default branch doesn't define are
    /// accepted and keep the context required until it does.
    #[serde(default)]
    pub status_applies_to: std::collections::BTreeMap<String, AppliesToBody>,
    /// The required contexts that `skipped` meets, too, since they don't
    /// always have to run.
    #[serde(default)]
    pub status_skipped_ok: Vec<String>,
    #[serde(default = "yes")]
    pub statuses_on_head_ok: bool,
    #[serde(default)]
    pub dismiss_approvals_on_new_revision: bool,
    /// Names of the bots that may merge into and push to matching branches.
    #[serde(default)]
    pub bot_merge_allowlist: Vec<String>,
    /// A bot's merge request marked ready reaches its reviewers only once
    /// the required checks pass on its head.
    #[serde(default = "yes")]
    pub ready_waits_for_checks: bool,
    /// The one-maintainer policy (people only; bots can't turn it on).
    #[serde(default)]
    pub single_maintainer: bool,
    /// Facts that need an approval by a person: `outside_scope`,
    /// `dependencies`, `deleted_tests`, `added_binaries`, `mode_changes`,
    /// `hidden_characters`, `secrets`, `bot_sign_offs`; others are 422
    /// `fact_rules`.
    #[serde(default)]
    pub fact_rules: Vec<String>,
    /// Every changed file must have been viewed by a counting approver.
    #[serde(default)]
    pub require_viewed_files: bool,
    /// Path classes whose changes need an approval by one of their
    /// approvers: people (not bots) or teams (`org/team`) of the
    /// repository's organization; at most 20 classes of 10 approvers.
    /// Unknown names are 422 `class_rules`; a class that the default branch
    /// doesn't define yet is accepted, and blocks merging until it does.
    #[serde(default)]
    pub class_rules: Vec<ClassRuleBody>,
    /// Review tiers, most demanding first, with `standard` for this rule's
    /// own requirements (where its approvals fit when left out); at most
    /// 10. Each tier needs at least as many approvals as those below it;
    /// tiers below `standard` can't use `reported`. A tier needing no
    /// approvals lets changes merge without human review (never sensitive
    /// paths, files outside a work order's scope, or hidden characters);
    /// bots can't save one. Problems are 422 `tiers`.
    #[serde(default)]
    pub tiers: Vec<TierBody>,
    /// The status that proposes one of the tiers, which Slath records and
    /// never applies. Problems are 422 `proposed_tier`.
    #[serde(default)]
    pub proposed_tier: Option<ProposedTierBody>,
    /// The owners of every area a merge request touches approve.
    #[serde(default)]
    pub require_owners: bool,
    /// `org/team` of the repository's organization whose members may
    /// approve for any owner; unknown teams are 422 `owners_override`.
    #[serde(default)]
    pub owners_override: Option<String>,
    /// Changes land one after the other through the merge queue, each
    /// tested as the commit that the branch then points to. An entry may
    /// wait this long for its checks, 5 to 1440 minutes. It needs at least
    /// one required check (422 `merge_queue_minutes`).
    #[serde(default)]
    pub merge_queue_minutes: Option<i32>,
    /// Changes to different projects (`GET …/projects`) don't wait for each
    /// other: each is tested with those ahead of it that share a project,
    /// and lands if what has landed besides touches none of its projects.
    /// A change outside every project waits for all. Without a queue it's
    /// 422 `merge_queue_lanes`.
    #[serde(default)]
    pub merge_queue_lanes: bool,
    /// The status whose `affected_targets` make changes wait for each other
    /// as well, for projects that depend on others. A change without such a
    /// report waits for all. Problems are 422 `merge_queue_targets`.
    #[serde(default)]
    pub merge_queue_targets: Option<QueueTargetsBody>,
    /// When more wait than can be tested at once, so many (2 to 20) are
    /// tested as one commit and land together. If that fails, the queue
    /// tests smaller parts until it has found the cause. Problems are 422
    /// `merge_queue_batch`.
    #[serde(default)]
    pub merge_queue_batch: Option<i32>,
}

const fn one() -> i32 {
    1
}

const fn yes() -> bool {
    true
}

fn write() -> String {
    "write".to_owned()
}

/// Creates the rule for a pattern, or replaces it (admins).
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/protections", tag = "repos", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path)), request_body = PostProtection,
    responses((status = 200, body = ProtectionRule), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn post_protection(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
    Json(mut p): Json<PostProtection>,
) -> Result<Json<ProtectionRule>, AppError> {
    let pattern = p.pattern.trim().to_owned();
    // Access first: a repository the caller can't manage answers the
    // same whatever the body.
    state.services.protections(&s, &ns, &repo).await?;
    let applies = p.status_applies_to.keys().map(|c| ("status_applies_to", c));
    let skipped = p.status_skipped_ok.iter().map(|c| ("status_skipped_ok", c));
    if let Some((field, ctx)) = applies
        .chain(skipped)
        .find(|(_, c)| !p.required_status_contexts.contains(c))
    {
        return Err(slath_service::ServiceError::invalid(
            field,
            "unknown",
            format!("{ctx} isn’t a required status context of this rule."),
        )
        .into());
    }
    state
        .services
        .set_protection(
            &s,
            &ns,
            &repo,
            slath_service::protections::RuleInput {
                pattern: pattern.clone(),
                block_force_push: p.block_force_push,
                block_deletion: p.block_deletion,
                require_mr: p.require_mr,
                push_role: p.push_role,
                required_approvals: p.required_approvals,
                dismiss_stale_approvals: p.dismiss_stale_approvals,
                require_resolved_threads: p.require_resolved_threads,
                require_up_to_date: p.require_up_to_date,
                bots_count_as_approvers: p.bots_count_as_approvers,
                required_checks: p
                    .required_status_contexts
                    .iter()
                    .map(|c| CheckInput {
                        context: c.clone(),
                        reporters: p.status_reporters.get(c).cloned().unwrap_or_default(),
                        applies_to: p
                            .status_applies_to
                            .remove(c)
                            .map(Into::into)
                            .unwrap_or_default(),
                        when: Vec::new(),
                        skipped_ok: p.status_skipped_ok.contains(c),
                    })
                    .collect(),
                statuses_on_head_ok: p.statuses_on_head_ok,
                dismiss_approvals_on_new_revision: p.dismiss_approvals_on_new_revision,
                bot_merge_allowlist: p.bot_merge_allowlist,
                ready_waits_for_checks: p.ready_waits_for_checks,
                single_maintainer: p.single_maintainer,
                fact_rules: p.fact_rules,
                require_viewed_files: p.require_viewed_files,
                class_rules: p
                    .class_rules
                    .into_iter()
                    .map(|c| (c.class, c.approvers))
                    .collect(),
                tiers: p.tiers.into_iter().map(Into::into).collect(),
                proposed_tier: p.proposed_tier.map(|check| CheckInput {
                    context: check.context,
                    reporters: check.reporters,
                    ..CheckInput::default()
                }),
                require_owners: p.require_owners,
                owners_override: p.owners_override.unwrap_or_default(),
                merge_queue_minutes: p.merge_queue_minutes,
                merge_queue_lanes: p.merge_queue_lanes,
                merge_queue_targets: p.merge_queue_targets.map(|check| CheckInput {
                    context: check.context,
                    reporters: check.reporters,
                    ..CheckInput::default()
                }),
                merge_queue_batch: p.merge_queue_batch,
            },
        )
        .await?;
    let rule = state
        .services
        .protections(&s, &ns, &repo)
        .await?
        .into_iter()
        .find(|r| r.pattern == pattern)
        .ok_or_else(AppError::not_found)?;
    Ok(Json(ProtectionRule::load(&state, rule).await?))
}

/// Removes a rule (admins).
#[utoipa::path(delete, path = "/api/v1/repos/{ns}/{repo}/protections/{id}", tag = "repos", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn delete_protection(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id)): Path<(String, String, String)>,
) -> Result<StatusCode, AppError> {
    let id = id.parse().map_err(|_| AppError::not_found())?;
    state.services.delete_protection(&s, &ns, &repo, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, ToSchema)]
pub struct NewFork {
    /// Required: your username or an organization you belong to.
    #[serde(default)]
    pub namespace: String,
    /// Defaults to the parent's name.
    pub name: Option<String>,
    /// `public`, `internal`, or `private`; defaults to the parent's, and
    /// can't be more visible than it.
    pub visibility: Option<String>,
    /// Copy only the default branch (and its tags).
    #[serde(default)]
    pub default_branch_only: bool,
}

#[derive(Serialize, ToSchema)]
pub struct Fork {
    pub repository: Repo,
    /// `namespace/name` of the parent, if you can read it.
    pub parent: Option<String>,
    /// The parent was deleted.
    pub parent_deleted: bool,
    /// `queued`, `running`, `done`, or `failed`. Pushes wait until `done`.
    pub state: String,
    /// Why it failed.
    pub error: Option<String>,
    /// Commits on the default branch that the parent's lacks, and the
    /// other way round (when both have it and you can read the parent).
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
}

async fn fork_json(state: &AppState, subject: &Subject, a: &RepoAccess) -> Result<Fork, AppError> {
    let f = state
        .services
        .fork_status(subject, a)
        .await?
        .ok_or_else(AppError::not_found)?;
    let cmp = state
        .services
        .fork_compare(subject, a, &a.repo.default_branch)
        .await?;
    Ok(Fork {
        repository: repo_json(state, &a.repo),
        parent: f.parent,
        parent_deleted: f.parent_deleted,
        state: f.state,
        error: f.error,
        ahead: cmp.as_ref().map(|c| c.ahead),
        behind: cmp.as_ref().map(|c| c.behind),
    })
}

#[derive(Deserialize, ToSchema)]
pub struct SyncBody {
    /// Required: the fork's branch to bring up to the parent's branch of
    /// the same name.
    #[serde(default)]
    pub branch: String,
    /// If both have their own commits, drop the fork's (a force update).
    #[serde(default)]
    pub discard: bool,
}

#[derive(Serialize, ToSchema)]
pub struct SyncResult {
    /// `up_to_date`, `fast_forwarded`, `created`, `discarded`, or
    /// `diverged` (nothing changed; see `ahead` and `behind`).
    pub result: String,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
}

/// Brings a fork's branch up to its parent's (`repo:write`): a
/// fast-forward, or with `discard` a force update. Branch protection of the
/// fork applies.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/sync", tag = "repos", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path)), request_body = SyncBody,
    responses((status = 200, body = SyncResult), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn sync_fork(
    State(state): State<AppState>,
    ApiUser(subject): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
    Json(b): Json<SyncBody>,
) -> Result<Json<SyncResult>, AppError> {
    let r = state
        .services
        .sync_fork(&subject, (&ns, &repo), &b.branch, b.discard, false)
        .await?;
    let (ahead, behind) = match r {
        slath_service::forks::Synced::Diverged { ahead, behind } => (Some(ahead), Some(behind)),
        _ => (None, None),
    };
    Ok(Json(SyncResult {
        result: r.as_str().to_owned(),
        ahead,
        behind,
    }))
}

/// Forks a repository into a namespace of yours (`repo:write`). Copying
/// runs in the background; poll the fork's `/fork` until it's `done`.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/forks", tag = "repos", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path)), request_body = NewFork,
    responses((status = 202, body = Fork), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn create_fork(
    State(state): State<AppState>,
    ApiUser(subject): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
    Json(n): Json<NewFork>,
) -> Result<Response, AppError> {
    let v = n.visibility.as_deref().map(visibility).transpose()?;
    let a = state
        .services
        .fork_repo(
            &subject,
            &ns,
            &repo,
            slath_service::forks::ForkInput {
                namespace: n.namespace,
                name: n.name.unwrap_or_default(),
                visibility: v,
                default_branch_only: n.default_branch_only,
            },
        )
        .await?;
    let f = fork_json(&state, &subject, &a).await?;
    let loc = format!("/api/v1/repos/{}/fork", f.repository.full_name);
    Ok((StatusCode::ACCEPTED, [(header::LOCATION, loc)], Json(f)).into_response())
}

/// Whether a repository is a fork, of what, and whether copying finished.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/fork", tag = "repos", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path)),
    responses((status = 200, body = Fork), (status = 404, body = super::Problem)))]
pub async fn get_fork(
    State(state): State<AppState>,
    ApiSubject(subject): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Json<Fork>, AppError> {
    let a = access(&state, &subject, &ns, &repo, Action::RepoRead).await?;
    Ok(Json(fork_json(&state, &subject, &a).await?))
}

pub fn router() -> Router<AppState> {
    use axum::routing::get;
    Router::new()
        .route_as(
            "/api/v1/repos",
            Access::PublicRead,
            get(list_repos).post(create_repo),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}",
            Access::Resource,
            get(get_repo).patch(update_repo).delete(delete_repo),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/forks",
            Access::Resource,
            axum::routing::post(create_fork),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/fork",
            Access::Resource,
            get(get_fork),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/sync",
            Access::Resource,
            axum::routing::post(sync_fork),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/branches",
            Access::Resource,
            get(list_branches),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/tags",
            Access::Resource,
            get(list_tags),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/commits",
            Access::Resource,
            get(list_commits),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/commits/{oid}",
            Access::Resource,
            get(get_commit),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/commits/{oid}/diff",
            Access::Resource,
            get(get_commit_diff),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/commits/{oid}/patch",
            Access::Resource,
            get(get_commit_patch),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/tree/{ref}",
            Access::Resource,
            get(get_tree),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/blob/{ref}",
            Access::Resource,
            get(get_blob),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/collaborators",
            Access::Resource,
            get(list_collaborators),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/keys",
            Access::Resource,
            get(list_deploy_keys).post(add_deploy_key),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/keys/{id}",
            Access::Resource,
            axum::routing::delete(remove_deploy_key),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/protections",
            Access::Resource,
            get(list_protections).post(post_protection),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/path-classes",
            Access::Resource,
            get(get_path_classes),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/owners",
            Access::Resource,
            get(get_owners),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/owners/from-codeowners",
            Access::Resource,
            axum::routing::post(propose_owners),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/sensitive-paths",
            Access::Resource,
            get(get_sensitive_paths).put(put_sensitive_paths),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/protections/{id}",
            Access::Resource,
            axum::routing::delete(delete_protection),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/collaborators/{user}",
            Access::Resource,
            axum::routing::put(put_collaborator).delete(delete_collaborator),
        )
}
