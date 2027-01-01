// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The page that searches in the files of a folder. It stands beside the one
//! that finds files by their names, and takes the same words.

use askama::Template;
use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use serde::Deserialize;
use slath_git::browse::RefPath;
use slath_git::code_search::{Case, Found, InFile, Line, Piece, Question, Stop};
use slath_service::ServiceError;
use slath_service::code_search::{CodeSearch, QUESTION_CHARS};
use slath_service::repos::RepoAccess;

use super::bots::grouped;
use super::browse::{
    Crumb, RawRepoPath, RefView, SearchKinds, access, crumbs, doc_kind, link, lossy, params,
    path_missing, ref_view, resolve,
};
use super::issues::enc;
use super::repos::RepoHeader;
use super::{PageCtx, render};
use crate::AppState;
use crate::auth::MaybeSession;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// The lines with a match that a page shows. More are no help to anybody who
/// reads them.
const LINES: usize = 100;
/// The lines before and after each.
const CONTEXT: usize = 1;

/// The form. A box that isn't checked isn't sent.
#[derive(Deserialize, Default)]
struct SearchQuery {
    #[serde(default)]
    q: String,
    case: Option<String>,
    words: Option<String>,
    regex: Option<String>,
}

impl SearchQuery {
    fn question(&self) -> Question {
        Question {
            text: self.q.clone(),
            is_regex: self.regex.is_some(),
            case: if self.case.is_some() {
                Case::Sensitive
            } else {
                Case::Smart
            },
            whole_words: self.words.is_some(),
        }
    }

    /// The same question for another page.
    fn query(&self) -> String {
        let mut query = format!("?q={}", enc(&self.q));
        for (name, is_on) in [
            ("case", self.case.is_some()),
            ("words", self.words.is_some()),
            ("regex", self.regex.is_some()),
        ] {
            if is_on {
                query.push_str(&format!("&{name}=1"));
            }
        }
        query
    }
}

struct FoundLine {
    number: u64,
    pieces: Vec<Piece>,
    is_cut: (bool, bool),
    is_match: bool,
}

struct FoundFile {
    path: String,
    /// The file at the searched commit, so that the lines stay right.
    href: String,
    /// Where its lines are: documents show their source only when asked.
    lines_href: String,
    /// Lines that stand together in the file.
    places: Vec<Vec<FoundLine>>,
    /// Lines that match, but aren't shown.
    more: usize,
}

/// Why there can be more than what's shown.
struct Ended {
    words: String,
    /// The files that it got to, in percent.
    percent: Option<u64>,
}

struct Results {
    files: Vec<FoundFile>,
    summary: String,
    ended: Option<Ended>,
}

#[derive(Template)]
#[template(path = "repo/code_search.html")]
struct SearchPage {
    ctx: PageCtx,
    header: RepoHeader,
    reference: RefView,
    crumbs: Vec<Crumb>,
    /// The folder, from the repository's root; empty for the root.
    dir: String,
    action: String,
    kinds: SearchKinds,
    form: SearchQuery,
    /// What's wrong with the question.
    error: String,
    /// Others are searching.
    is_busy: bool,
    results: Option<Results>,
}

fn count(n: u64) -> String {
    grouped(u32::try_from(n).unwrap_or(u32::MAX))
}

fn counted(n: u64, one: &str) -> String {
    let ending = if n == 1 { "" } else { "s" };
    format!("{} {one}{ending}", count(n))
}

fn ended(found: &Found, most: u64) -> Option<Ended> {
    let stop = found.stopped?;
    if stop == Stop::Lines {
        return Some(Ended {
            words: format!(
                "These are the first {}. Look for more of the line, or in a folder.",
                counted(found.lines as u64, "line")
            ),
            percent: None,
        });
    }
    let why = match stop {
        Stop::Time => "took too long".to_owned(),
        _ => format!("reached the server’s limit of {} MiB", count(most >> 20)),
    };
    let seen = found.searched + found.binary;
    let of = found
        .all
        .map_or_else(|| "many".to_owned(), |all| counted(all, "file"));
    Some(Ended {
        words: format!(
            "The search {why} and got through {} of {of}. Search in a folder to see the rest.",
            count(seen)
        ),
        percent: found.all.map(|all| 100 * seen / all.max(1)),
    })
}

fn results(a: &RepoAccess, r: &RefPath, found: Found, limits: (u64, u64)) -> Results {
    let (most, largest) = limits;
    let ended = ended(&found, most);
    let mut summary = if found.files.is_empty() {
        String::new()
    } else {
        let files = counted(found.files.len() as u64, "file");
        format!("{} in {files}", counted(found.lines as u64, "line"))
    };
    let long = slath_git::code_search::LONG_LINE as u64;
    for (left_out, one, limit) in [
        (found.too_large, "file", largest),
        (found.long_lines, "line", long),
    ] {
        if left_out > 0 {
            let start = if summary.is_empty() { "" } else { ", " };
            summary.push_str(&format!(
                "{start}{} over {} KiB left out",
                counted(left_out, one),
                count(limit >> 10)
            ));
        }
    }
    // By its ID, so the lines stay where they are.
    let fixed = RefPath {
        name: r.commit.as_str().as_bytes().to_vec(),
        ..r.clone()
    };
    let line = |line: Line| FoundLine {
        number: line.number,
        is_cut: line.is_cut,
        is_match: line.is_match(),
        pieces: line
            .pieces
            .into_iter()
            .map(|piece| Piece {
                text: lossy(piece.text.as_bytes()),
                ..piece
            })
            .collect(),
    };
    let file = |file: InFile| {
        let (path, href) = (lossy(&file.path), link(a, "blob", &fixed, &file.path));
        let is_document = doc_kind(path.rsplit('/').next().unwrap_or_default()).is_some();
        FoundFile {
            lines_href: if is_document {
                format!("{href}?view=source")
            } else {
                href.clone()
            },
            path,
            href,
            places: places(file.lines.into_iter().map(line)),
            more: file.more,
        }
    };
    Results {
        files: found.files.into_iter().map(file).collect(),
        summary,
        ended,
    }
}

/// Starts a new place where a line is missing.
fn places(lines: impl Iterator<Item = FoundLine>) -> Vec<Vec<FoundLine>> {
    let mut places: Vec<Vec<FoundLine>> = Vec::new();
    for line in lines {
        match places.last_mut() {
            Some(place) if place.last().is_some_and(|l| l.number + 1 == line.number) => {
                place.push(line);
            }
            _ => places.push(vec![line]),
        }
    }
    places
}

async fn search(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Query(form): Query<SearchQuery>,
    raw: RawRepoPath,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let (ns, repo, rest) = params(&raw);
    let a = access(&state, &subject, &ns, &repo).await?;
    let r = resolve(&state, &a, &rest).await?;
    let (mut error, mut is_busy, mut found) = (String::new(), false, None);
    if !form.q.is_empty() {
        let wanted = CodeSearch {
            question: form.question(),
            below: r.path.clone(),
            project: None,
            context: CONTEXT,
            lines: LINES,
        };
        let services = &state.services;
        match services.search_code(&subject, &a, &r.commit, &wanted).await {
            Ok(lines) => found = Some(lines),
            Err(ServiceError::Invalid(fields)) => {
                error = fields.into_iter().map(|field| field.message).collect();
            }
            Err(ServiceError::RateLimited { .. }) => is_busy = true,
            // Another branch may not have the folder.
            Err(ServiceError::NotFound) => {
                let query = form.query();
                return path_missing(&state, ctx, &subject, &a, &r, ("search", &query)).await;
            }
            Err(e) => return Err(e.into()),
        }
    }
    let limits = &state.config.limits;
    let limits = (limits.code_search_bytes.0, limits.code_search_file_bytes.0);
    let mut reference = ref_view(&state, &a, &r, "search").await;
    if !form.q.is_empty() {
        for branch in &mut reference.branches {
            branch.href.push_str(&form.query());
        }
    }
    let has_error = !error.is_empty();
    let mut page = render(&SearchPage {
        header: RepoHeader::load(&state, &a, &subject, "code").await,
        reference,
        crumbs: crumbs(&a, &r),
        dir: lossy(r.path.as_bytes()),
        action: link(&a, "search", &r, r.path.as_bytes()),
        kinds: SearchKinds::new(&a, &r, &form.q),
        form,
        error,
        is_busy,
        results: found.map(|found| results(&a, &r, found, limits)),
        ctx,
    });
    if has_error {
        *page.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
    } else if is_busy {
        *page.status_mut() = StatusCode::TOO_MANY_REQUESTS;
        let again = HeaderValue::from_static("2");
        page.headers_mut().insert(header::RETRY_AFTER, again);
    }
    Ok(page)
}

pub fn router() -> Router<AppState> {
    use axum::routing::get;
    Router::new().route_as("/{ns}/{repo}/search/{*rest}", Access::Resource, get(search))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conf_git_14_the_page_says_how_far_a_search_came() {
        let found = |stopped, all| Found {
            lines: 200,
            searched: 1190,
            binary: 10,
            all,
            stopped,
            ..Found::default()
        };
        let ended = |found: Found| ended(&found, 2 << 30);
        assert!(ended(found(None, Some(1200))).is_none());
        let lines = ended(found(Some(Stop::Lines), Some(9000))).unwrap();
        assert!(lines.words.starts_with("These are the first 200 lines."));
        assert_eq!(lines.percent, None);
        let time = ended(found(Some(Stop::Time), Some(4800))).unwrap();
        assert_eq!(
            time.words,
            "The search took too long and got through 1,200 of 4,800 files. \
             Search in a folder to see the rest."
        );
        assert_eq!(time.percent, Some(25));
        let bytes = ended(found(Some(Stop::Bytes), None)).unwrap();
        assert!(
            bytes
                .words
                .contains("limit of 2,048 MiB and got through 1,200 of many.")
        );
        assert_eq!(bytes.percent, None);
    }

    #[test]
    fn conf_git_14_lines_that_stand_together_make_one_place() {
        let lines = [1, 2, 3, 7, 9, 10].map(|number| FoundLine {
            number,
            pieces: Vec::new(),
            is_cut: (false, false),
            is_match: true,
        });
        let places = places(lines.into_iter());
        let sizes: Vec<_> = places.iter().map(Vec::len).collect();
        assert_eq!(sizes, [3, 1, 2]);
    }

    #[test]
    fn the_question_goes_along_to_another_branch() {
        let form = SearchQuery {
            q: "a&b c".to_owned(),
            words: Some("1".to_owned()),
            ..SearchQuery::default()
        };
        assert_eq!(form.query(), format!("?q={}&words=1", enc("a&b c")));
        assert!(!form.query().contains("a&b"));
    }
}
