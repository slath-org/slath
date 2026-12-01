// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! AI involvement on a merge request's and a change's page: a short panel
//! in the details column that keeps what Slath saw apart from what is
//! claimed, and the page where the disclosure is given.

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use slath_core::authz::Subject;
use slath_db::merge_requests::MergeRequest;
use slath_service::involvement::{Disclosure, DisclosureInput, Involvement};
use slath_service::repos::RepoAccess;
use slath_service::{FieldError, ServiceError};

use super::merge_requests::{TAB, mr_url, number};
use super::repos::RepoHeader;
use super::settings::error_for;
use super::{PageCtx, render};
use crate::AppState;
use crate::auth::RequireSession;
use crate::error::AppError;

/// Commits a bot brought the same way: by its push (under a work order,
/// or not), or written by Slath for it.
pub struct ObservedRow {
    pub written_by_slath: bool,
    pub bot: String,
    /// The work order's number and page.
    pub order: Option<(i32, String)>,
    /// "2 of 3 commits"; empty for a single commit's range.
    pub count: String,
}

/// Commits with the same claiming trailer.
pub struct TrailerRow {
    pub key: &'static str,
    /// The agent's name for a known co-author, else the value.
    pub text: String,
    /// The value as a link to another site; never fetched.
    pub url: Option<String>,
    /// "2 commits"; empty for a single commit's range.
    pub count: String,
}

/// The panel. Only what applies has a line.
pub struct Panel {
    pub observed: Vec<ObservedRow>,
    /// "1 context record", when some are bound.
    pub context: Option<String>,
    /// The disclosure in words, and who gave it.
    pub disclosure: Option<(String, Option<String>)>,
    pub trailers: Vec<TrailerRow>,
    /// The repository requires the disclosure and it isn't given.
    pub missing: bool,
    /// For those who may give the disclosure: its page and the link's text.
    pub disclose: Option<(String, &'static str)>,
    pub incomplete: Vec<String>,
}

impl Panel {
    /// Whether there's nothing observed or claimed to show.
    pub fn empty(&self) -> bool {
        self.observed.is_empty()
            && self.context.is_none()
            && self.disclosure.is_none()
            && self.trailers.is_empty()
    }
}

fn commits(n: usize) -> String {
    if n == 1 {
        "1 commit".to_owned()
    } else {
        format!("{n} commits")
    }
}

/// A disclosure in words: "Code generated, tests assisted", or "No AI
/// used" when every area says none.
#[must_use]
pub fn in_words(d: &Disclosure) -> String {
    let parts: Vec<String> = d
        .levels()
        .iter()
        .filter(|(_, l)| *l != "none")
        .map(|(area, l)| format!("{area} {l}"))
        .collect();
    if parts.is_empty() {
        return "No AI used".to_owned();
    }
    let text = parts.join(", ");
    let mut c = text.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or(text)
}

/// The panel for `inv` of merge request `m`: for its page (`whole`), with
/// the disclosure, or for one change's, without it. `None` when there's
/// nothing to show and nothing to do.
pub fn panel(
    (ns, repo): (&str, &str),
    m: &MergeRequest,
    inv: Involvement,
    whole: bool,
    may_disclose: bool,
) -> Option<Panel> {
    let total = inv.commits_total;
    let of = |k: usize| {
        if total <= 1 {
            String::new()
        } else {
            format!("{k} of {total} commits")
        }
    };
    let mut observed: Vec<(ObservedRow, usize)> = Vec::new();
    for c in &inv.observed.commits {
        let order = c.order.filter(|_| !c.written_by_slath);
        match observed.iter_mut().find(|(r, _)| {
            r.bot == c.bot
                && r.written_by_slath == c.written_by_slath
                && r.order.as_ref().map(|o| o.0) == order
        }) {
            Some((_, k)) => *k += 1,
            None => observed.push((
                ObservedRow {
                    written_by_slath: c.written_by_slath,
                    bot: c.bot.clone(),
                    order: order.map(|n| (n, format!("/{ns}/{repo}/work-orders/{n}"))),
                    count: String::new(),
                },
                1,
            )),
        }
    }
    let observed = observed
        .into_iter()
        .map(|(mut r, k)| {
            r.count = of(k);
            r
        })
        .collect();
    let mut trailers: Vec<(TrailerRow, usize)> = Vec::new();
    for t in &inv.claimed.trailers {
        let text = t.agent.map_or_else(|| t.value.clone(), str::to_owned);
        match trailers
            .iter_mut()
            .find(|(r, _)| r.key == t.key && r.text == text)
        {
            Some((_, k)) => *k += 1,
            None => trailers.push((
                TrailerRow {
                    key: t.key,
                    text,
                    url: t.url.clone(),
                    count: String::new(),
                },
                1,
            )),
        }
    }
    let trailers = trailers
        .into_iter()
        .map(|(mut r, k)| {
            r.count = if total <= 1 {
                String::new()
            } else {
                commits(k)
            };
            r
        })
        .collect();
    let context = match inv.observed.context_records {
        0 => None,
        1 => Some("1 context record".to_owned()),
        n => Some(format!("{n} context records")),
    };
    let given = inv.claimed.disclosure.is_some();
    let p = Panel {
        observed,
        context,
        disclosure: inv.claimed.disclosure.as_ref().filter(|_| whole).map(|d| {
            let mut text = in_words(d);
            if let Some(t) = &d.tools {
                text.push_str(" · ");
                text.push_str(t);
            }
            (text, d.author.clone())
        }),
        trailers,
        missing: whole && inv.disclosure_required && !given,
        disclose: (whole && may_disclose && m.state == "open").then(|| {
            (
                mr_url(ns, repo, m.number, "/disclosure"),
                if given {
                    "Change the disclosure"
                } else {
                    "Disclose AI involvement"
                },
            )
        }),
        incomplete: inv.incomplete,
    };
    (!p.empty() || p.missing || p.disclose.is_some()).then_some(p)
}

/// The panel of `m`'s page, or of its change version `commit`'s.
pub async fn load(
    state: &AppState,
    subject: &Subject,
    a: &RepoAccess,
    m: &MergeRequest,
    commit: Option<&str>,
) -> Result<Option<Panel>, AppError> {
    let (ns, repo) = (a.repo.namespace.as_str(), a.repo.name.as_str());
    let inv = state
        .services
        .mr_involvement(subject, (ns, repo, m.number), commit)
        .await?;
    let may = state.services.may_disclose(subject, a, m);
    Ok(panel((ns, repo), m, inv, commit.is_none(), may))
}

#[derive(Template)]
#[template(path = "repo/mr_disclosure.html")]
struct DisclosurePage {
    ctx: PageCtx,
    header: RepoHeader,
    number: i32,
    action: String,
    back: String,
    areas: Vec<Area>,
    tools: String,
    errors: Vec<FieldError>,
}

impl DisclosurePage {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }
}

/// The levels to choose from, with their labels.
const LEVELS: [(&str, &str); 3] = [
    ("none", "None"),
    ("assisted", "Assisted"),
    ("generated", "Generated"),
];

/// One area's question: its key, label, hint, and the levels with the
/// chosen one checked.
struct Area {
    key: &'static str,
    label: &'static str,
    hint: &'static str,
    options: Vec<(&'static str, &'static str, bool)>,
}

fn areas(levels: [String; 4]) -> Vec<Area> {
    let [code, tests, docs, review] = levels;
    let review_hint = "Whether AI helped review it, for example an agent's review comments.";
    [
        ("code", "Code", "", code),
        ("tests", "Tests", "", tests),
        ("docs", "Documentation", "", docs),
        ("review", "Review", review_hint, review),
    ]
    .into_iter()
    .map(|(key, label, hint, chosen)| Area {
        key,
        label,
        hint,
        options: LEVELS
            .iter()
            .map(|(v, text)| (*v, *text, *v == chosen))
            .collect(),
    })
    .collect()
}

async fn page(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, n)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let (a, m) = state
        .services
        .mr(&s.subject, &ns, &repo, number(&n)?)
        .await?;
    if !state.services.may_disclose(&s.subject, &a, &m) {
        return Err(AppError::forbidden());
    }
    let d = state
        .services
        .mr_involvement(&s.subject, (&ns, &repo, m.number), None)
        .await?
        .claimed
        .disclosure;
    let level = |f: fn(&Disclosure) -> &String| {
        d.as_ref()
            .map_or_else(|| "none".to_owned(), |d| f(d).clone())
    };
    Ok(render(&DisclosurePage {
        header: RepoHeader::load(&state, &a, &s.subject, TAB).await,
        number: m.number,
        action: mr_url(&ns, &repo, m.number, "/disclosure"),
        back: mr_url(&ns, &repo, m.number, "#ai-involvement"),
        areas: areas([
            level(|d| &d.code),
            level(|d| &d.tests),
            level(|d| &d.docs),
            level(|d| &d.review),
        ]),
        tools: d.and_then(|d| d.tools).unwrap_or_default(),
        errors: Vec::new(),
        ctx,
    }))
}

#[derive(Deserialize)]
struct DisclosureForm {
    #[serde(default)]
    code: String,
    #[serde(default)]
    tests: String,
    #[serde(default)]
    docs: String,
    #[serde(default)]
    review: String,
    #[serde(default)]
    tools: String,
}

async fn save(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, n)): Path<(String, String, String)>,
    Form(f): Form<DisclosureForm>,
) -> Result<Response, AppError> {
    let n = number(&n)?;
    let input = DisclosureInput {
        code: f.code.clone(),
        tests: f.tests.clone(),
        docs: f.docs.clone(),
        review: f.review.clone(),
        tools: Some(f.tools.clone()),
    };
    match state
        .services
        .disclose_ai(&s.subject, (&ns, &repo, n), &input)
        .await
    {
        Ok(_) => Ok(
            Redirect::to(&mr_url(&ns, &repo, n, "?status=disclosed#ai-involvement"))
                .into_response(),
        ),
        Err(ServiceError::Invalid(errors)) => {
            let (a, _) = state.services.mr(&s.subject, &ns, &repo, n).await?;
            let mut res = render(&DisclosurePage {
                header: RepoHeader::load(&state, &a, &s.subject, TAB).await,
                number: n,
                action: mr_url(&ns, &repo, n, "/disclosure"),
                back: mr_url(&ns, &repo, n, "#ai-involvement"),
                areas: areas([f.code, f.tests, f.docs, f.review]),
                tools: f.tools,
                errors,
                ctx,
            });
            *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
            Ok(res)
        }
        Err(e) => Err(e.into()),
    }
}

pub fn router() -> axum::Router<AppState> {
    use crate::routes::{Access, RouteExt};
    axum::Router::new().route_as(
        "/{ns}/{repo}/merge-requests/{n}/disclosure",
        Access::Resource,
        axum::routing::get(page).post(save),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(code: &str, tests: &str) -> Disclosure {
        Disclosure {
            code: code.into(),
            tests: tests.into(),
            docs: "none".into(),
            review: "none".into(),
            tools: None,
            author: None,
            origin: "writer".into(),
            at: time::OffsetDateTime::UNIX_EPOCH,
        }
    }

    #[test]
    fn disclosures_read_as_words() {
        assert_eq!(in_words(&d("none", "none")), "No AI used");
        assert_eq!(
            in_words(&d("generated", "assisted")),
            "Code generated, tests assisted"
        );
        assert_eq!(in_words(&d("none", "assisted")), "Tests assisted");
    }
}
