// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The pages of releases: the list, and one release with its files.

use askama::Template;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{Redirect, Response};
use serde::Deserialize;
use slath_core::authz::{Action, Subject};
use slath_core::ids::ReleaseId;
use slath_db::releases::Release;
use slath_markup::refs::RefContext;
use slath_service::attachments::percent_encode;
use slath_service::releases::{Released, Which, asset_path, release_path};
use slath_service::repos::RepoAccess;

use super::ci_artifacts::size as size_text;
use super::releases::send;
use super::repos::RepoHeader;
use super::{MarkupHtml, PageCtx, Time, Who, render};
use crate::AppState;
use crate::auth::MaybeSession;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// Releases on one page of the list.
const PAGE: usize = 30;
/// Who did something, and when.
struct Done {
    by: Who,
    at: Time,
}

struct Row {
    title: String,
    tag: String,
    /// The tag as part of an address.
    tag_path: String,
    commit: String,
    href: String,
    icon: &'static str,
    badges: Vec<&'static str>,
    is_draft: bool,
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
            title: release.title.clone(),
            tag: release.tag.clone(),
            tag_path: tag_path.map(|(_, tag)| tag.to_owned()).unwrap_or_default(),
            commit: release.commit_oid.clone(),
            href,
            icon: if is_draft { "pencil" } else { "tag" },
            badges,
            is_draft,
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
        header: RepoHeader::load(&state, &a, &s, "tags").await,
        ctx,
    }))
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
    let page = ReleasePage {
        header: RepoHeader::load(state, &a, s, "tags").await,
        ctx,
        r,
        tag_now,
        notes,
        assets,
        check: check_command(&found),
    };
    Ok(render(&page))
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
    show(page, (&ns, &repo), Which::Tag(&tag)).await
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

pub fn router() -> Router<AppState> {
    use axum::routing::get;
    let is = Access::Resource;
    Router::new()
        .route_as("/{ns}/{repo}/releases", is, get(list))
        .route_as("/{ns}/{repo}/releases/latest", is, get(latest))
        .route_as(
            "/{ns}/{repo}/releases/latest/download/{name}",
            is,
            get(latest_file),
        )
        .route_as("/{ns}/{repo}/releases/tag/{*rest}", is, get(of_tag))
        .route_as(
            "/{ns}/{repo}/releases/{id}/files/{name}",
            is,
            get(draft_file),
        )
}
