// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The pages of releases: the list, one release with its files, and the
//! forms that prepare, publish, and withdraw one.

use askama::Template;
use axum::Router;
use axum::extract::multipart::{Field, Multipart};
use axum::extract::{DefaultBodyLimit, Form, FromRequest, Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use slath_core::authz::{Action, Subject};
use slath_core::ids::ReleaseId;
use slath_db::releases::Release;
use slath_git::browse::{self, RefKind};
use slath_markup::refs::RefContext;
use slath_service::attachments::percent_encode;
use slath_service::blobs::WriteError;
use slath_service::releases::{
    AssetInput, ReleaseChange, ReleaseInput, Released, Seen, Which, asset_path, release_path,
    too_large,
};
use slath_service::repos::RepoAccess;
use slath_service::{Conflict, FieldError, ServiceError};

use super::ci_artifacts::size as size_text;
use super::releases::send;
use super::repos::RepoHeader;
use super::settings::error_for;
use super::{MarkupHtml, PageCtx, Time, Who, render};
use crate::AppState;
use crate::attachments::unreadable;
use crate::auth::{MaybeSession, RequireSession};
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// Releases on one page of the list.
const PAGE: usize = 30;
/// Tags that the form suggests, the newest.
const TAGS: usize = 100;
/// Parts of one form with files that are read.
const MAX_PARTS: usize = 200;

/// Who did something, and when.
struct Done {
    by: Who,
    at: Time,
}

struct Row {
    id: String,
    title: String,
    tag: String,
    /// The tag as part of an address.
    tag_path: String,
    commit: String,
    href: String,
    icon: &'static str,
    badges: Vec<&'static str>,
    is_draft: bool,
    version: i32,
    files: usize,
    made: Done,
    published: Option<Done>,
    /// The number of the CI run that published it.
    run: Option<i32>,
    corrected: Option<Time>,
    withdrawn: Option<Done>,
    reason: Option<String>,
}

impl Row {
    fn new(a: &RepoAccess, release: &Release, files: usize) -> Self {
        let done = |at: Option<_>, by: &Option<String>| {
            at.map(|at| Done {
                by: Who::account(by.clone()),
                at: Time::from(at),
            })
        };
        let is_draft = release.state == "draft";
        let mut badges = Vec::new();
        if is_draft {
            badges.push("Draft");
        }
        if release.is_prerelease {
            badges.push("Prerelease");
        }
        if release.state == "withdrawn" {
            badges.push("Withdrawn");
        }
        let href = release_path(&a.repo, &release.tag);
        let tag_path = href.split_once("/releases/tag/");
        Self {
            id: release.id.to_string(),
            title: release.title.clone(),
            tag: release.tag.clone(),
            tag_path: tag_path.map(|(_, tag)| tag.to_owned()).unwrap_or_default(),
            commit: release.commit_oid.clone(),
            href,
            icon: if is_draft { "pencil" } else { "tag" },
            badges,
            is_draft,
            version: release.version,
            files,
            made: Done {
                // It may have been a CI job, or an account that's gone.
                by: release.author.clone().map_or(Who::Unknown, Who::Account),
                at: release.created_at.into(),
            },
            published: done(release.published_at, &release.published_by),
            run: release.published_run,
            corrected: release.corrected_at.map(Time::from),
            withdrawn: done(release.withdrawn_at, &release.withdrawn_by),
            reason: release.withdrawn_reason.clone(),
        }
    }
}

/// The address of what's done with a release.
fn of_id(a: &RepoAccess, id: ReleaseId) -> String {
    format!("/{}/{}/releases/{id}", a.repo.namespace, a.repo.name)
}

/// What the viewer may do. The service checks it again.
fn can(a: &RepoAccess, s: &Subject, action: Action) -> bool {
    matches!(s, Subject::User { .. }) && a.can(s, action)
}

#[derive(Template)]
#[template(path = "repo/releases.html")]
struct ListPage {
    ctx: PageCtx,
    header: RepoHeader,
    can_write: bool,
    drafts: Vec<Row>,
    releases: Vec<Row>,
    prev: String,
    next: String,
}

#[derive(Deserialize)]
struct ListQuery {
    #[serde(default)]
    page: usize,
}

/// `GET …/releases`.
async fn list(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path((ns, repo)): Path<(String, String)>,
    Query(q): Query<ListQuery>,
) -> Result<Response, AppError> {
    let (s, of) = (session.subject(), (ns.as_str(), repo.as_str()));
    let services = &state.services;
    let a = services
        .repo_access(&s, &ns, &repo, Action::RepoRead)
        .await?;
    let number = q.page.clamp(1, 10_000);
    let part = ((number - 1) * PAGE, PAGE + 1);
    let mut found = services.releases(&s, of, false, part).await?;
    let has_more = found.len() > PAGE;
    found.truncate(PAGE);
    let can_write = can(&a, &s, Action::ReleaseWrite);
    let drafts = if can_write && number == 1 {
        services.releases(&s, of, true, (0, PAGE)).await?
    } else {
        Vec::new()
    };
    let rows = |found: Vec<Released>| -> Vec<Row> {
        let found = found.iter();
        found
            .map(|r| Row::new(&a, &r.release, r.assets.len()))
            .collect()
    };
    let mut releases = rows(found);
    if let Some(newest) = services.newest_release(&a).await?
        && let Some(row) = releases.iter_mut().find(|row| row.tag == newest.tag)
    {
        row.badges.push("Latest");
    }
    let to = |n: usize| format!("/{}/{}/releases?page={n}", a.repo.namespace, a.repo.name);
    Ok(render(&ListPage {
        drafts: rows(drafts),
        releases,
        prev: if number > 1 {
            to(number - 1)
        } else {
            String::new()
        },
        next: if has_more {
            to(number + 1)
        } else {
            String::new()
        },
        can_write,
        header: RepoHeader::load(&state, &a, &s, "tags").await,
        ctx,
    }))
}

fn status_with(errors: &[FieldError]) -> StatusCode {
    if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    }
}

/// Where a tag leads, compared with its release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TagNow {
    Same,
    Elsewhere,
    Gone,
}

struct AssetRow {
    name: String,
    size: String,
    /// Nothing if the file isn't there anymore.
    href: Option<String>,
}

#[derive(Template)]
#[template(path = "repo/release.html")]
struct ReleasePage {
    ctx: PageCtx,
    header: RepoHeader,
    r: Row,
    tag_now: TagNow,
    /// Rendered; nothing if there are none.
    notes: Option<MarkupHtml>,
    assets: Vec<AssetRow>,
    /// The command that checks downloaded files.
    check: String,
    files_hint: String,
    can_edit: bool,
    can_publish: bool,
    errors: Vec<FieldError>,
}

impl ReleasePage {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }
}

/// What a shell runs to compare files with the digests of the release.
fn check_command(found: &Released) -> String {
    let lines = found.assets.iter();
    let lines: String = lines
        .map(|asset| format!("{}  {}\n", asset.sha256, asset.name))
        .collect();
    if lines.is_empty() {
        return lines;
    }
    format!("sha256sum --check --ignore-missing <<'END'\n{lines}END")
}

async fn show(
    (state, ctx, s): (&AppState, PageCtx, &Subject),
    of: (&str, &str),
    which: Which<'_>,
    errors: Vec<FieldError>,
) -> Result<Response, AppError> {
    let services = &state.services;
    let (a, found) = services.release(s, of, which).await?;
    let release = &found.release;
    let tag_now = match services.tag_target(&a, &release.tag).await? {
        None => TagNow::Gone,
        Some(tag) if tag.object.as_str() == release.tag_oid => TagNow::Same,
        Some(_) => TagNow::Elsewhere,
    };
    let (id, is_draft) = (release.id, release.state == "draft");
    let r = Row::new(&a, release, found.assets.len());
    let assets = found
        .assets
        .iter()
        .map(|asset| AssetRow {
            name: asset.name.clone(),
            size: size_text(asset.size),
            href: asset.is_kept.then(|| {
                if is_draft {
                    format!("{}/files/{}", of_id(&a, id), percent_encode(&asset.name))
                } else {
                    asset_path(&a.repo, &release.tag, &asset.name)
                }
            }),
        })
        .collect();
    let notes = if release.notes.trim().is_empty() {
        None
    } else {
        let at = RefContext {
            ns: a.repo.namespace.clone(),
            repo: a.repo.name.clone(),
        };
        let html = services.render_markdown(s, Some(&at), &release.notes);
        Some(MarkupHtml::from_markup(html.await?))
    };
    let action = match release.state.as_str() {
        "draft" => Some(Action::ReleaseWrite),
        "published" => Some(Action::ReleasePublish),
        _ => None,
    };
    let limits = &state.config.limits;
    let status = status_with(&errors);
    let page = ReleasePage {
        header: RepoHeader::load(state, &a, s, "tags").await,
        ctx,
        r,
        tag_now,
        notes,
        assets,
        check: check_command(&found),
        files_hint: format!(
            "Up to {} each.",
            size_text(i64::try_from(limits.release_asset_bytes.0).unwrap_or(i64::MAX))
        ),
        can_edit: action.is_some_and(|action| can(&a, s, action)),
        can_publish: is_draft && can(&a, s, Action::ReleasePublish),
        errors,
    };
    Ok((status, render(&page)).into_response())
}

/// `GET …/releases/tag/{tag}`: a tag can have slashes.
async fn of_tag(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path((ns, repo, tag)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let page = (&state, ctx, &subject);
    show(page, (&ns, &repo), Which::Tag(&tag), Vec::new()).await
}

/// `GET …/releases/latest`: the page of the newest release.
async fn latest(
    State(state): State<AppState>,
    session: MaybeSession,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Redirect, AppError> {
    let subject = session.subject();
    let found = state
        .services
        .release(&subject, (&ns, &repo), Which::Latest);
    let (a, found) = found.await?;
    Ok(Redirect::to(&release_path(&a.repo, &found.release.tag)))
}

/// `GET …/releases/latest/download/{name}`: a file of the newest release,
/// for guides and scripts that shouldn't name a version.
async fn latest_file(
    State(state): State<AppState>,
    session: MaybeSession,
    Path((ns, repo, name)): Path<(String, String, String)>,
) -> Result<Redirect, AppError> {
    let subject = session.subject();
    let found = state
        .services
        .release(&subject, (&ns, &repo), Which::Latest);
    let (a, found) = found.await?;
    if !found.assets.iter().any(|asset| asset.name == name) {
        return Err(AppError::not_found());
    }
    let path = asset_path(&a.repo, &found.release.tag, &name);
    Ok(Redirect::to(&path))
}

type OneRelease = Path<(String, String, String)>;

fn parsed(id: &str) -> Result<ReleaseId, AppError> {
    id.parse().map_err(|_| AppError::not_found())
}

/// `GET …/releases/{id}/files/{name}`: a file of a draft, for those who
/// can write.
async fn draft_file(
    State(state): State<AppState>,
    session: MaybeSession,
    Path((ns, repo, id, name)): Path<(String, String, String, String)>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let which = Which::Id(parsed(&id)?);
    let subject = session.subject();
    let services = &state.services;
    let found = services.asset_content(&subject, (&ns, &repo), which, &name);
    send(found.await?, &headers).await
}

/// The release that a form changes.
struct Existing {
    id: ReleaseId,
    tag: String,
    href: String,
}

#[derive(Template)]
#[template(path = "repo/release_edit.html")]
struct EditPage {
    ctx: PageCtx,
    header: RepoHeader,
    heading: &'static str,
    action: String,
    existing: Option<Existing>,
    /// Tags without a release, the newest first, for a new one.
    tags: Vec<String>,
    tag: String,
    title: String,
    notes: String,
    prerelease: bool,
    is_draft: bool,
    can_withdraw: bool,
    reason: String,
    errors: Vec<FieldError>,
}

impl EditPage {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }

    fn respond(&self) -> Response {
        (status_with(&self.errors), render(self)).into_response()
    }
}

/// What the forms send.
#[derive(Deserialize, Default)]
struct TextsForm {
    #[serde(default)]
    tag: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    prerelease: bool,
}

async fn new_page(
    (state, ctx, s): (&AppState, PageCtx, &Subject),
    (ns, repo): (&str, &str),
    texts: TextsForm,
    errors: Vec<FieldError>,
) -> Result<Response, AppError> {
    let services = &state.services;
    let a = services
        .repo_access(s, ns, repo, Action::ReleaseWrite)
        .await?;
    let dir = services.repo_path(a.repo.id);
    let found = browse::list_refs(&state.runner, &dir, RefKind::Tag, TAGS, "").await;
    let found = found.map_err(|e| AppError::internal(&e))?.into_iter();
    // The name of a release's tag is a text.
    let mut tags: Vec<String> = found
        .filter_map(|tag| String::from_utf8(tag.name).ok())
        .collect();
    let taken = services.release_states(s, &a, &tags).await?;
    tags.retain(|tag| !taken.contains_key(tag));
    let page = EditPage {
        header: RepoHeader::load(state, &a, s, "tags").await,
        ctx,
        heading: "New release",
        action: format!("/{}/{}/releases", a.repo.namespace, a.repo.name),
        existing: None,
        tags,
        tag: texts.tag,
        title: texts.title,
        notes: texts.notes,
        prerelease: texts.prerelease,
        is_draft: true,
        can_withdraw: false,
        reason: String::new(),
        errors,
    };
    Ok(page.respond())
}

#[derive(Deserialize)]
struct NewQuery {
    #[serde(default)]
    tag: String,
}

/// `GET …/releases/new`.
async fn new_form(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): Path<(String, String)>,
    Query(q): Query<NewQuery>,
) -> Result<Response, AppError> {
    let texts = TextsForm {
        tag: q.tag,
        ..TextsForm::default()
    };
    let page = (&state, ctx, &s.subject);
    new_page(page, (&ns, &repo), texts, Vec::new()).await
}

/// `POST …/releases`.
async fn create(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): Path<(String, String)>,
    Form(texts): Form<TextsForm>,
) -> Result<Response, AppError> {
    let of = (ns.as_str(), repo.as_str());
    let new = ReleaseInput {
        tag: texts.tag.trim().to_owned(),
        title: texts.title.clone(),
        notes: texts.notes.clone(),
        is_prerelease: texts.prerelease,
    };
    match state.services.create_release(&s.subject, of, &new).await {
        Ok(made) => to_release(&state, &s.subject, of, made.release.id).await,
        Err(ServiceError::Invalid(errors)) => {
            new_page((&state, ctx, &s.subject), of, texts, errors).await
        }
        Err(e) => Err(e.into()),
    }
}

/// To the page of a release.
async fn to_release(
    state: &AppState,
    s: &Subject,
    of: (&str, &str),
    id: ReleaseId,
) -> Result<Response, AppError> {
    let (a, found) = state.services.release(s, of, Which::Id(id)).await?;
    let path = release_path(&a.repo, &found.release.tag);
    Ok(Redirect::to(&path).into_response())
}

/// What somebody has entered that wasn't right.
#[derive(Default)]
struct Entered {
    texts: Option<TextsForm>,
    reason: String,
    errors: Vec<FieldError>,
}

async fn edit_page(
    (state, ctx, s): (&AppState, PageCtx, &Subject),
    of: (&str, &str),
    id: ReleaseId,
    entered: Entered,
) -> Result<Response, AppError> {
    let (a, found) = state.services.release(s, of, Which::Id(id)).await?;
    let release = found.release;
    let is_draft = release.state == "draft";
    let action = if is_draft {
        Action::ReleaseWrite
    } else {
        Action::ReleasePublish
    };
    if !can(&a, s, action) {
        return Err(AppError::forbidden());
    }
    if release.state == "withdrawn" {
        return Err(AppError::not_found());
    }
    let texts = entered.texts.unwrap_or(TextsForm {
        tag: String::new(),
        title: release.title,
        notes: release.notes,
        prerelease: release.is_prerelease,
    });
    let page = EditPage {
        header: RepoHeader::load(state, &a, s, "tags").await,
        ctx,
        heading: "Edit release",
        action: format!("{}/edit", of_id(&a, id)),
        existing: Some(Existing {
            id,
            href: release_path(&a.repo, &release.tag),
            tag: release.tag,
        }),
        tags: Vec::new(),
        tag: String::new(),
        title: texts.title,
        notes: texts.notes,
        prerelease: texts.prerelease,
        is_draft,
        can_withdraw: !is_draft && can(&a, s, Action::ReleaseWithdraw),
        reason: entered.reason,
        errors: entered.errors,
    };
    Ok(page.respond())
}

/// `GET …/releases/{id}/edit`.
async fn edit_form(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, id)): OneRelease,
) -> Result<Response, AppError> {
    let page = (&state, ctx, &s.subject);
    edit_page(page, (&ns, &repo), parsed(&id)?, Entered::default()).await
}

/// `POST …/releases/{id}/edit`.
async fn save(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, id)): OneRelease,
    Form(texts): Form<TextsForm>,
) -> Result<Response, AppError> {
    let (services, of, id) = (&state.services, (ns.as_str(), repo.as_str()), parsed(&id)?);
    let (_, old) = services.release(&s.subject, of, Which::Id(id)).await?;
    let title = match texts.title.trim() {
        "" => &old.release.tag,
        _ => &texts.title,
    };
    let change = ReleaseChange {
        title: Some(title.clone()),
        notes: Some(texts.notes.clone()),
        // Only the form of a draft asks.
        is_prerelease: (old.release.state == "draft").then_some(texts.prerelease),
    };
    match services.update_release(&s.subject, of, id, &change).await {
        Ok(_) => to_release(&state, &s.subject, of, id).await,
        Err(ServiceError::Invalid(errors)) => {
            let entered = Entered {
                texts: Some(texts),
                errors,
                ..Entered::default()
            };
            edit_page((&state, ctx, &s.subject), of, id, entered).await
        }
        Err(e) => Err(e.into()),
    }
}

/// `POST …/releases/{id}/delete`: a draft.
async fn delete(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, id)): OneRelease,
) -> Result<Redirect, AppError> {
    let services = &state.services;
    let done = services.delete_draft(&s.subject, (&ns, &repo), parsed(&id)?);
    done.await?;
    Ok(Redirect::to(&format!("/{ns}/{repo}/releases")))
}

#[derive(Deserialize)]
struct PublishForm {
    #[serde(default)]
    version: i32,
}

/// `POST …/releases/{id}/publish`: the draft that the page showed. If it
/// has changed since, the page shows it again.
async fn publish(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, id)): OneRelease,
    Form(f): Form<PublishForm>,
) -> Result<Response, AppError> {
    let (services, of, id) = (&state.services, (ns.as_str(), repo.as_str()), parsed(&id)?);
    let seen = Seen::Version(f.version);
    match services.publish_release(&s.subject, of, id, seen).await {
        Ok(_) => to_release(&state, &s.subject, of, id).await,
        Err(ServiceError::Conflict(Conflict { detail, .. })) => {
            let errors = vec![FieldError::new("files-title", "conflict", &detail)];
            show((&state, ctx, &s.subject), of, Which::Id(id), errors).await
        }
        Err(e) => Err(e.into()),
    }
}

#[derive(Deserialize)]
struct WithdrawForm {
    #[serde(default)]
    reason: String,
}

/// `POST …/releases/{id}/withdraw`.
async fn withdraw(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, id)): OneRelease,
    Form(f): Form<WithdrawForm>,
) -> Result<Response, AppError> {
    let (services, of, id) = (&state.services, (ns.as_str(), repo.as_str()), parsed(&id)?);
    match services
        .withdraw_release(&s.subject, of, id, &f.reason)
        .await
    {
        Ok(_) => to_release(&state, &s.subject, of, id).await,
        Err(ServiceError::Invalid(errors)) => {
            let entered = Entered {
                reason: f.reason,
                errors,
                ..Entered::default()
            };
            edit_page((&state, ctx, &s.subject), of, id, entered).await
        }
        Err(e) => Err(e.into()),
    }
}

/// What's wrong with a file, or any other error.
fn problem(e: ServiceError) -> Result<String, AppError> {
    match e {
        ServiceError::Invalid(mut errors) if !errors.is_empty() => {
            Ok(errors.swap_remove(0).message)
        }
        e => Err(e.into()),
    }
}

/// Adds one file of a form to the draft, or says what's wrong with it.
async fn add_file(
    state: &AppState,
    s: &Subject,
    (of, id): ((&str, &str), ReleaseId),
    (new, mut field): (&AssetInput, Field<'_>),
) -> Result<Option<String>, AppError> {
    let services = &state.services;
    let mut writer = match services.asset_writer(s, of, id, (new, None)).await {
        Ok(writer) => writer,
        Err(e) => return problem(e).map(Some),
    };
    while let Some(part) = field.chunk().await.map_err(|e| unreadable(&e))? {
        match writer.write(&part).await {
            Ok(()) => {}
            Err(WriteError::TooLarge) => {
                let most = state.config.limits.release_asset_bytes.0;
                return problem(too_large(most)).map(Some);
            }
            Err(WriteError::Io(e)) => return Err(AppError::internal(&e)),
        }
    }
    let content = writer.finish().await.map_err(|e| AppError::internal(&e))?;
    match services.add_asset(s, of, id, (new, content)).await {
        Ok(_) => Ok(None),
        Err(e) => problem(e).map(Some),
    }
}

/// Adds the files of a form, one after the other. If something is wrong
/// with one, those before it are there.
async fn add_files(
    state: &AppState,
    s: &Subject,
    (of, id): ((&str, &str), ReleaseId),
    mut form: Multipart,
) -> Result<Option<String>, AppError> {
    let mut any = false;
    for _ in 0..MAX_PARTS {
        let Some(field) = form.next_field().await.map_err(|e| unreadable(&e))? else {
            break;
        };
        let name = field.file_name().unwrap_or_default().to_owned();
        // Without a choice, browsers send a file without a name.
        if field.name() != Some("files") || name.is_empty() {
            continue;
        }
        any = true;
        let new = AssetInput { name, sha256: None };
        if let Some(why) = add_file(state, s, (of, id), (&new, field)).await? {
            return Ok(Some(format!("{}: {why}", new.name)));
        }
    }
    Ok((!any).then(|| "Choose a file.".to_owned()))
}

/// `POST …/releases/{id}/files`: adds files to a draft.
async fn upload(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, id)): OneRelease,
    req: Request,
) -> Result<Response, AppError> {
    let (of, id) = ((ns.as_str(), repo.as_str()), parsed(&id)?);
    // Whoever doesn't see the draft learns nothing about the form either.
    let services = &state.services;
    services.release(&s.subject, of, Which::Id(id)).await?;
    let form = Multipart::from_request(req, &state)
        .await
        .map_err(|_| AppError::bad_request("Send the files as multipart/form-data."))?;
    match add_files(&state, &s.subject, (of, id), form).await? {
        None => to_release(&state, &s.subject, of, id).await,
        Some(why) => {
            let errors = vec![FieldError::new("files", "invalid", &why)];
            show((&state, ctx, &s.subject), of, Which::Id(id), errors).await
        }
    }
}

#[derive(Deserialize)]
struct RemoveForm {
    #[serde(default)]
    name: String,
}

/// `POST …/releases/{id}/files/remove`: from a draft.
async fn remove_file(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, id)): OneRelease,
    Form(f): Form<RemoveForm>,
) -> Result<Response, AppError> {
    let (services, of, id) = (&state.services, (ns.as_str(), repo.as_str()), parsed(&id)?);
    match services.remove_asset(&s.subject, of, id, &f.name).await {
        // Somebody else may have been faster.
        Ok(()) | Err(ServiceError::NotFound) => to_release(&state, &s.subject, of, id).await,
        Err(e) => Err(e.into()),
    }
}

pub fn router() -> Router<AppState> {
    use axum::routing::{get, post};
    let is = Access::Resource;
    Router::new()
        .route_as("/{ns}/{repo}/releases", is, get(list).post(create))
        .route_as("/{ns}/{repo}/releases/new", is, get(new_form))
        .route_as("/{ns}/{repo}/releases/latest", is, get(latest))
        .route_as(
            "/{ns}/{repo}/releases/latest/download/{name}",
            is,
            get(latest_file),
        )
        .route_as("/{ns}/{repo}/releases/tag/{*rest}", is, get(of_tag))
        .route_as(
            "/{ns}/{repo}/releases/{id}/edit",
            is,
            get(edit_form).post(save),
        )
        .route_as("/{ns}/{repo}/releases/{id}/delete", is, post(delete))
        .route_as("/{ns}/{repo}/releases/{id}/publish", is, post(publish))
        .route_as("/{ns}/{repo}/releases/{id}/withdraw", is, post(withdraw))
        .route_as(
            "/{ns}/{repo}/releases/{id}/files",
            is,
            // The file store enforces `limits.release_asset_bytes`.
            post(upload).layer(DefaultBodyLimit::disable()),
        )
        .route_as(
            "/{ns}/{repo}/releases/{id}/files/remove",
            is,
            post(remove_file),
        )
        .route_as(
            "/{ns}/{repo}/releases/{id}/files/{name}",
            is,
            get(draft_file),
        )
}
