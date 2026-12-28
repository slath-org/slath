// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The code browser: repository home with README, trees, files, raw files,
//! history, commits with diffs, branches, and tags.
//!
//! Paths come from the raw URL and are percent-decoded to bytes, so
//! non-UTF-8 file names work. `/tree/<ref>/<path>` resolves the longest
//! existing branch, then tag, then a full commit ID.

use std::time::Duration;

use askama::Template;
use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use slath_core::authz::{Action, Subject, Visibility};
use slath_git::ObjectReader;
use slath_git::args::RepoPath;
use slath_git::browse::{self, PathObject, RefKind, RefPath};
use slath_git::object::{Blob, EntryKind, ObjectId, TreeEntry};
use slath_service::ServiceError;
use slath_service::git_identities::CommitIdent;
use slath_service::releases::release_path;
use slath_service::repos::RepoAccess;

use super::issues::enc;
use super::repos::{RepoHeader, clone_urls};
use super::{HxRequest, MarkupHtml, PageCtx, Time, render};
use crate::AppState;
use crate::auth::MaybeSession;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};
use slath_service::tree_last_changes::LastChanges;

/// Percent-encodes a path for URLs, keeping `/` and unreserved characters.
#[must_use]
pub fn pct(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &b in bytes {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub(super) fn lossy(b: &[u8]) -> String {
    slath_markup::reveal_hidden(&String::from_utf8_lossy(b)).into_owned()
}

pub(super) fn time(unix: i64) -> Time {
    time::OffsetDateTime::from_unix_timestamp(unix)
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH)
        .into()
}

/// `/{ns}/{repo}/{view}/{rest…}` from the raw request URI, with `rest`
/// percent-decoded to bytes. (axum's path parameters must be UTF-8; file
/// and ref names needn't be.)
#[derive(Debug, Clone)]
pub struct RawRepoPath(String, String, Vec<u8>);

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for RawRepoPath {
    type Rejection = AppError;
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _: &S,
    ) -> Result<Self, Self::Rejection> {
        let path = parts.uri.path();
        let mut segs = path.splitn(5, '/').skip(1);
        let dec = |s: &str| -> Vec<u8> { percent_encoding::percent_decode_str(s).collect() };
        let ns =
            String::from_utf8(dec(segs.next().unwrap_or(""))).map_err(|_| AppError::not_found())?;
        let repo =
            String::from_utf8(dec(segs.next().unwrap_or(""))).map_err(|_| AppError::not_found())?;
        let _view = segs.next();
        let rest = dec(segs.next().unwrap_or(""));
        Ok(Self(ns, repo, rest))
    }
}

pub(super) fn params(raw: &RawRepoPath) -> (String, String, Vec<u8>) {
    (raw.0.clone(), raw.1.clone(), raw.2.clone())
}

pub(super) async fn access(
    state: &AppState,
    subject: &Subject,
    ns: &str,
    repo: &str,
) -> Result<RepoAccess, AppError> {
    Ok(state
        .services
        .repo_access(subject, ns, repo, Action::RepoRead)
        .await?)
}

fn git_err(e: &slath_git::GitError) -> AppError {
    match e {
        slath_git::GitError::NotFound | slath_git::GitError::InvalidArgument(_) => {
            AppError::not_found()
        }
        e => AppError::internal(e),
    }
}

pub(super) async fn resolve(
    state: &AppState,
    a: &RepoAccess,
    rest: &[u8],
) -> Result<RefPath, AppError> {
    browse::resolve_ref_path(&state.runner, &state.services.repo_path(a.repo.id), rest)
        .await
        .map_err(|e| git_err(&e))?
        .ok_or_else(AppError::not_found)
}

/// A link target inside the repository: `/{ns}/{repo}/{kind}/{ref}/{path}`.
pub(super) fn link(a: &RepoAccess, kind: &str, r: &RefPath, path: &[u8]) -> String {
    let mut s = format!(
        "/{}/{}/{kind}/{}",
        a.repo.namespace,
        a.repo.name,
        pct(&r.name)
    );
    if !path.is_empty() {
        s.push('/');
        s.push_str(&pct(path));
    }
    s
}

/// One step of the breadcrumb trail.
pub(super) struct Crumb {
    pub(super) name: String,
    pub(super) href: String,
}

pub(super) fn crumbs(a: &RepoAccess, r: &RefPath) -> Vec<Crumb> {
    let mut out = vec![Crumb {
        name: a.repo.name.clone(),
        href: link(a, "tree", r, b""),
    }];
    let mut acc: Vec<u8> = Vec::new();
    for part in r
        .path
        .as_bytes()
        .split(|&b| b == b'/')
        .filter(|p| !p.is_empty())
    {
        if !acc.is_empty() {
            acc.push(b'/');
        }
        acc.extend_from_slice(part);
        out.push(Crumb {
            name: lossy(part),
            href: link(a, "tree", r, &acc),
        });
    }
    out
}

struct EntryView {
    name: String,
    href: String,
    kind: &'static str,
    icon: &'static str,
    /// The commit that last changed it, when known.
    last: Option<LastView>,
}

/// The commit that last changed an entry.
#[derive(Clone)]
struct LastView {
    subject: String,
    href: String,
    when: Time,
}

/// Times a computing table reloads itself before it leaves it to a
/// Reload link.
const LAST_CHANGE_POLLS: u32 = 30;

/// Entries a tree view lists at first, and adds per "Load more"; folders
/// with at most half as many again are listed whole.
const TREE_PAGE: usize = 100;

/// The entries a tree view lists: all of a short folder, else the first
/// `show` (at least one page).
fn tree_shown(total: usize, show: Option<usize>) -> usize {
    if total <= TREE_PAGE + TREE_PAGE / 2 {
        total
    } else {
        show.unwrap_or(TREE_PAGE).clamp(TREE_PAGE, total)
    }
}

fn entry_views(a: &RepoAccess, r: &RefPath, entries: &[TreeEntry]) -> Vec<EntryView> {
    entries
        .iter()
        .map(|e| {
            let mut path = r.path.as_bytes().to_vec();
            if !path.is_empty() {
                path.push(b'/');
            }
            path.extend_from_slice(&e.name);
            let (kind, icon, view) = match e.kind() {
                EntryKind::Tree => ("Directory", "folder", "tree"),
                EntryKind::Symlink => ("Symbolic link", "link", "blob"),
                EntryKind::Submodule => ("Submodule", "git-commit-horizontal", "blob"),
                EntryKind::Executable => ("Executable file", "file-code", "blob"),
                EntryKind::File => ("File", "file", "blob"),
            };
            EntryView {
                name: lossy(&e.name),
                href: link(a, view, r, &path),
                kind,
                icon,
                last: None,
            }
        })
        .collect()
}

/// The ref being browsed, for the header line.
pub(super) struct RefView {
    pub(super) kind: &'static str,
    pub(super) name: String,
    pub(super) commit: String,
    /// The branch picker: each branch with the same view on it.
    pub(super) branches: Vec<BranchLink>,
    /// The clone URLs (HTTPS, SSH), on the front page only.
    pub(super) clone: Option<(String, String)>,
}

pub(super) struct BranchLink {
    pub(super) name: String,
    pub(super) href: String,
    pub(super) current: bool,
}

/// The ref line's model: the ref, and the branches to switch to, linked to
/// `view` (`tree`, `blob`, `blame`, or `commits`) of the same path.
pub(super) async fn ref_view(state: &AppState, a: &RepoAccess, r: &RefPath, view: &str) -> RefView {
    let names = browse::list_refs(
        &state.runner,
        &state.services.repo_path(a.repo.id),
        RefKind::Branch,
        500,
        &a.repo.change_source_prefix,
    )
    .await
    .unwrap_or_else(|e| {
        tracing::warn!(error = %e, "listing branches for the picker failed");
        Vec::new()
    });
    let branches = names
        .into_iter()
        .map(|b| {
            let other = RefPath {
                kind: RefKind::Branch,
                name: b.name.clone(),
                ..r.clone()
            };
            BranchLink {
                current: r.kind == RefKind::Branch && b.name == r.name,
                href: link(a, view, &other, r.path.as_bytes()),
                name: lossy(&b.name),
            }
        })
        .collect();
    RefView {
        kind: match r.kind {
            RefKind::Branch => "Branch",
            RefKind::Tag => "Tag",
            RefKind::Commit => "Commit",
        },
        name: lossy(&r.name),
        commit: r.commit.as_str().to_owned(),
        branches,
        clone: None,
    }
}

#[derive(Template)]
#[template(path = "repo/tree.html")]
struct TreePage {
    ctx: PageCtx,
    header: RepoHeader,
    title: String,
    reference: RefView,
    crumbs: Vec<Crumb>,
    files: FileView,
    readme: Option<Readme>,
    commits_href: String,
    find_href: String,
}

/// A tree view's table of entries, also served alone while its last
/// changes are computed.
struct FileView {
    entries: Vec<EntryView>,
    /// While not every entry is listed: "100 of 1,200 entries", the
    /// button's label, and its link.
    more: Option<(String, String, String)>,
    /// While the last changes are computed: the table's own URL for the
    /// next reload (`None` once the reloads are used up) and the page's.
    computing: Option<(Option<String>, String)>,
}

/// The table alone, for a computing table's reload.
#[derive(Template)]
#[template(path = "repo/tree_files.html")]
struct FileTable<'a> {
    ctx: &'a PageCtx,
    files: &'a FileView,
}

#[derive(Deserialize, Default)]
pub(crate) struct TreeQuery {
    /// How often a computing table has reloaded itself.
    #[serde(default)]
    poll: u32,
    /// How many entries to list (Load more).
    show: Option<usize>,
}

/// A README rendered below the tree.
pub(crate) struct Readme {
    pub name: String,
    /// Sanitized HTML (Markdown) or `None` for plain text.
    pub html: Option<MarkupHtml>,
    pub text: String,
}

const README_NAMES: [&[u8]; 5] = [
    b"README.md",
    b"README.rst",
    b"README",
    b"README.txt",
    b"readme.md",
];

/// A document format the code browser renders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DocKind {
    Markdown,
    Rst,
}

/// The format of a file by its name's extension (ASCII case-insensitive).
pub(super) fn doc_kind(name: &str) -> Option<DocKind> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    match ext.as_str() {
        "md" | "markdown" => Some(DocKind::Markdown),
        "rst" | "rest" => Some(DocKind::Rst),
        _ => None,
    }
}

/// A document rendered as sanitized HTML, its Mermaid diagrams drawn,
/// within two seconds plus the time its diagrams may take, waiting for its
/// turn included; `None` past them.
async fn render_document(
    state: &AppState,
    kind: DocKind,
    text: String,
    base: Option<slath_markup::RelativeBase>,
) -> Option<MarkupHtml> {
    let limits = &state.config.limits;
    let diagrams = slath_markup::DiagramOptions {
        max_source_bytes: limits.diagram_max_source_bytes.as_usize(),
        per_document: limits.diagrams_per_document,
        timeout: limits.diagram_render_timeout.0,
        icons_url: state.assets.url("icons.svg").into(),
    };
    let budget = Duration::from_secs(2).saturating_add(diagrams.timeout);
    let opts = slath_markup::MarkdownOptions {
        diagrams: Some(diagrams),
        ..state.services.markdown_options()
    };
    let rendered = tokio::time::timeout(
        budget,
        state.services.render_document(move || match kind {
            DocKind::Markdown => slath_markup::render_markdown_at(&text, opts, base.as_ref()),
            DocKind::Rst => slath_markup::rst::render_rst_at(&text, opts, base.as_ref()),
        }),
    )
    .await;
    match rendered {
        Ok(Ok(h)) => Some(MarkupHtml::from_markup(h)),
        _ => None,
    }
}

/// The README of a directory, with relative links resolving against it.
async fn readme(
    state: &AppState,
    reader: &mut ObjectReader,
    entries: &[TreeEntry],
    base: slath_markup::RelativeBase,
) -> Option<Readme> {
    let e = README_NAMES.iter().find_map(|n| {
        entries.iter().find(|e| {
            e.name.as_slice() == *n && matches!(e.kind(), EntryKind::File | EntryKind::Executable)
        })
    })?;
    let limit = state.config.limits.render_max_file_bytes.as_usize();
    let Ok(Blob::Data(data)) = reader.read_blob(&e.oid, limit).await else {
        return None;
    };
    render_readme(state, lossy(&e.name), &data, Some(base)).await
}

/// Where relative links of a document in `dir` of `r` point.
pub(crate) fn relative_base(a: &RepoAccess, r: &RefPath, dir: &[u8]) -> slath_markup::RelativeBase {
    slath_markup::RelativeBase {
        tree: link(a, "tree", r, b""),
        raw: link(a, "raw", r, b""),
        dir: lossy(dir),
    }
}

/// A README's bytes rendered: Markdown or reStructuredText when its name
/// says so, otherwise plain text; `None` for binary content.
pub(crate) async fn render_readme(
    state: &AppState,
    name: String,
    data: &[u8],
    base: Option<slath_markup::RelativeBase>,
) -> Option<Readme> {
    if slath_markup::is_binary(data) {
        return None;
    }
    let text = String::from_utf8_lossy(data).into_owned();
    let html = match doc_kind(&name) {
        Some(kind) => render_document(state, kind, text.clone(), base).await,
        None => None,
    };
    Some(Readme { name, html, text })
}

/// A path that a branch, tag, or commit doesn't have.
#[derive(Template)]
#[template(path = "repo/path_missing.html")]
struct PathMissingPage {
    ctx: PageCtx,
    header: RepoHeader,
    title: String,
    reference: RefView,
    path: String,
    /// The nearest folder above that exists, empty for the top.
    folder: String,
    folder_href: String,
    /// The path's commits: they show whether it was there once.
    commits_href: String,
}

/// Folders of a missing path that are looked up, from the top.
const FOLDERS_LOOKED_UP: usize = 32;

/// The page for a path that isn't there, as after a switch to a branch
/// without the file: it stays in the repository, with the branch menu, whose
/// links lead to `view` of the path with `query`.
pub(super) async fn path_missing(
    state: &AppState,
    ctx: PageCtx,
    subject: &Subject,
    a: &RepoAccess,
    r: &RefPath,
    (view, query): (&str, &str),
) -> Result<Response, AppError> {
    let mut reader = ObjectReader::open(&state.runner, &state.services.repo_path(a.repo.id))
        .await
        .map_err(|e| AppError::internal(&e))?;
    // Something else is missing if the path is there.
    let there = browse::lookup_path(&mut reader, &r.commit, &r.path).await;
    if there.map_err(|e| git_err(&e))?.is_some() {
        return Err(AppError::not_found());
    }
    let path = r.path.as_bytes();
    let ends = path.iter().enumerate().filter(|(_, b)| **b == b'/');
    let mut folder = &path[..0];
    for (end, _) in ends.take(FOLDERS_LOOKED_UP) {
        let Ok(above) = RepoPath::parse(&path[..end]) else {
            break;
        };
        let found = browse::lookup_path(&mut reader, &r.commit, &above).await;
        if !matches!(found.map_err(|e| git_err(&e))?, Some(PathObject::Tree(_))) {
            break;
        }
        folder = &path[..end];
    }
    let mut reference = ref_view(state, a, r, view).await;
    for branch in &mut reference.branches {
        branch.href.push_str(query);
    }
    let mut page = render(&PathMissingPage {
        header: RepoHeader::load(state, a, subject, "code").await,
        title: format!("{} · {}/{}", lossy(path), a.repo.namespace, a.repo.name),
        reference,
        path: lossy(path),
        folder: lossy(folder),
        folder_href: link(a, "tree", r, folder),
        commits_href: link(a, "commits", r, path),
        ctx,
    });
    *page.status_mut() = StatusCode::NOT_FOUND;
    Ok(page)
}

async fn tree_page(
    state: &AppState,
    ctx: PageCtx,
    subject: &Subject,
    a: &RepoAccess,
    r: RefPath,
    (home, hx, poll, show): (bool, HxRequest, u32, Option<usize>),
) -> Result<Response, AppError> {
    let mut reader = ObjectReader::open(&state.runner, &state.services.repo_path(a.repo.id))
        .await
        .map_err(|e| AppError::internal(&e))?;
    let entries = match browse::lookup_path(&mut reader, &r.commit, &r.path)
        .await
        .map_err(|e| git_err(&e))?
    {
        Some(PathObject::Tree(entries)) => entries,
        Some(PathObject::Blob { .. }) => {
            return Ok(Redirect::to(&link(a, "blob", &r, r.path.as_bytes())).into_response());
        }
        None => return path_missing(state, ctx, subject, a, &r, ("tree", "")).await,
    };
    // A long folder lists a page of entries and loads more on request.
    let shown = tree_shown(entries.len(), show);
    let here = link(a, "tree", &r, r.path.as_bytes());
    let mut views = entry_views(a, &r, &entries[..shown]);
    let computing = match state
        .services
        .tree_last_changes(a, &r.commit, &r.path)
        .await?
    {
        LastChanges::Ready(list) => {
            // Many entries share a commit: its link and time once each.
            let mut commits: std::collections::HashMap<&str, LastView> =
                std::collections::HashMap::new();
            for c in &list {
                commits
                    .entry(c.commit.as_str())
                    .or_insert_with(|| LastView {
                        subject: c.subject.clone(),
                        href: format!("/{}/{}/commit/{}", a.repo.namespace, a.repo.name, c.commit),
                        when: time(c.time),
                    });
            }
            let by_name: std::collections::HashMap<String, &str> = list
                .iter()
                .map(|c| (lossy(&c.name), c.commit.as_str()))
                .collect();
            for e in &mut views {
                e.last = by_name.get(&e.name).and_then(|c| commits.get(c)).cloned();
            }
            None
        }
        LastChanges::Computing => {
            let next = (poll < LAST_CHANGE_POLLS).then(|| {
                if shown > TREE_PAGE && shown < entries.len() {
                    format!("{here}?show={shown}&poll={}", poll + 1)
                } else {
                    format!("{here}?poll={}", poll + 1)
                }
            });
            Some((next, here.clone()))
        }
    };
    let files = FileView {
        entries: views,
        more: (shown < entries.len()).then(|| {
            let total = u32::try_from(entries.len()).unwrap_or(u32::MAX);
            let next = TREE_PAGE.min(entries.len() - shown);
            (
                format!(
                    "{} of {} entries",
                    super::bots::grouped(u32::try_from(shown).unwrap_or(u32::MAX)),
                    super::bots::grouped(total)
                ),
                format!("Load {next} more"),
                format!("{here}?show={}", shown + next),
            )
        }),
        computing,
    };
    if hx.partial && (poll > 0 || show.is_some()) {
        let table = FileTable {
            ctx: &ctx,
            files: &files,
        };
        return Ok(super::render_hx(hx, &table, &table));
    }
    // Every directory's README, not only the root's.
    let base = relative_base(a, &r, r.path.as_bytes());
    let readme = readme(state, &mut reader, &entries, base).await;
    let title = if r.path.is_root() {
        format!("{}/{}", a.repo.namespace, a.repo.name)
    } else {
        format!(
            "{} · {}/{}",
            lossy(r.path.as_bytes()),
            a.repo.namespace,
            a.repo.name
        )
    };
    let header = if home {
        RepoHeader::load(state, a, subject, "code")
            .await
            .with_import(state, a, subject)
            .await
            .with_recent_pushes(state, a, subject)
            .await
            .with_fork_compare(state, a, subject)
            .await
            .with_release(state, a)
            .await
    } else {
        RepoHeader::load(state, a, subject, "code").await
    };
    Ok(render(&TreePage {
        header,
        title,
        reference: RefView {
            clone: home.then(|| clone_urls(state, &a.repo.namespace, &a.repo.name)),
            ..ref_view(state, a, &r, "tree").await
        },
        crumbs: crumbs(a, &r),
        files,
        readme,
        commits_href: link(a, "commits", &r, r.path.as_bytes()),
        find_href: link(a, "find", &r, r.path.as_bytes()),
        ctx,
    }))
}

/// The repository home of a repository with content: the default branch's
/// root tree and README.
pub async fn repo_home_with_content(
    state: AppState,
    ctx: PageCtx,
    subject: Subject,
    a: RepoAccess,
) -> Result<Response, AppError> {
    let git_dir = state.services.repo_path(a.repo.id);
    let mut r = browse::resolve_ref_path(&state.runner, &git_dir, a.repo.default_branch.as_bytes())
        .await
        .map_err(|e| git_err(&e))?;
    if r.is_none() {
        // The default branch doesn't exist (yet): show the newest branch.
        if let Some(b) = browse::list_refs(&state.runner, &git_dir, RefKind::Branch, 1, "")
            .await
            .map_err(|e| git_err(&e))?
            .first()
        {
            r = browse::resolve_ref_path(&state.runner, &git_dir, &b.name)
                .await
                .map_err(|e| git_err(&e))?;
        }
    }
    let Some(r) = r else {
        return Err(AppError::not_found());
    };
    tree_page(
        &state,
        ctx,
        &subject,
        &a,
        r,
        (true, HxRequest::default(), 0, None),
    )
    .await
}

async fn tree(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    hx: HxRequest,
    Query(q): Query<TreeQuery>,
    raw: RawRepoPath,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let (ns, repo, rest) = params(&raw);
    let a = access(&state, &subject, &ns, &repo).await?;
    let r = resolve(&state, &a, &rest).await?;
    tree_page(&state, ctx, &subject, &a, r, (false, hx, q.poll, q.show)).await
}

/// What a line takes up in a page besides its code.
const LINE_HTML: usize = 130;
/// What a commit takes up in the blame view besides its subject and author.
const BLAME_HTML: usize = 1000;

/// The room left in a page of limited size.
#[derive(Clone, Copy)]
struct Room(usize);

impl Room {
    fn new(state: &AppState) -> Self {
        Self(state.config.limits.source_max_html_bytes.as_usize())
    }

    /// Takes `n` bytes, unless there's less room.
    fn take(&mut self, n: usize) -> bool {
        let left = self.0.checked_sub(n);
        self.0 = left.unwrap_or(0);
        left.is_some()
    }
}

/// The most HTML that's made while other requests may have to wait.
const HTML_AT_ONCE: usize = 256 * 1024;

/// Makes the page of a file. For a large file this takes a while, so it
/// takes its turn beside the threads that serve requests.
async fn file_page(
    state: &AppState,
    html: usize,
    page: impl FnOnce() -> Response + Send + 'static,
) -> Result<Response, AppError> {
    if html <= HTML_AT_ONCE {
        return Ok(page());
    }
    Ok(state.services.render_document(page).await?)
}

/// About how much HTML the lines of a file make.
fn lines_html(text: &str) -> usize {
    text.len() + LINE_HTML * text.bytes().filter(|b| *b == b'\n').count()
}

/// A file's lines highlighted, if that's quick.
async fn highlighted(path: String, text: &str) -> Option<slath_markup::Highlighted> {
    let text = text.to_owned();
    let work = tokio::task::spawn_blocking(move || slath_markup::highlight(&path, &text));
    let lines = tokio::time::timeout(Duration::from_secs(2), work).await;
    lines.ok()?.ok()
}

/// The highlighted lines if there's room for all of them, otherwise the
/// lines as they are.
fn fitting(
    lines: Option<slath_markup::Highlighted>,
    text: &str,
    mut room: Room,
) -> slath_markup::Highlighted {
    lines
        .filter(|h| h.lines.iter().all(|l| room.take(LINE_HTML + l.len())))
        .unwrap_or_else(|| slath_markup::highlight("", text))
}

fn cut_notice(shown: usize, of: usize) -> String {
    format!("This file has too many lines to display; showing the first {shown} of {of}.")
}

/// One line of a file view.
struct CodeLine {
    no: usize,
    html: MarkupHtml,
}

#[derive(Template)]
#[template(path = "repo/blob.html")]
struct BlobPage {
    ctx: PageCtx,
    header: RepoHeader,
    title: String,
    reference: RefView,
    crumbs: Vec<Crumb>,
    raw_href: String,
    commits_href: String,
    permalink: String,
    /// Why the content isn't shown, or not all of it.
    notice: Option<String>,
    /// Symlink target or submodule commit.
    special: Option<String>,
    /// The lines shown, of `line_count`.
    lines: Vec<CodeLine>,
    line_count: usize,
    language: String,
    size: u64,
    /// For a document: the links to its rendered view and its source, and
    /// whether the rendered one is shown.
    views: Option<(String, String, bool)>,
    /// The rendered document, when it's shown.
    rendered: Option<MarkupHtml>,
}

#[derive(Deserialize, Default)]
struct BlobQuery {
    /// `source` shows a document's source.
    #[serde(default)]
    view: String,
}

impl BlobPage {
    /// The document's source view, for line links in its rendered view.
    fn source_href(&self) -> &str {
        self.views.as_ref().map_or("", |v| v.1.as_str())
    }

    fn blame_href(&self) -> String {
        self.raw_href.replacen("/raw/", "/blame/", 1)
    }

    /// Puts in as many of the file's lines as there's room for.
    fn show(&mut self, h: slath_markup::Highlighted, mut room: Room) {
        self.language = h.language;
        self.line_count = h.lines.len();
        self.lines = h
            .lines
            .into_iter()
            .take_while(|l| room.take(LINE_HTML + l.len()))
            .enumerate()
            .map(|(i, html)| CodeLine {
                no: i + 1,
                html: MarkupHtml::from_markup(html),
            })
            .collect();
        if self.lines.len() < self.line_count {
            let cut = cut_notice(self.lines.len(), self.line_count);
            self.notice = Some(match self.notice.take() {
                Some(n) => format!("{n} {cut}"),
                None => cut,
            });
        }
    }
}

async fn blob(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Query(q): Query<BlobQuery>,
    raw: RawRepoPath,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let (ns, repo, rest) = params(&raw);
    let a = access(&state, &subject, &ns, &repo).await?;
    let r = resolve(&state, &a, &rest).await?;
    let mut reader = ObjectReader::open(&state.runner, &state.services.repo_path(a.repo.id))
        .await
        .map_err(|e| AppError::internal(&e))?;
    let entry = match browse::lookup_path(&mut reader, &r.commit, &r.path)
        .await
        .map_err(|e| git_err(&e))?
    {
        Some(PathObject::Blob { entry }) => entry,
        Some(PathObject::Tree(_)) => {
            return Ok(Redirect::to(&link(&a, "tree", &r, r.path.as_bytes())).into_response());
        }
        None => {
            return path_missing(&state, ctx, &subject, &a, &r, ("blob", "")).await;
        }
    };
    let limit = state.config.limits.render_max_file_bytes.as_usize();
    let path_str = String::from_utf8_lossy(r.path.as_bytes()).into_owned();
    let here = link(&a, "blob", &r, r.path.as_bytes());
    let kind = doc_kind(&lossy(&entry.name));
    let want_rendered = kind.is_some() && q.view != "source";
    let mut page = BlobPage {
        header: RepoHeader::load(&state, &a, &subject, "code").await,
        title: format!(
            "{} · {}/{}",
            lossy(r.path.as_bytes()),
            a.repo.namespace,
            a.repo.name
        ),
        reference: ref_view(&state, &a, &r, "blob").await,
        crumbs: crumbs(&a, &r),
        raw_href: link(&a, "raw", &r, r.path.as_bytes()),
        commits_href: link(&a, "commits", &r, r.path.as_bytes()),
        permalink: format!(
            "/{}/{}/blob/{}/{}",
            a.repo.namespace,
            a.repo.name,
            r.commit.as_str(),
            pct(r.path.as_bytes())
        ),
        notice: None,
        special: None,
        lines: Vec::new(),
        line_count: 0,
        language: String::new(),
        size: 0,
        views: kind.map(|_| (here.clone(), format!("{here}?view=source"), want_rendered)),
        rendered: None,
        ctx,
    };
    match entry.kind() {
        EntryKind::Symlink => {
            if let Ok(Blob::Data(target)) = reader.read_blob(&entry.oid, 4096).await {
                page.special = Some(format!("Symbolic link to {}", lossy(&target)));
            }
        }
        EntryKind::Submodule => {
            page.special = Some(format!("Submodule at commit {}", entry.oid.as_str()));
        }
        EntryKind::Tree => return Err(AppError::not_found()),
        EntryKind::File | EntryKind::Executable => match reader
            .read_blob(&entry.oid, limit)
            .await
            .map_err(|e| git_err(&e))?
        {
            Blob::TooLarge { size } => {
                page.size = size;
                page.notice = Some(format!("This file is too large to display ({size} bytes)."));
            }
            Blob::Data(data) => {
                page.size = data.len() as u64;
                if slath_markup::is_binary(&data) {
                    page.notice = Some("This is a binary file.".to_owned());
                } else {
                    let text = String::from_utf8_lossy(&data).into_owned();
                    if let Some(kind) = kind.filter(|_| want_rendered) {
                        let dir = r.path.as_bytes();
                        let dir = &dir[..dir.iter().rposition(|b| *b == b'/').unwrap_or(0)];
                        let base = relative_base(&a, &r, dir);
                        match render_document(&state, kind, text.clone(), Some(base)).await {
                            Some(html) => {
                                page.rendered = Some(html);
                                return Ok(render(&page));
                            }
                            None => {
                                page.notice = Some(
                                    "This document is too large to render; showing its source."
                                        .to_owned(),
                                );
                                if let Some(v) = &mut page.views {
                                    v.2 = false;
                                }
                            }
                        }
                    }
                    let h = highlighted(path_str, &text).await;
                    let room = Room::new(&state);
                    let html = lines_html(&text);
                    return file_page(&state, html, move || {
                        page.show(fitting(h, &text, room), room);
                        render(&page)
                    })
                    .await;
                }
            }
        },
    }
    Ok(render(&page))
}

/// One line of the blame view; `hunk` is set on the first line of each run
/// of lines from the same commit.
struct BlameRow {
    no: usize,
    html: MarkupHtml,
    hunk: Option<BlameHunk>,
}

struct BlameHunk {
    href: String,
    oid: String,
    summary: String,
    author: String,
    /// The account whose confirmed address the commit uses, or empty.
    author_account: String,
    when: Time,
    /// Lines in the run (for `rowspan`).
    span: usize,
}

#[derive(Template)]
#[template(path = "repo/blame.html")]
struct BlamePage {
    ctx: PageCtx,
    header: RepoHeader,
    title: String,
    reference: RefView,
    crumbs: Vec<Crumb>,
    blob_href: String,
    commits_href: String,
    /// Why there's no blame, or not all of it.
    notice: Option<String>,
    /// The lines shown, of `line_count`.
    rows: Vec<BlameRow>,
    line_count: usize,
}

impl BlamePage {
    /// Puts in as many of the file's lines as there's room for, each run of
    /// lines with its commit.
    fn show(
        &mut self,
        htmls: Vec<String>,
        blame: &browse::Blame,
        accounts: &std::collections::HashMap<String, String>,
        commits_at: &str,
        mut room: Room,
    ) {
        let mut htmls = htmls.into_iter().peekable();
        let n = blame.lines.len();
        let mut i = 0;
        while i < n {
            let commit = blame.lines[i].commit.clone();
            let info = blame.commits.get(&commit).cloned().unwrap_or_default();
            // The subject is written twice when it's cut short, both escaped.
            if !room.take(BLAME_HTML + 4 * (info.summary.len() + info.author_name.len())) {
                break;
            }
            let mut lines = Vec::new();
            for l in &blame.lines[i..] {
                let len = htmls.peek().map_or(0, String::len);
                if l.commit != commit || !room.take(LINE_HTML + len) {
                    break;
                }
                lines.push(htmls.next().unwrap_or_default());
            }
            let span = lines.len();
            if span == 0 {
                break;
            }
            let author_account = accounts.get(commit.as_str()).cloned().unwrap_or_default();
            for (j, html) in lines.into_iter().enumerate() {
                self.rows.push(BlameRow {
                    no: i + j + 1,
                    html: MarkupHtml::from_markup(html),
                    hunk: (j == 0).then(|| BlameHunk {
                        href: format!("{commits_at}{}", commit.as_str()),
                        oid: commit.as_str().to_owned(),
                        summary: info.summary.clone(),
                        author: info.author_name.clone(),
                        author_account: author_account.clone(),
                        when: time::OffsetDateTime::from_unix_timestamp(info.author_time)
                            .unwrap_or(time::OffsetDateTime::UNIX_EPOCH)
                            .into(),
                        span,
                    }),
                });
            }
            i += span;
        }
        if self.rows.len() < n {
            self.notice = Some(cut_notice(self.rows.len(), n));
        }
        self.line_count = n;
    }
}

/// `GET /{ns}/{repo}/blame/{ref}/{path}`: who last changed each line. Git
/// runs with the read timeout; a file that takes longer gets a notice.
async fn blame(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    raw: RawRepoPath,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let (ns, repo, rest) = params(&raw);
    let a = access(&state, &subject, &ns, &repo).await?;
    let r = resolve(&state, &a, &rest).await?;
    let git_dir = state.services.repo_path(a.repo.id);
    let mut reader = ObjectReader::open(&state.runner, &git_dir)
        .await
        .map_err(|e| AppError::internal(&e))?;
    let entry = match browse::lookup_path(&mut reader, &r.commit, &r.path)
        .await
        .map_err(|e| git_err(&e))?
    {
        Some(PathObject::Blob { entry })
            if matches!(entry.kind(), EntryKind::File | EntryKind::Executable) =>
        {
            entry
        }
        Some(PathObject::Tree(_)) => {
            return Ok(Redirect::to(&link(&a, "tree", &r, r.path.as_bytes())).into_response());
        }
        None => {
            return path_missing(&state, ctx, &subject, &a, &r, ("blame", "")).await;
        }
        _ => return Err(AppError::not_found()),
    };
    let mut page = BlamePage {
        header: RepoHeader::load(&state, &a, &subject, "code").await,
        title: format!(
            "Blame · {} · {}/{}",
            lossy(r.path.as_bytes()),
            a.repo.namespace,
            a.repo.name
        ),
        reference: ref_view(&state, &a, &r, "blame").await,
        crumbs: crumbs(&a, &r),
        blob_href: link(&a, "blob", &r, r.path.as_bytes()),
        commits_href: link(&a, "commits", &r, r.path.as_bytes()),
        notice: None,
        rows: Vec::new(),
        line_count: 0,
        ctx,
    };
    let limit = state.config.limits.render_max_file_bytes.as_usize();
    let text = match reader
        .read_blob(&entry.oid, limit)
        .await
        .map_err(|e| git_err(&e))?
    {
        Blob::TooLarge { size } => {
            page.notice = Some(format!("This file is too large to blame ({size} bytes)."));
            return Ok(render(&page));
        }
        Blob::Data(d) if slath_markup::is_binary(&d) => {
            page.notice = Some("Binary files have no blame.".to_owned());
            return Ok(render(&page));
        }
        Blob::Data(d) => String::from_utf8_lossy(&d).into_owned(),
    };
    let result = browse::blame(&state.runner, &git_dir, &r.commit, &r.path).await;
    let blame = match result {
        Ok(b) => b,
        Err(slath_git::GitError::Limit(_)) => {
            page.notice = Some(
                "Working out the blame for this file took too long. Try the history instead."
                    .to_owned(),
            );
            return Ok(render(&page));
        }
        Err(e) => return Err(git_err(&e)),
    };
    let path_str = String::from_utf8_lossy(r.path.as_bytes()).into_owned();
    let h = highlighted(path_str, &text).await;
    let blamed: Vec<(&slath_git::ObjectId, &browse::BlameCommit)> = blame.commits.iter().collect();
    let idents: Vec<CommitIdent<'_>> = blamed
        .iter()
        .map(|(oid, c)| CommitIdent {
            oid: oid.as_str(),
            author_email: &c.author_email,
            committer_email: "",
        })
        .collect();
    let people = state
        .services
        .commit_people(&subject, a.repo.id, &idents)
        .await?;
    let accounts: std::collections::HashMap<String, String> = blamed
        .iter()
        .zip(people)
        .map(|((oid, _), p)| (oid.as_str().to_owned(), p.author))
        .collect();
    let html = lines_html(&text) + BLAME_HTML * blame.commits.len();
    let commits_at = format!("/{}/{}/commit/", a.repo.namespace, a.repo.name);
    let room = Room::new(&state);
    file_page(&state, html, move || {
        let h = fitting(h, &text, room);
        page.show(h.lines, &blame, &accounts, &commits_at, room);
        render(&page)
    })
    .await
}

/// Content type for raw files: text, an allowlisted image (by its bytes),
/// or a download. HTML, SVG, XML, and PDF are always downloads.
fn raw_type(data: &[u8]) -> (&'static str, bool) {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        ("image/png", false)
    } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        ("image/jpeg", false)
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        ("image/gif", false)
    } else if data.len() > 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        ("image/webp", false)
    } else if !slath_markup::is_binary(data) && std::str::from_utf8(data).is_ok() {
        let head = String::from_utf8_lossy(&data[..data.len().min(1024)]).to_ascii_lowercase();
        let markup = [
            "<!doctype",
            "<html",
            "<svg",
            "<?xml",
            "<script",
            "<body",
            "<head",
        ]
        .iter()
        .any(|m| head.trim_start().starts_with(m) || head.contains(m));
        if markup {
            ("application/octet-stream", true)
        } else {
            ("text/plain; charset=utf-8", false)
        }
    } else {
        ("application/octet-stream", true)
    }
}

/// A file name safe for `Content-Disposition`.
fn download_name(path: &[u8]) -> String {
    let name = path.rsplit(|&b| b == b'/').next().unwrap_or(path);
    let s: String = String::from_utf8_lossy(name)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "._-".contains(*c))
        .take(100)
        .collect();
    if s.is_empty() {
        "download".to_owned()
    } else {
        s
    }
}

async fn raw(
    State(state): State<AppState>,
    session: MaybeSession,
    raw: RawRepoPath,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let (ns, repo, rest) = params(&raw);
    let a = access(&state, &subject, &ns, &repo).await?;
    let r = resolve(&state, &a, &rest).await?;
    let mut reader = ObjectReader::open(&state.runner, &state.services.repo_path(a.repo.id))
        .await
        .map_err(|e| AppError::internal(&e))?;
    let entry = match browse::lookup_path(&mut reader, &r.commit, &r.path)
        .await
        .map_err(|e| git_err(&e))?
    {
        Some(PathObject::Blob { entry }) if entry.kind() != EntryKind::Submodule => entry,
        _ => return Err(AppError::not_found()),
    };
    let max = state.runner.config().max_output_bytes;
    let data = match reader
        .read_blob(&entry.oid, max)
        .await
        .map_err(|e| git_err(&e))?
    {
        Blob::Data(d) => d,
        Blob::TooLarge { .. } => {
            return Err(AppError::with_code(
                StatusCode::PAYLOAD_TOO_LARGE,
                "too_large",
                "File too large",
            ));
        }
    };
    // A symlink's raw content is its target text; it's never followed.
    let (ct, attachment) = if entry.kind() == EntryKind::Symlink {
        ("text/plain; charset=utf-8", false)
    } else {
        raw_type(&data)
    };
    let mut res = (StatusCode::OK, data).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox; default-src 'none'; style-src 'unsafe-inline'"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if attachment
        && let Ok(v) = HeaderValue::from_str(&format!(
            "attachment; filename=\"{}\"",
            download_name(r.path.as_bytes())
        ))
    {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    let cache = if a.repo.visibility != Visibility::Public {
        "private, no-store"
    } else {
        "no-cache"
    };
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    Ok(res)
}

struct CommitRow {
    oid: String,
    short: String,
    subject: String,
    author: String,
    /// The account whose confirmed address the commit uses, or empty.
    author_account: String,
    time: Time,
    /// For a review lesson's commit: the merge request whose thread it
    /// came from, and the thread.
    lesson: Option<(i32, String)>,
}

#[derive(Template)]
#[template(path = "repo/commits.html")]
struct CommitsPage {
    ctx: PageCtx,
    header: RepoHeader,
    /// `None` when the default branch has no commits yet.
    reference: Option<RefView>,
    /// Shown instead of the list when there are no commits.
    empty_text: String,
    path: String,
    commits: Vec<CommitRow>,
    prev_href: Option<String>,
    next_href: Option<String>,
}

#[derive(Deserialize, Default)]
struct PageQuery {
    page: Option<usize>,
}

const PER_PAGE: usize = 50;
const MAX_PAGE: usize = 2000;

async fn commits_for(
    state: &AppState,
    ctx: PageCtx,
    subject: &Subject,
    a: &RepoAccess,
    r: RefPath,
    page: usize,
) -> Result<Response, AppError> {
    let page = page.clamp(1, MAX_PAGE);
    let git_dir = state.services.repo_path(a.repo.id);
    let mut entries = browse::log(
        &state.runner,
        &git_dir,
        &r.commit,
        &r.path,
        (page - 1) * PER_PAGE,
        PER_PAGE + 1,
    )
    .await
    .map_err(|e| git_err(&e))?;
    let more = entries.len() > PER_PAGE;
    entries.truncate(PER_PAGE);
    let idents: Vec<CommitIdent<'_>> = entries
        .iter()
        .map(|e| CommitIdent {
            oid: e.oid.as_str(),
            author_email: &e.author_email,
            committer_email: "",
        })
        .collect();
    let mut people = state
        .services
        .commit_people(subject, a.repo.id, &idents)
        .await?
        .into_iter();
    let (ns, name) = (a.repo.namespace.as_str(), a.repo.name.as_str());
    let oids: Vec<String> = entries.iter().map(|e| e.oid.as_str().to_owned()).collect();
    let lessons = state
        .services
        .lesson_links(subject, a, (ns, name), &oids)
        .await?;
    let base = link(a, "commits", &r, r.path.as_bytes());
    Ok(render(&CommitsPage {
        header: RepoHeader::load(state, a, subject, "commits").await,
        reference: Some(ref_view(state, a, &r, "commits").await),
        empty_text: "No commits.".to_owned(),
        path: lossy(r.path.as_bytes()),
        commits: entries
            .into_iter()
            .map(|e| CommitRow {
                short: e.oid.as_str()[..12].to_owned(),
                oid: e.oid.as_str().to_owned(),
                subject: slath_markup::reveal_hidden(&e.subject).into_owned(),
                author_account: people.next().unwrap_or_default().author,
                lesson: lessons.get(e.oid.as_str()).map(|l| {
                    (
                        l.number,
                        format!(
                            "/{ns}/{name}/merge-requests/{}#thread-{}",
                            l.number, l.thread
                        ),
                    )
                }),
                author: e.author_name,
                time: time(e.author_time),
            })
            .collect(),
        prev_href: (page > 1).then(|| format!("{base}?page={}", page - 1)),
        next_href: (more && page < MAX_PAGE).then(|| format!("{base}?page={}", page + 1)),
        ctx,
    }))
}

async fn commits(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    raw: RawRepoPath,
    Query(q): Query<PageQuery>,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let (ns, repo, rest) = params(&raw);
    let a = access(&state, &subject, &ns, &repo).await?;
    if !rest.is_empty() {
        let r = resolve(&state, &a, &rest).await?;
        return commits_for(&state, ctx, &subject, &a, r, q.page.unwrap_or(1)).await;
    }
    // The default branch: before the first push it doesn't exist yet,
    // which is an empty history, not a missing page.
    let git_dir = state.services.repo_path(a.repo.id);
    let found = browse::resolve_ref_path(&state.runner, &git_dir, a.repo.default_branch.as_bytes())
        .await
        .map_err(|e| git_err(&e))?;
    if let Some(r) = found {
        return commits_for(&state, ctx, &subject, &a, r, q.page.unwrap_or(1)).await;
    }
    let empty = slath_git::storage::is_empty(&state.runner, &git_dir)
        .await
        .map_err(|e| AppError::internal(&e))?;
    Ok(render(&CommitsPage {
        header: RepoHeader::load(&state, &a, &subject, "commits").await,
        reference: None,
        empty_text: if empty {
            "No commits yet. Once someone pushes, the history appears here.".to_owned()
        } else {
            format!(
                "The default branch {} has no commits yet. Other branches are listed under Branches.",
                a.repo.default_branch
            )
        },
        path: String::new(),
        commits: Vec::new(),
        prev_href: None,
        next_href: None,
        ctx,
    }))
}

#[derive(Template)]
#[template(path = "repo/commit.html")]
struct CommitPage {
    ctx: PageCtx,
    header: RepoHeader,
    oid: String,
    short: String,
    subject: String,
    body: String,
    /// The message is longer than what the page shows.
    message_cut: bool,
    author: String,
    /// The accounts whose confirmed addresses the commit uses, or empty.
    author_account: String,
    committer_account: String,
    author_time: Time,
    committer: String,
    parents: Vec<(String, String)>,
    diff: super::diff::DiffView,
    too_big: bool,
    tree_href: String,
    statuses: Vec<super::StatusRow>,
}

/// The start of `text`, at most `max` bytes of whole characters, and
/// whether that isn't all.
pub(crate) fn cut_text(text: &str, max: usize) -> (&str, bool) {
    let end = text.floor_char_boundary(max);
    (&text[..end], end < text.len())
}

/// Name, address, and time from a raw `author`/`committer` header value.
fn ident(value: &[u8]) -> (String, String, i64) {
    let s = String::from_utf8_lossy(value);
    let name = s.split(" <").next().unwrap_or("").to_owned();
    let email = s
        .split_once('<')
        .and_then(|(_, r)| r.split_once('>'))
        .map(|(e, _)| e.to_owned())
        .unwrap_or_default();
    let t = s
        .rsplit('>')
        .next()
        .and_then(|r| r.split_whitespace().next())
        .and_then(|t| t.parse().ok())
        .unwrap_or(0);
    (name, email, t)
}

async fn commit(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    hx: super::HxRequest,
    Query(q): Query<super::diff::DiffQuery>,
    raw: RawRepoPath,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let (ns, repo, rest) = params(&raw);
    let a = access(&state, &subject, &ns, &repo).await?;
    if let Ok(text) = std::str::from_utf8(&rest)
        && let (oid, Some(format)) = crate::plain::split_suffix(text)
    {
        return crate::plain::commit(&state, &a, oid, format).await;
    }
    let oid = ObjectId::parse(&rest).map_err(|_| AppError::not_found())?;
    let git_dir = state.services.repo_path(a.repo.id);
    let oid = browse::resolve_commit(&state.runner, &git_dir, oid.as_str().as_bytes())
        .await
        .map_err(|e| git_err(&e))?
        .ok_or_else(AppError::not_found)?;
    let mut reader = ObjectReader::open(&state.runner, &git_dir)
        .await
        .map_err(|e| AppError::internal(&e))?;
    let c = reader
        .read_raw_commit(&oid)
        .await
        .map_err(|e| git_err(&e))?;
    let parents: Vec<ObjectId> = c
        .parents()
        .filter_map(|p| ObjectId::parse(p).ok())
        .collect();
    let limits = &state.config.limits;
    let (out, too_big) = browse::diff(
        &state.runner,
        &git_dir,
        parents.first(),
        &oid,
        q.git_options(&ctx),
        64 * 1024 * 1024,
    )
    .await
    .map_err(|e| git_err(&e))?;
    let origin = super::diff::Source {
        runner: &state.runner,
        git_dir: &git_dir,
        head: &oid,
    };
    let diff = super::diff::show(
        &state,
        origin,
        &out,
        &q,
        &ctx,
        format!(
            "/{}/{}/commit/{}",
            a.repo.namespace,
            a.repo.name,
            oid.as_str()
        ),
    )
    .await?;
    let message = String::from_utf8_lossy(&c.message);
    let (message, message_cut) = cut_text(&message, limits.render_max_file_bytes.as_usize());
    let (subject_line, body) = message.split_once('\n').unwrap_or((message, ""));
    let max = limits.commit_subject_max_bytes.as_usize();
    let (heading, heading_cut) = cut_text(subject_line, max);
    // A subject that's too long for the heading is in the text below it.
    let body = if heading_cut { message } else { body };
    let ellipsis = |(text, cut): (&str, bool)| format!("{text}{}", if cut { "…" } else { "" });
    let (author, author_email, author_t) = ident(c.header(b"author").unwrap_or_default());
    let (committer, committer_email, _) = ident(c.header(b"committer").unwrap_or_default());
    let author = ellipsis(cut_text(&author, max));
    let committer = ellipsis(cut_text(&committer, max));
    let people = state
        .services
        .commit_people(
            &subject,
            a.repo.id,
            &[CommitIdent {
                oid: oid.as_str(),
                author_email: &author_email,
                committer_email: &committer_email,
            }],
        )
        .await?
        .pop()
        .unwrap_or_default();
    let statuses = state
        .services
        .commit_statuses(&subject, (&ns, &repo), oid.as_str())
        .await?;
    let page = CommitPage {
        statuses: super::StatusRow::all(&a.repo, statuses),
        header: RepoHeader::load(&state, &a, &subject, "commits").await,
        short: oid.as_str()[..12].to_owned(),
        subject: slath_markup::reveal_hidden(&ellipsis((heading, heading_cut))).into_owned(),
        body: slath_markup::reveal_hidden(body.trim()).into_owned(),
        message_cut,
        author_account: people.author,
        committer_account: people.committer,
        author,
        author_time: time(author_t),
        committer,
        parents: parents
            .iter()
            .take(browse::MAX_PARENTS)
            .map(|p| (p.as_str().to_owned(), p.as_str()[..12].to_owned()))
            .collect(),
        diff,
        too_big,
        tree_href: format!(
            "/{}/{}/tree/{}",
            a.repo.namespace,
            a.repo.name,
            oid.as_str()
        ),
        oid: oid.as_str().to_owned(),
        ctx,
    };
    super::diff::respond(&state, hx, &page.ctx, &page.diff, &page).await
}

struct RefRow {
    name: String,
    href: String,
    commit: String,
    subject: String,
    time: Time,
    default: bool,
    /// The page of a tag's release, and whether that's a draft.
    release: Option<(String, bool)>,
}

#[derive(Template)]
#[template(path = "repo/refs.html")]
struct RefsPage {
    ctx: PageCtx,
    header: RepoHeader,
    heading: &'static str,
    refs: Vec<RefRow>,
    /// Tags: the filter form's values and the projects to choose from.
    tags: Option<TagsQuery>,
    projects: Vec<String>,
    /// Why the filter shows nothing (an unknown project).
    filter_error: Option<String>,
    /// A tag filter is set.
    filtered: bool,
    /// The repository has tags, so filtering them helps.
    any: bool,
    /// The viewer may prepare releases of the tags.
    can_release: bool,
}

impl RefsPage {
    /// The empty list's sentence: "No tags yet."
    fn none_yet(&self) -> String {
        format!("No {} yet.", self.heading.to_lowercase())
    }

    fn has_releases(&self) -> bool {
        self.refs.iter().any(|row| row.release.is_some())
    }
}

/// The filter of the Tags page.
#[derive(Deserialize, Default, Clone)]
pub struct TagsQuery {
    #[serde(default)]
    prefix: String,
    #[serde(default)]
    project: String,
}

impl TagsQuery {
    fn active(&self) -> bool {
        !self.prefix.is_empty() || !self.project.is_empty()
    }
}

async fn refs(
    state: AppState,
    ctx: PageCtx,
    session: MaybeSession,
    raw: RawRepoPath,
    // Tags with their filter; branches without.
    tags: Option<TagsQuery>,
) -> Result<Response, AppError> {
    let kind = if tags.is_some() {
        RefKind::Tag
    } else {
        RefKind::Branch
    };
    let subject = session.subject();
    let (ns, repo, _) = params(&raw);
    let a = access(&state, &subject, &ns, &repo).await?;
    let (filter, filter_error) = match &tags {
        Some(q) => match state
            .services
            .tag_filter(&a, Some(q.prefix.trim()), Some(&q.project))
            .await
        {
            Ok(f) => (Some(f), None),
            Err(ServiceError::Invalid(errors)) => (
                None,
                Some(errors.into_iter().map(|e| e.message).collect::<String>()),
            ),
            Err(e) => return Err(e.into()),
        },
        None => (None, None),
    };
    let projects = match &tags {
        Some(_) => state.services.project_names(&a).await,
        None => Vec::new(),
    };
    let list = browse::list_refs(
        &state.runner,
        &state.services.repo_path(a.repo.id),
        kind,
        500,
        &a.repo.change_source_prefix,
    )
    .await
    .map_err(|e| git_err(&e))?;
    let any = !list.is_empty();
    let (tab, heading) = if kind == RefKind::Branch {
        ("branches", "Branches")
    } else {
        ("tags", "Tags")
    };
    let mut header = RepoHeader::load(&state, &a, &subject, tab).await;
    if kind == RefKind::Branch {
        header = header.with_recent_pushes(&state, &a, &subject).await;
    }
    let releases = if kind == RefKind::Tag {
        let names: Vec<String> = list.iter().map(|tag| lossy(&tag.name)).collect();
        let found = state.services.release_states(&subject, &a, &names);
        found.await?
    } else {
        std::collections::HashMap::new()
    };
    Ok(render(&RefsPage {
        can_release: any && kind == RefKind::Tag && a.can(&subject, Action::ReleaseWrite),
        header,
        heading,
        refs: list
            .into_iter()
            .filter(|r| {
                filter_error.is_none() && filter.as_ref().is_none_or(|f| f.keeps(&lossy(&r.name)))
            })
            .map(|r| RefRow {
                release: releases
                    .get(&lossy(&r.name))
                    .map(|state| (release_path(&a.repo, &lossy(&r.name)), state == "draft")),
                default: kind == RefKind::Branch && r.name == a.repo.default_branch.as_bytes(),
                href: format!(
                    "/{}/{}/tree/{}",
                    a.repo.namespace,
                    a.repo.name,
                    pct(&r.name)
                ),
                name: lossy(&r.name),
                commit: r.commit.as_str().to_owned(),
                subject: slath_markup::reveal_hidden(&r.subject).into_owned(),
                time: time(r.time),
            })
            .collect(),
        filtered: tags.as_ref().is_some_and(TagsQuery::active),
        any,
        tags,
        projects,
        filter_error,
        ctx,
    }))
}

/// `GET /{ns}/{repo}/archive/{ref}.tar.gz|.zip`: a streamed `git archive`
/// of the ref, bounded by `limits.archive_timeout`, a size cap, and
/// `limits.archive_max_concurrent`.
async fn archive(
    State(state): State<AppState>,
    session: MaybeSession,
    raw: RawRepoPath,
) -> Result<Response, AppError> {
    use futures_util::StreamExt;
    let subject = session.subject();
    let (ns, repo, rest) = params(&raw);
    let (name, format, ext, ct) = if let Some(n) = rest.strip_suffix(b".tar.gz") {
        (n, "tar.gz", "tar.gz", "application/gzip")
    } else if let Some(n) = rest.strip_suffix(b".zip") {
        (n, "zip", "zip", "application/zip")
    } else {
        return Err(AppError::not_found());
    };
    let a = access(&state, &subject, &ns, &repo).await?;
    let r = resolve(&state, &a, name).await?;
    if !r.path.is_root() {
        return Err(AppError::not_found());
    }
    let Ok(permit) = std::sync::Arc::clone(&state.archives).try_acquire_owned() else {
        return Err(AppError::with_code(
            StatusCode::SERVICE_UNAVAILABLE,
            "busy",
            "Too many downloads",
        )
        .detail("Too many archives are being prepared. Try again shortly."));
    };
    let short = &r.commit.as_str()[..12];
    let prefix = format!("{}-{short}/", a.repo.name);
    let mut child = state
        .runner
        .repo(&state.services.repo_path(a.repo.id))
        .args([
            "archive",
            &format!("--format={format}"),
            &format!("--prefix={prefix}"),
            "--end-of-options",
            r.commit.as_str(),
        ])
        .spawn()
        .await
        .map_err(|e| AppError::internal(&e))?;
    let (stdin, stdout, stderr) = child.take_stdio().map_err(|e| AppError::internal(&e))?;
    drop(stdin);
    tokio::spawn(async move {
        let mut e = stderr;
        let mut sink = Vec::new();
        let _ = tokio::io::AsyncReadExt::read_to_end(&mut e, &mut sink).await;
    });
    let limits = &state.config.limits;
    let deadline = tokio::time::Instant::now() + limits.archive_timeout.get();
    let cap = limits.push_max_bytes.get();
    let out = tokio_util::io::ReaderStream::new(stdout);
    // The stream owns the child and the permit; dropping it kills Git.
    let stream = futures_util::stream::unfold(
        (out, Some((child, permit)), 0u64),
        move |(mut out, mut guard, sent)| async move {
            guard.as_ref()?;
            match tokio::time::timeout_at(deadline, out.next()).await {
                Ok(Some(Ok(chunk))) if sent + chunk.len() as u64 <= cap => {
                    let sent = sent + chunk.len() as u64;
                    Some((Ok(chunk), (out, guard, sent)))
                }
                Ok(None) => {
                    if let Some((mut c, _p)) = guard.take() {
                        let _ = c.wait().await;
                    }
                    None
                }
                Ok(Some(Err(e))) => {
                    drop(guard.take());
                    Some((Err(e), (out, None, sent)))
                }
                _ => {
                    drop(guard.take());
                    Some((
                        Err(std::io::Error::other("archive timed out or grew too large")),
                        (out, None, sent),
                    ))
                }
            }
        },
    );
    let mut res = axum::body::Body::from_stream(stream).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    if let Ok(v) = HeaderValue::from_str(&format!(
        "attachment; filename=\"{}-{short}.{ext}\"",
        download_name(a.repo.name.as_bytes())
    )) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox; default-src 'none'"),
    );
    let cache = if a.repo.visibility != Visibility::Public {
        "private, no-store"
    } else {
        "no-cache"
    };
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    Ok(res)
}

/// Files a Find file page lists, at most.
const FIND_SHOWN: usize = 100;

/// The paths (relative to the directory) that contain every word of `q`,
/// ASCII case-insensitively: those whose file name matches a word first,
/// then shorter paths, then by path. The second value counts all matches.
fn find_matches(paths: &[String], q: &str) -> (Vec<String>, usize) {
    let words: Vec<String> = q.split_whitespace().map(str::to_ascii_lowercase).collect();
    if words.is_empty() {
        return (Vec::new(), 0);
    }
    let mut hits: Vec<(bool, usize, &String)> = paths
        .iter()
        .filter_map(|p| {
            let lower = p.to_ascii_lowercase();
            if !words.iter().all(|w| lower.contains(w.as_str())) {
                return None;
            }
            let name = lower.rsplit('/').next().unwrap_or(&lower);
            let in_name = words.iter().any(|w| name.contains(w.as_str()));
            Some((!in_name, p.len(), p))
        })
        .collect();
    hits.sort();
    let total = hits.len();
    (
        hits.into_iter()
            .take(FIND_SHOWN)
            .map(|(_, _, p)| p.clone())
            .collect(),
        total,
    )
}

/// The paths (relative to the folder) Find file searches, per repository,
/// commit, and folder: a commit never changes, so a listing stays right.
/// Kept for the last few folders, at most [`FIND_CACHE_PATHS`] paths in
/// all, so typing doesn't list the tree again on every key.
struct FindListing {
    key: (slath_core::ids::RepoId, String, Vec<u8>),
    paths: std::sync::Arc<Vec<String>>,
    cut: bool,
}

const FIND_CACHE_PATHS: usize = 400_000;

static FIND_CACHE: std::sync::Mutex<std::collections::VecDeque<FindListing>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

/// The folder's files for Find file, from the cache or Git.
async fn find_listing(
    state: &AppState,
    a: &RepoAccess,
    r: &RefPath,
) -> Result<(std::sync::Arc<Vec<String>>, bool), AppError> {
    let key = (
        a.repo.id,
        r.commit.as_str().to_owned(),
        r.path.as_bytes().to_vec(),
    );
    if let Ok(cache) = FIND_CACHE.lock()
        && let Some(l) = cache.iter().find(|l| l.key == key)
    {
        return Ok((std::sync::Arc::clone(&l.paths), l.cut));
    }
    let max = state.config.limits.path_classes_tree_max_files;
    let (files, cut) = browse::dir_files(
        &state.runner,
        &state.services.repo_path(a.repo.id),
        &r.commit,
        &r.path,
        max,
    )
    .await
    .map_err(|e| git_err(&e))?;
    let skip = if r.path.is_root() {
        0
    } else {
        r.path.as_bytes().len() + 1
    };
    let paths: std::sync::Arc<Vec<String>> = std::sync::Arc::new(
        files
            .iter()
            .filter_map(|f| f.get(skip..))
            .map(lossy)
            .collect(),
    );
    if let Ok(mut cache) = FIND_CACHE.lock() {
        cache.push_front(FindListing {
            key,
            paths: std::sync::Arc::clone(&paths),
            cut,
        });
        let mut total = 0;
        cache.retain(|l| {
            total += l.paths.len();
            total <= FIND_CACHE_PATHS
        });
    }
    Ok((paths, cut))
}

/// Find file's results, also served alone while someone types.
struct FindResults {
    q: String,
    kinds: SearchKinds,
    /// (relative path, link) of the files shown.
    found: Vec<(String, String)>,
    total: usize,
}

/// The two ways to look for something in a folder, with the same words.
pub(super) struct SearchKinds {
    pub(super) names: String,
    pub(super) contents: String,
}

impl SearchKinds {
    pub(super) fn new(a: &RepoAccess, r: &RefPath, q: &str) -> Self {
        let to = |view| {
            let page = link(a, view, r, r.path.as_bytes());
            if q.is_empty() {
                page
            } else {
                format!("{page}?q={}", enc(q))
            }
        };
        Self {
            names: to("find"),
            contents: to("search"),
        }
    }
}

impl FindResults {
    /// The count in words, for the heading and screen readers.
    fn summary(&self) -> String {
        if self.q.is_empty() {
            String::new()
        } else if self.total == 1 {
            "1 file".to_owned()
        } else {
            format!("{} files", self.total)
        }
    }
}

#[derive(Template)]
#[template(path = "repo/find.html")]
struct FindPage {
    ctx: PageCtx,
    header: RepoHeader,
    reference: RefView,
    crumbs: Vec<Crumb>,
    /// The directory, from the repository's root; empty for the root.
    dir: String,
    action: String,
    results: FindResults,
    /// The search covered only the first files of the directory.
    cut: Option<usize>,
    /// The status line swaps out of band only in the fragment: in a page
    /// that htmx loads (boosted links), it would be dropped.
    oob: bool,
}

/// The results alone, for a search while typing.
#[derive(Template)]
#[template(path = "repo/find_results.html")]
struct FindFragment<'a> {
    ctx: &'a PageCtx,
    results: &'a FindResults,
    oob: bool,
}

#[derive(Deserialize, Default)]
struct FindQuery {
    #[serde(default)]
    q: String,
}

async fn find(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    hx: HxRequest,
    Query(fq): Query<FindQuery>,
    raw: RawRepoPath,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let (ns, repo, rest) = params(&raw);
    let a = access(&state, &subject, &ns, &repo).await?;
    let r = resolve(&state, &a, &rest).await?;
    let q: String = fq.q.trim().chars().take(200).collect();
    let (paths, cut) = find_listing(&state, &a, &r).await?;
    let (shown, total) = find_matches(&paths, &q);
    let found = shown
        .into_iter()
        .map(|p| {
            let mut full = r.path.as_bytes().to_vec();
            if !full.is_empty() {
                full.push(b'/');
            }
            full.extend_from_slice(p.as_bytes());
            let href = link(&a, "blob", &r, &full);
            (p, href)
        })
        .collect();
    let results = FindResults {
        kinds: SearchKinds::new(&a, &r, &q),
        q,
        found,
        total,
    };
    if hx.partial {
        let fragment = FindFragment {
            ctx: &ctx,
            results: &results,
            oob: true,
        };
        return Ok(super::render_hx(hx, &fragment, &fragment));
    }
    Ok(render(&FindPage {
        header: RepoHeader::load(&state, &a, &subject, "code").await,
        reference: ref_view(&state, &a, &r, "find").await,
        crumbs: crumbs(&a, &r),
        dir: lossy(r.path.as_bytes()),
        action: link(&a, "find", &r, r.path.as_bytes()),
        results,
        cut: cut.then_some(state.config.limits.path_classes_tree_max_files),
        oob: false,
        ctx,
    }))
}

pub fn router() -> Router<AppState> {
    use axum::routing::get;
    Router::new()
        .route_as("/{ns}/{repo}/tree/{*rest}", Access::Resource, get(tree))
        .route_as("/{ns}/{repo}/find/{*rest}", Access::Resource, get(find))
        .route_as("/{ns}/{repo}/blob/{*rest}", Access::Resource, get(blob))
        .route_as("/{ns}/{repo}/raw/{*rest}", Access::Resource, get(raw))
        .route_as("/{ns}/{repo}/blame/{*rest}", Access::Resource, get(blame))
        .route_as("/{ns}/{repo}/commits", Access::Resource, get(commits))
        .route_as(
            "/{ns}/{repo}/commits/{*rest}",
            Access::Resource,
            get(commits),
        )
        .route_as("/{ns}/{repo}/commit/{rest}", Access::Resource, get(commit))
        .route_as(
            "/{ns}/{repo}/archive/{*rest}",
            Access::Resource,
            get(archive),
        )
        .route_as(
            "/{ns}/{repo}/branches",
            Access::Resource,
            get(
                |s: State<AppState>, c: PageCtx, m: MaybeSession, r: RawRepoPath| {
                    refs(s.0, c, m, r, None)
                },
            ),
        )
        .route_as(
            "/{ns}/{repo}/tags",
            Access::Resource,
            get(
                |s: State<AppState>,
                 c: PageCtx,
                 m: MaybeSession,
                 r: RawRepoPath,
                 Query(q): Query<TagsQuery>| { refs(s.0, c, m, r, Some(q)) },
            ),
        )
}

#[cfg(test)]
mod find_tests {
    use super::find_matches;

    #[test]
    fn every_word_matches_and_names_come_first() {
        let paths: Vec<String> = [
            "src/parser/lib.rs",
            "docs/parser.md",
            "src/lib.rs",
            "Parser/README",
            "tests/other.rs",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        let (found, total) = find_matches(&paths, "PARSER");
        assert_eq!(total, 3);
        assert_eq!(
            found,
            ["docs/parser.md", "Parser/README", "src/parser/lib.rs"]
        );
        let (found, _) = find_matches(&paths, "src lib");
        assert_eq!(found, ["src/lib.rs", "src/parser/lib.rs"]);
        assert_eq!(find_matches(&paths, "  "), (Vec::new(), 0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_types() {
        assert_eq!(raw_type(b"hello\n"), ("text/plain; charset=utf-8", false));
        assert_eq!(
            raw_type(b"<svg onload=alert(1)></svg>"),
            ("application/octet-stream", true)
        );
        assert_eq!(
            raw_type(b"  <!DOCTYPE html><html>"),
            ("application/octet-stream", true)
        );
        assert_eq!(
            raw_type(b"<?xml version=\"1.0\"?>"),
            ("application/octet-stream", true)
        );
        assert_eq!(raw_type(b"\x89PNG\r\n\x1a\nrest"), ("image/png", false));
        assert_eq!(
            raw_type(b"\x00\x01binary"),
            ("application/octet-stream", true)
        );
        assert_eq!(download_name(b"dir/x\"; y.svg"), "x_y.svg".replace('_', ""));
    }

    #[test]
    fn percent_encoding_keeps_slashes() {
        assert_eq!(pct(b"a b/c%d/\xff"), "a%20b/c%25d/%FF");
    }
}
