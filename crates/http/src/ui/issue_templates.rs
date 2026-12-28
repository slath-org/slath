// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The ways to begin an issue: a template, a blank one, or somewhere else.

use askama::Template;
use slath_core::authz::Subject;
use slath_service::repos::RepoAccess;
use slath_service::templates::{IssueTemplate, LinkTo, MERGE_REQUEST, Mistake, Templates};

use super::PageCtx;
use super::issues::{NewQuery, enc};
use super::repos::RepoHeader;
use crate::AppState;
use crate::error::AppError;

/// What `?template=` says for an issue without one. No file is named so.
const BLANK: &str = "";

pub(super) struct Choice {
    name: String,
    about: String,
    href: String,
    is_external: bool,
}

/// What's wrong with a template, and where.
pub(super) struct MistakeRow {
    pub(crate) at: String,
    pub(crate) href: String,
    /// Parts of the message, and whether each is a word of the file.
    pub(crate) message: Vec<(bool, String)>,
    pub(crate) is_fatal: bool,
}

/// Takes a text apart at its backticks.
fn quoted(text: &str) -> Vec<(bool, String)> {
    let parts = text.split('`').enumerate();
    let parts = parts.map(|(n, part)| (n % 2 == 1, part.to_owned()));
    parts.collect()
}

/// What's wrong with the templates, for those who can push.
pub(super) async fn mistakes(
    state: &AppState,
    subject: &Subject,
    a: &RepoAccess,
    found: &Templates,
) -> Result<Vec<MistakeRow>, AppError> {
    let mistakes = state.services.template_mistakes(subject, a, found);
    let row = |mistake: Mistake| MistakeRow {
        href: mistake.href(&a.repo),
        at: match mistake.line {
            Some(line) => format!("{}:{line}", mistake.file),
            None => mistake.file,
        },
        message: quoted(&mistake.message),
        is_fatal: mistake.is_fatal,
    };
    Ok(mistakes.await?.into_iter().map(row).collect())
}

/// Those of the template for merge requests.
pub(super) async fn mistakes_for_merge_requests(
    state: &AppState,
    subject: &Subject,
    a: &RepoAccess,
) -> Result<Vec<MistakeRow>, AppError> {
    let found = state.services.templates(a).await?;
    let mut all = mistakes(state, subject, a, &found).await?;
    all.retain(|row| row.at == MERGE_REQUEST);
    Ok(all)
}

/// The list of all ways, if there's more than one.
#[derive(Template)]
#[template(path = "repo/issue_choose.html")]
pub(super) struct ChoosePage {
    pub ctx: PageCtx,
    pub header: RepoHeader,
    pub choices: Vec<Choice>,
    /// Security problems can be reported privately.
    pub private_reports: bool,
    pub mistakes: Vec<MistakeRow>,
}

/// How an issue begins that was asked for with this query.
pub(super) enum Beginning<'a> {
    Choose(Vec<Choice>),
    With(&'a IssueTemplate),
    Blank,
}

pub(super) fn beginning<'a>(a: &RepoAccess, found: &'a Templates, q: &NewQuery) -> Beginning<'a> {
    let asked = q.template.as_deref();
    if let Some(template) = asked.and_then(|id| found.issue(id)) {
        return Beginning::With(template);
    }
    if asked == Some(BLANK) && found.offers_blank() {
        return Beginning::Blank;
    }
    let choices = choices(a, found, q);
    match (choices.len(), found.issues.as_slice()) {
        (1, [only]) => Beginning::With(only),
        (0 | 1, _) => Beginning::Blank,
        _ => Beginning::Choose(choices),
    }
}

fn choices(a: &RepoAccess, found: &Templates, q: &NewQuery) -> Vec<Choice> {
    let begin = |id: &str| {
        let (ns, repo) = (&a.repo.namespace, &a.repo.name);
        let mut href = format!("/{ns}/{repo}/issues/new?template={}", enc(id));
        if !q.project.is_empty() {
            href += &format!("&project={}", enc(&q.project));
        }
        if let Some(number) = q.merge_request {
            href += &format!("&merge_request={number}");
        }
        href
    };
    let of_template = |template: &IssueTemplate| Choice {
        name: template.name.clone(),
        about: template.about.clone(),
        href: begin(&template.id),
        is_external: false,
    };
    let mut choices: Vec<_> = found.issues.iter().map(of_template).collect();
    if found.offers_blank() {
        choices.push(Choice {
            name: "Blank issue".to_owned(),
            about: String::new(),
            href: begin(BLANK),
            is_external: false,
        });
    }
    choices.extend(found.config.links.iter().map(|link| Choice {
        name: link.name.clone(),
        about: link.about.clone(),
        href: link.to.href(&a.repo),
        is_external: matches!(link.to, LinkTo::Address(_)),
    }));
    choices
}
