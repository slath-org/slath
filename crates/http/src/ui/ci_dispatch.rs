// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Run workflow": a branch or tag and a workflow, then a form made of the
//! inputs that the workflow declares there.

use std::collections::BTreeMap;

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Form, Router};
use serde::Deserialize;
use slath_core::authz::{Action, Subject};
use slath_git::browse::{RefKind, list_refs};
use slath_service::ci_dispatch::{DispatchRequest, Startable};
use slath_service::{FieldError, ServiceError};
use slath_workflow::trigger::{Input, InputKind};

use super::ci_runs::TAB;
use super::repos::RepoHeader;
use super::settings::error_for;
use super::{PageCtx, render};
use crate::AppState;
use crate::auth::RequireSession;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// How many branches and tags there are to choose from, the newest first.
const MOST_REFS: usize = 500;
/// What the names of the fields for inputs start with.
const INPUT: &str = "inputs.";

/// An input as a field of the form.
struct InputField {
    /// The field's name, and its ID for links from the errors.
    field: String,
    name: String,
    hint: String,
    required: bool,
    kind: &'static str,
    options: Vec<String>,
    value: String,
}

impl InputField {
    /// With what was given before, else the default.
    fn new(input: Input, given: Option<&BTreeMap<String, String>>) -> Self {
        let field = format!("{INPUT}{}", input.name);
        let default = input.default.map(|value| value.to_text().to_string());
        let value = match given {
            Some(given) => given.get(&input.name).cloned().unwrap_or_default(),
            None => default.unwrap_or_default(),
        };
        let (kind, options) = match input.kind {
            InputKind::Text => ("text", Vec::new()),
            InputKind::Boolean => ("boolean", Vec::new()),
            InputKind::Number => ("number", Vec::new()),
            InputKind::Choice(options) => ("choice", options),
        };
        Self {
            field,
            name: input.name,
            hint: input.description.unwrap_or_default(),
            required: input.required,
            kind,
            options,
            value,
        }
    }
}

#[derive(Template)]
#[template(path = "repo/run_new.html")]
struct RunNewPage {
    ctx: PageCtx,
    header: RepoHeader,
    branches: Vec<String>,
    tags: Vec<String>,
    /// The chosen branch or tag by its full name.
    ref_name: String,
    /// Path and name of each workflow that can be started there.
    workflows: Vec<(String, String)>,
    broken: Vec<(String, String)>,
    /// The path of the chosen one; empty if there's none.
    workflow: String,
    inputs: Vec<InputField>,
    errors: Vec<FieldError>,
}

impl RunNewPage {
    fn error(&self, field: &str) -> &str {
        error_for(&self.errors, field).unwrap_or_default()
    }
}

#[derive(Deserialize, Default)]
struct Chosen {
    #[serde(default, rename = "ref")]
    ref_name: String,
    #[serde(default)]
    workflow: String,
}

/// The branch to begin with: the default one, unless it doesn't exist.
fn first_branch<'a>(branches: &'a [String], default: &'a str) -> &'a str {
    let is_whole = branches.len() < MOST_REFS;
    match branches.first() {
        Some(first) if is_whole && !branches.iter().any(|b| b == default) => first,
        _ => default,
    }
}

/// The form for what's chosen, with what was given before and what's wrong
/// with it.
async fn page(
    state: &AppState,
    ctx: PageCtx,
    subject: &Subject,
    (ns, repo): (&str, &str),
    chosen: Chosen,
    before: Option<(BTreeMap<String, String>, Vec<FieldError>)>,
) -> Result<Response, AppError> {
    let services = &state.services;
    let a = match services
        .repo_access(subject, ns, repo, Action::CiDispatch)
        .await
    {
        // Like the settings, it's only there for those who may use it.
        Err(ServiceError::Forbidden) => return Err(AppError::not_found()),
        other => other?,
    };
    if !services.may_dispatch(&a, subject) {
        return Err(AppError::not_found());
    }
    let dir = services.repo_path(a.repo.id);
    let names = async |kind| {
        let refs = list_refs(&state.runner, &dir, kind, MOST_REFS, "").await;
        let refs = refs.map_err(|e| AppError::internal(&e))?.into_iter();
        let names = refs.filter_map(|r| String::from_utf8(r.name).ok());
        Ok::<Vec<String>, AppError>(names.collect())
    };
    let (mut branches, mut tags) = tokio::try_join!(names(RefKind::Branch), names(RefKind::Tag))?;
    let ref_name = match chosen.ref_name.trim() {
        "" => format!(
            "refs/heads/{}",
            first_branch(&branches, &a.repo.default_branch)
        ),
        name => name.to_owned(),
    };
    let (given, mut errors) = match before {
        Some((given, errors)) => (Some(given), errors),
        None => (None, Vec::new()),
    };
    let found = services.startable_workflows(subject, (ns, repo), Some(&ref_name));
    let found = match found.await {
        Ok(found) => {
            // The lists end somewhere; what's chosen is always there.
            for (refs, prefix) in [(&mut branches, "refs/heads/"), (&mut tags, "refs/tags/")] {
                if let Some(name) = ref_name.strip_prefix(prefix)
                    && !refs.iter().any(|known| known == name)
                {
                    refs.insert(0, name.to_owned());
                }
            }
            found
        }
        Err(ServiceError::Invalid(wrong)) => {
            if errors.is_empty() {
                errors.extend(wrong);
            }
            Startable::default()
        }
        Err(e) => return Err(e.into()),
    };
    let mut workflows = found.workflows;
    let place = workflows.iter().position(|w| w.path == chosen.workflow);
    let names = workflows.iter().map(|w| (w.path.clone(), w.name.clone()));
    let names = names.collect();
    // The first one is shown right away.
    let shown = (!workflows.is_empty()).then(|| workflows.swap_remove(place.unwrap_or(0)));
    let (workflow, inputs) = shown.map(|w| (w.path, w.inputs)).unwrap_or_default();
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let page = RunNewPage {
        header: RepoHeader::load(state, &a, subject, TAB).await,
        branches,
        tags,
        ref_name,
        workflows: names,
        broken: found.broken,
        workflow,
        inputs: inputs
            .into_iter()
            .map(|input| InputField::new(input, given.as_ref()))
            .collect(),
        errors,
        ctx,
    };
    Ok((status, render(&page)).into_response())
}

async fn new(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): Path<(String, String)>,
    Query(chosen): Query<Chosen>,
) -> Result<Response, AppError> {
    page(&state, ctx, &s.subject, (&ns, &repo), chosen, None).await
}

async fn start(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): Path<(String, String)>,
    Form(fields): Form<Vec<(String, String)>>,
) -> Result<Response, AppError> {
    let mut chosen = Chosen::default();
    let mut inputs = BTreeMap::new();
    for (name, value) in fields {
        match name.strip_prefix(INPUT) {
            // Before a checkbox there's a hidden field for "off": the last
            // one counts.
            Some(input) => {
                inputs.insert(input.to_owned(), value);
            }
            None if name == "ref" => chosen.ref_name = value,
            None if name == "workflow" => chosen.workflow = value,
            None => {}
        }
    }
    let request = DispatchRequest {
        workflow: chosen.workflow.clone(),
        ref_name: Some(chosen.ref_name.clone()).filter(|name| !name.is_empty()),
        inputs,
    };
    let services = &state.services;
    let started = services.dispatch_workflow(&s.subject, (&ns, &repo), &request);
    match started.await {
        Ok(details) => {
            let number = details.run.number;
            Ok(Redirect::to(&format!("/{ns}/{repo}/runs/{number}")).into_response())
        }
        Err(ServiceError::Invalid(wrong)) => {
            let before = Some((request.inputs, wrong));
            page(&state, ctx, &s.subject, (&ns, &repo), chosen, before).await
        }
        Err(e) => Err(e.into()),
    }
}

pub fn router() -> Router<AppState> {
    use axum::routing::get;
    Router::new().route_as(
        "/{ns}/{repo}/runs/new",
        Access::Resource,
        get(new).post(start),
    )
}

#[cfg(test)]
mod tests {
    use super::{MOST_REFS, first_branch};

    #[test]
    fn the_form_begins_with_a_branch_that_exists() {
        let names = |count: usize| (0..count).map(|n| format!("b{n}")).collect::<Vec<_>>();
        assert_eq!(first_branch(&names(2), "b1"), "b1");
        assert_eq!(first_branch(&names(2), "main"), "b0");
        assert_eq!(first_branch(&[], "main"), "main");
        // It can be one of those that aren't listed.
        assert_eq!(first_branch(&names(MOST_REFS), "main"), "main");
    }
}
