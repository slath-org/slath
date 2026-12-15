// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings → Tags: who may create the tags matching a pattern and who may
//! move or delete them (repository administrators).

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Form, Router};
use serde::Deserialize;
use slath_core::authz::{Action, Subject};
use slath_service::repos::RepoAccess;
use slath_service::tag_rules::{TagRuleInput, TagRuleView};
use slath_service::{FieldError, ServiceError};

use super::settings::error_for;
use super::{PageCtx, render};
use crate::AppState;
use crate::auth::{MaybeSession, RequireSession};
use crate::error::AppError;
use crate::routes::{Access, RouteExt};
use crate::ui::repos::RepoHeader;

/// A rule as the table shows it.
struct Row {
    id: String,
    pattern: String,
    create_role: String,
    change_role: String,
    teams: Vec<String>,
    /// Who may create, in words.
    create_words: String,
    /// Who may move or delete, in words.
    change_words: String,
}

/// Who `min` and the teams let do something, in words.
fn who(min: &str, teams: &[String]) -> String {
    let mut s = match min {
        "nobody" => return "Nobody".to_owned(),
        "admin" => "Admins".to_owned(),
        "maintain" => "Maintainers and admins".to_owned(),
        _ => "Anyone who can push".to_owned(),
    };
    if !teams.is_empty() && min != "write" {
        s.push_str(", and members of ");
        s.push_str(&teams.join(", "));
    }
    s
}

impl From<TagRuleView> for Row {
    fn from(v: TagRuleView) -> Self {
        Self {
            id: v.rule.id.to_string(),
            create_words: who(&v.rule.create_role, &v.teams),
            change_words: who(&v.rule.change_role, &v.teams),
            pattern: v.rule.pattern,
            create_role: v.rule.create_role,
            change_role: v.rule.change_role,
            teams: v.teams,
        }
    }
}

/// What the form shows.
struct Values {
    /// Changing a saved rule (its pattern is the form's).
    editing: bool,
    pattern: String,
    create_role: String,
    change_role: String,
    teams: String,
}

impl Default for Values {
    fn default() -> Self {
        Self {
            editing: false,
            pattern: String::new(),
            create_role: "write".to_owned(),
            change_role: "maintain".to_owned(),
            teams: String::new(),
        }
    }
}

#[derive(Template)]
#[template(path = "repo/settings_tags.html")]
struct TagsSettings<'a> {
    ctx: PageCtx,
    header: RepoHeader,
    rules: Vec<Row>,
    /// The repository belongs to an organization, so rules can name teams.
    org: bool,
    message: Option<&'a str>,
    errors: Vec<FieldError>,
    form: Values,
}

impl TagsSettings<'_> {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }
}

#[derive(Deserialize, Default)]
struct TagsQuery {
    status: Option<String>,
    edit: Option<String>,
}

fn status_message(s: Option<&str>) -> Option<&'static str> {
    Some(match s? {
        "saved" => "Tag rule saved.",
        "removed" => "Tag rule removed.",
        _ => return None,
    })
}

/// Settings pages exist only for administrators; others get "not found".
async fn settings_access(
    state: &AppState,
    subject: &Subject,
    ns: &str,
    repo: &str,
) -> Result<RepoAccess, AppError> {
    match state
        .services
        .repo_access(subject, ns, repo, Action::ProtectionManage)
        .await
    {
        Err(ServiceError::Forbidden) => Err(AppError::not_found()),
        other => Ok(other?),
    }
}

/// The form's state: a saved rule to change (by ID), or what was sent.
enum FormState<'a> {
    Edit(Option<&'a str>),
    Sent(Values),
}

async fn page(
    state: &AppState,
    ctx: PageCtx,
    subject: &Subject,
    a: &RepoAccess,
    message: Option<&str>,
    errors: Vec<FieldError>,
    form: FormState<'_>,
) -> Result<Response, AppError> {
    let views = state
        .services
        .tag_rules(subject, &a.repo.namespace, &a.repo.name)
        .await?;
    let form = match form {
        FormState::Sent(v) => v,
        FormState::Edit(edit) => views
            .iter()
            .find(|v| edit.is_some_and(|e| v.rule.id.to_string() == e))
            .map(|v| Values {
                editing: true,
                pattern: v.rule.pattern.clone(),
                create_role: v.rule.create_role.clone(),
                change_role: v.rule.change_role.clone(),
                teams: v.teams.join(", "),
            })
            .unwrap_or_default(),
    };
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let mut res = render(&TagsSettings {
        header: RepoHeader::load(state, a, subject, "settings").await,
        ctx,
        rules: views.into_iter().map(Into::into).collect(),
        org: a.repo.namespace_kind == "org",
        message,
        errors,
        form,
    });
    *res.status_mut() = status;
    Ok(res)
}

async fn tags_page(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path((ns, repo)): Path<(String, String)>,
    Query(q): Query<TagsQuery>,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let a = settings_access(&state, &subject, &ns, &repo).await?;
    page(
        &state,
        ctx,
        &subject,
        &a,
        status_message(q.status.as_deref()),
        Vec::new(),
        FormState::Edit(q.edit.as_deref()),
    )
    .await
}

#[derive(Deserialize)]
struct RuleForm {
    #[serde(default)]
    pattern: String,
    #[serde(default)]
    create_role: String,
    #[serde(default)]
    change_role: String,
    #[serde(default)]
    teams: String,
}

async fn save_rule(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): Path<(String, String)>,
    Form(f): Form<RuleForm>,
) -> Result<Response, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    let input = TagRuleInput {
        pattern: f.pattern.clone(),
        create_role: f.create_role.clone(),
        change_role: f.change_role.clone(),
        teams: f
            .teams
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
            .collect(),
    };
    match state
        .services
        .set_tag_rule(&s.subject, &a.repo.namespace, &a.repo.name, input)
        .await
    {
        Ok(_) => Ok(Redirect::to(&format!(
            "/{}/{}/settings/tags?status=saved",
            a.repo.namespace, a.repo.name
        ))
        .into_response()),
        Err(ServiceError::Invalid(errors)) => {
            let sent = Values {
                editing: false,
                pattern: f.pattern,
                create_role: f.create_role,
                change_role: f.change_role,
                teams: f.teams,
            };
            page(
                &state,
                ctx,
                &s.subject,
                &a,
                None,
                errors,
                FormState::Sent(sent),
            )
            .await
        }
        Err(e) => Err(e.into()),
    }
}

async fn delete_rule(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, id)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    let id = id.parse().map_err(|_| AppError::not_found())?;
    state
        .services
        .delete_tag_rule(&s.subject, &a.repo.namespace, &a.repo.name, id)
        .await?;
    Ok(Redirect::to(&format!(
        "/{}/{}/settings/tags?status=removed",
        a.repo.namespace, a.repo.name
    ))
    .into_response())
}

pub fn router() -> Router<AppState> {
    use axum::routing::{get, post};
    Router::new()
        .route_as(
            "/{ns}/{repo}/settings/tags",
            Access::Resource,
            get(tags_page).post(save_rule),
        )
        .route_as(
            "/{ns}/{repo}/settings/tags/{id}/delete",
            Access::Resource,
            post(delete_rule),
        )
}
