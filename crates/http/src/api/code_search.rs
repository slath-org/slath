// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Finding lines in the files of a commit.

use axum::Router;
use axum::extract::{Path, State};
use serde::{Deserialize, Serialize};
use slath_core::authz::Action;
use slath_git::code_search::{Case, Found, Question, Stop};
use slath_service::code_search::CodeSearch;
use utoipa::{IntoParams, ToSchema};

use super::ApiSubject;
use super::repos::{access, repo_path, resolve};
use super::request::{Json, Query};
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// The lines of an answer unless the client asks for more or fewer.
const LINES: usize = 100;

#[derive(Debug, Clone, Copy, Default, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CaseRule {
    #[default]
    Smart,
    Sensitive,
    Insensitive,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CodeQuery {
    /// What to look for within one line: at most 1,000 characters.
    pub q: String,
    /// Branch, tag, or commit ID (default: the default branch).
    #[serde(rename = "ref")]
    pub reference: Option<String>,
    /// Only this file, or the files below this directory.
    pub path: Option<String>,
    /// Only the files of this project of the default branch.
    pub project: Option<String>,
    /// `q` is a regular expression in the syntax of Rust's `regex` crate
    /// (no look-around, no back-references), and not the text itself.
    #[serde(default)]
    pub regex: bool,
    /// `smart` (the default: case matters if `q` has an upper-case letter),
    /// `sensitive`, or `insensitive`.
    #[param(inline)]
    pub case: Option<CaseRule>,
    /// `q` isn't part of a longer word.
    #[serde(default)]
    pub whole_words: bool,
    /// Lines to add before and after each match: 0 (the default) to 5.
    #[serde(default)]
    pub context: usize,
    /// Most lines to find (default 100, at most 1,000 unless the server
    /// says otherwise).
    pub limit: Option<usize>,
}

/// A line of a file.
#[derive(Serialize, ToSchema)]
pub struct CodeLine {
    /// From 1.
    pub number: u64,
    /// The line, or 400 bytes of it around its first match.
    pub text: String,
    /// The character of the line at which its first match starts, from 1.
    /// Missing if the line is only near one that matches.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
    /// `true` if `text` is only a part of the line, otherwise missing.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
}

/// The lines found in a file.
#[derive(Serialize, ToSchema)]
pub struct CodeFile {
    pub path: String,
    pub lines: Vec<CodeLine>,
    /// How many more of its lines match. Missing if these are all.
    #[serde(skip_serializing_if = "is_zero")]
    pub more_lines: usize,
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde passes references")]
const fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// What ended a search early.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum StoppedAt {
    /// It took too long.
    Time,
    /// It had read as much as the server allows.
    Bytes,
    /// It had found `limit` lines.
    Lines,
}

/// What a search has found.
#[derive(Serialize, ToSchema)]
pub struct CodeResults {
    /// The commit whose files were searched.
    pub commit: String,
    /// By path.
    pub files: Vec<CodeFile>,
    /// How many of the lines in `files` match.
    pub lines: usize,
    /// Why there can be more matches than these. Null if everything was
    /// searched.
    pub stopped: Option<StoppedAt>,
    /// The files searched, out of `all_files` (null if there are too many
    /// to count).
    pub searched_files: u64,
    pub all_files: Option<u64>,
    /// Files left out: those that aren't text, and larger ones than the
    /// server searches.
    pub binary_files: u64,
    pub too_large_files: u64,
    /// Lines over 16 KiB in the searched files, which a regular expression
    /// isn't tried on. Missing if there are none.
    #[serde(skip_serializing_if = "is_none_left_out")]
    pub long_lines: u64,
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde passes references")]
const fn is_none_left_out(n: &u64) -> bool {
    *n == 0
}

fn results(commit: &str, found: Found) -> CodeResults {
    let line = |line: slath_git::code_search::Line| CodeLine {
        number: line.number,
        column: line.column,
        cut: line.is_cut.0 || line.is_cut.1,
        text: line.pieces.into_iter().map(|piece| piece.text).collect(),
    };
    let files = found.files.into_iter().map(|file| CodeFile {
        path: String::from_utf8_lossy(&file.path).into_owned(),
        lines: file.lines.into_iter().map(line).collect(),
        more_lines: file.more,
    });
    CodeResults {
        commit: commit.to_owned(),
        files: files.collect(),
        lines: found.lines,
        stopped: found.stopped.map(|stop| match stop {
            Stop::Time => StoppedAt::Time,
            Stop::Bytes => StoppedAt::Bytes,
            Stop::Lines => StoppedAt::Lines,
        }),
        searched_files: found.searched,
        all_files: found.all,
        binary_files: found.binary,
        too_large_files: found.too_large,
        long_lines: found.long_lines,
    }
}

/// Finds lines in the files of a branch, tag, or commit, like `git grep`: a
/// text or a regular expression. The files are in the order of their paths,
/// with at most 50 lines each. If `stopped` isn't null, the search ended
/// early, and there can be more matches: narrow it down with `path` or
/// `project`. Everybody has one search at a time (429 for more).
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/search/code", tag = "repos", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), CodeQuery),
    responses((status = 200, body = CodeResults), (status = 404, body = super::Problem), (status = 422, body = super::Problem), (status = 429, body = super::Problem)))]
pub async fn search_code(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
    Query(q): Query<CodeQuery>,
) -> Result<Json<CodeResults>, AppError> {
    let a = access(&state, &s, &ns, &repo, Action::RepoRead).await?;
    let reference = q.reference.as_deref().unwrap_or(&a.repo.default_branch);
    let r = resolve(&state, &s, &a, reference).await?;
    let wanted = CodeSearch {
        question: Question {
            text: q.q,
            is_regex: q.regex,
            case: match q.case.unwrap_or_default() {
                CaseRule::Smart => Case::Smart,
                CaseRule::Sensitive => Case::Sensitive,
                CaseRule::Insensitive => Case::Insensitive,
            },
            whole_words: q.whole_words,
        },
        below: repo_path(q.path.as_deref())?,
        project: q.project,
        context: q.context,
        lines: q.limit.unwrap_or(LINES).max(1),
    };
    let services = &state.services;
    let found = services.search_code(&s, &a, &r.commit, &wanted).await?;
    Ok(Json(results(r.commit.as_str(), found)))
}

pub fn router() -> Router<AppState> {
    use axum::routing::get;
    Router::new().route_as(
        "/api/v1/repos/{ns}/{repo}/search/code",
        Access::Resource,
        get(search_code),
    )
}
