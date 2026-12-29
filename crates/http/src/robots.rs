// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `/robots.txt`: what search engines may fetch. A forge has a page for
//! every line of every version of every file, and crawlers that follow all
//! links never get to the end of them.
//!
//! The rules follow RFC 9309, where the longest rule that matches counts,
//! and an allowing one wins over a refusing one of the same length.

use std::fmt::Write as _;

use axum::Router;
use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use tokio::io::AsyncReadExt as _;

use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// Crawlers ask once a day or so.
const FRESH: &str = "public, max-age=3600";

/// Google reads no more than 500 KiB.
const MAX_BYTES: u64 = 500 * 1024;

/// The names of default branches that fit; others are read as little as
/// branches that nobody made the default.
const MAX_BRANCHES: usize = 100;

/// Nobody can read a repository without an account, so there's nothing to
/// find, not even that this server is here.
const NOTHING: &str = "User-agent: *\nDisallow: /\n";

/// What is left out, and the exceptions from it. The files of default
/// branches come after these.
const RULES: &str = "\
# Search engines may read repositories, issues, merge requests, releases, and
# the files of default branches.
User-agent: *

# Accounts, administration, and pages of organizations for their members
Disallow: /-/
Allow: /-/assets/
Allow: /-/avatars/
Allow: /-/explore
Allow: /-/logos/
Disallow: /*/-/

# For programs
Disallow: /api/
Disallow: /.well-known/
Disallow: /*/*/info/

# Lists in every order and with every filter
Disallow: /*?
Allow: /*?page=
Disallow: /api/*?page=
Allow: /*/*/issues?state=all$
Allow: /*/*/issues?state=all&page=
Allow: /*/*/merge-requests?state=all$
Allow: /*/*/merge-requests?state=all&page=

# Every version of every file, and what is made on request
Disallow: /*/*/archive/
Disallow: /*/*/blame/
Disallow: /*/*/blob/
Disallow: /*/*/branches
Disallow: /*/*/commit/
Disallow: /*/*/commits
Disallow: /*/*/compare
Disallow: /*/*/find/
Disallow: /*/*/raw/
Disallow: /*/*/search/
Disallow: /*/*/tree/

# Parts of issues and merge requests, forms, downloads, and what goes on
Disallow: /*/*/attachments/
Disallow: /*/*/fork$
Disallow: /*/*/issues/*/
Disallow: /*/*/issues/new
Disallow: /*/*/merge-queue
Disallow: /*/*/merge-requests/*/
Disallow: /*/*/merge-requests/*.diff$
Disallow: /*/*/merge-requests/*.patch$
Disallow: /*/*/releases/*/
Allow: /*/*/releases/tag/
Disallow: /*/*/releases/new
Disallow: /*/*/reports
Disallow: /*/*/runs
Disallow: /*/*/settings
Disallow: /*/*/sync
Disallow: /*/*/trusted-contributors
Disallow: /*/*/work-orders/
";

/// Stays as it is in the addresses of files. `*` and `$` mean something in
/// a rule.
const BRANCH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'/');

fn rules(branches: &[String]) -> String {
    if branches.is_empty() {
        return NOTHING.to_owned();
    }
    let mut text = format!("{RULES}\n# Default branches\n");
    for branch in branches {
        let branch = utf8_percent_encode(branch, BRANCH);
        for page in ["blob", "raw", "tree"] {
            let _ = writeln!(text, "Allow: /*/*/{page}/{branch}/");
        }
        let _ = writeln!(text, "Allow: /*/*/tree/{branch}$");
        // The one before is longer than the rule for all of the API.
        let _ = writeln!(text, "Disallow: /api/*/tree/{branch}$");
    }
    text
}

/// The administrator's own file, as it is now.
async fn own(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    let file = tokio::fs::File::open(path).await?;
    let mut text = Vec::new();
    file.take(MAX_BYTES).read_to_end(&mut text).await?;
    Ok(text)
}

/// If there's an error, crawlers stay away until it's gone.
async fn robots(State(state): State<AppState>) -> Result<Response, AppError> {
    let text = match &state.config.server.robots_file {
        Some(path) => own(path)
            .await
            .map_err(|e| AppError::internal(&format!("server.robots_file: {e}")))?,
        None => {
            let branches = state.services.public_default_branches(MAX_BRANCHES).await?;
            rules(&branches).into_bytes()
        }
    };
    let headers = [
        (CONTENT_TYPE, "text/plain; charset=utf-8"),
        (CACHE_CONTROL, FRESH),
    ];
    Ok((headers, text).into_response())
}

pub fn router() -> Router<AppState> {
    Router::new().route_as("/robots.txt", Access::Public, get(robots))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_public_repositories_there_is_nothing_to_find() {
        assert_eq!(rules(&[]), "User-agent: *\nDisallow: /\n");
    }

    #[test]
    fn names_of_branches_cannot_be_rules() {
        let text = rules(&["release/1.x".to_owned(), "a$b #ü".to_owned()]);
        assert!(text.contains("\nAllow: /*/*/blob/release/1.x/\n"));
        assert!(text.contains("\nAllow: /*/*/tree/a%24b%20%23%C3%BC$\n"));
    }
}
