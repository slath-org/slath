// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What admins set up for CI: runners, when runs start, secrets, and
//! variables. A repository and an organization have one page for it; the
//! instance only has runners.
//!
//! Every change asks for the password again if that was too long ago: jobs
//! hand secrets to runners, so whoever adds one can read them.

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;
use slath_core::Secret;
use slath_core::authz::{Action, Subject};
use slath_core::ids::OrgId;
use slath_db::ci_settings::{Change, Settings};
use slath_db::ci_values::{SecretInfo, SecretRepos, Variable};
use slath_db::orgs::NamespaceKind;
use slath_db::runners::Listed;
use slath_service::ci_files::Stored;
use slath_service::ci_values::{SecretChange, ValueOwner};
use slath_service::repos::RepoAccess;
use slath_service::runners::{Registration, RunnerChange, RunnerScope};
use slath_service::{FieldError, ServiceError};

use super::ci_artifacts::size;
use super::repos::RepoHeader;
use super::settings::error_for;
use super::{PageCtx, Time, render};
use crate::AppState;
use crate::auth::{MaybeSession, Sudo};
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// Whose CI a page is about.
enum Place {
    Repo(Box<RepoAccess>),
    Org { name: String, id: OrgId },
    Instance,
}

impl Place {
    fn runners(&self) -> RunnerScope<'_> {
        match self {
            Self::Repo(a) => RunnerScope::Repo(&a.repo.namespace, &a.repo.name),
            Self::Org { id, .. } => RunnerScope::Org(*id),
            Self::Instance => RunnerScope::Instance,
        }
    }

    /// The name of the organization, if it's one.
    fn org(&self) -> &str {
        match self {
            Self::Org { name, .. } => name,
            _ => "",
        }
    }

    fn values(&self) -> Option<ValueOwner<'_>> {
        match self {
            Self::Repo(a) => Some(ValueOwner::Repo(&a.repo.namespace, &a.repo.name)),
            Self::Org { id, .. } => Some(ValueOwner::Org(*id)),
            Self::Instance => None,
        }
    }

    fn base(&self) -> String {
        match self {
            Self::Repo(a) => format!("/{}/{}/settings/ci", a.repo.namespace, a.repo.name),
            Self::Org { name, .. } => format!("/{name}/-/ci"),
            Self::Instance => "/-/admin/ci".to_owned(),
        }
    }

    const fn word(&self) -> &'static str {
        match self {
            Self::Repo(_) => "repository",
            Self::Org { .. } => "organization",
            Self::Instance => "instance",
        }
    }
}

/// These pages exist only for those who can change something there.
async fn repo_place(
    state: &AppState,
    s: &Subject,
    (ns, repo): (&str, &str),
) -> Result<Place, AppError> {
    let action = Action::RepoSettings;
    match state.services.repo_access(s, ns, repo, action).await {
        Err(ServiceError::Forbidden) => Err(AppError::not_found()),
        other => Ok(Place::Repo(Box::new(other?))),
    }
}

async fn org_place(state: &AppState, s: &Subject, org: &str) -> Result<Place, AppError> {
    let Some((name, NamespaceKind::Org(id))) = state.services.resolve_namespace(org).await? else {
        return Err(AppError::not_found());
    };
    match state.services.ci_value_owner(s, ValueOwner::Org(id)).await {
        Err(ServiceError::Forbidden) => Err(AppError::not_found()),
        Err(e) => Err(e.into()),
        Ok(_) => Ok(Place::Org { name, id }),
    }
}

struct RunnerRow {
    id: String,
    name: String,
    labels: Vec<String>,
    system: String,
    /// The names of a tone and an icon, and the state in words.
    state: (&'static str, &'static str, String),
    seen: Option<Time>,
    version: String,
    is_outdated: bool,
    /// Its jobs run in containers, so it may get code from outside.
    is_apart: bool,
    is_ephemeral: bool,
    accepts_external: bool,
    is_disabled: bool,
}

impl RunnerRow {
    fn new(state: &AppState, listed: Listed) -> Self {
        let is_online = state.services.is_online(&listed.runner);
        let r = listed.runner;
        let shown = match listed.running_jobs {
            _ if r.is_disabled => ("unknown", "circle-dashed", "Gets no jobs".to_owned()),
            _ if !is_online => ("blocking", "circle-x", "Offline".to_owned()),
            0 => ("done", "circle-check", "Ready".to_owned()),
            1 => ("waiting", "activity", "Running 1 job".to_owned()),
            n => ("waiting", "activity", format!("Running {n} jobs")),
        };
        Self {
            id: r.id.to_string(),
            name: r.name,
            labels: r.labels,
            system: format!("{} {}", r.os, r.arch),
            state: shown,
            seen: r.last_seen_at.filter(|_| !is_online).map(Into::into),
            is_outdated: slath_service::updates::is_outdated(&r.version),
            version: r.version,
            is_apart: r.mode != "host",
            is_ephemeral: r.is_ephemeral,
            accepts_external: r.accepts_external,
            is_disabled: r.is_disabled,
        }
    }
}

/// What registers a runner, shown once.
struct NewRunner {
    command: String,
    expires: Time,
}

struct SecretRow {
    name: String,
    /// Which repositories get it, in words; empty if it's a repository's own.
    repos: String,
    updated: Time,
}

/// The repositories of an organization to choose from for a secret.
struct RepoPicker {
    is_all: bool,
    repos: Vec<RepoChoice>,
    /// There are more than a secret can be for.
    has_more: bool,
}

struct RepoChoice {
    name: String,
    is_chosen: bool,
}

impl RepoPicker {
    /// `None` if the secrets here aren't an organization's.
    async fn load(
        state: &AppState,
        s: &Subject,
        place: &Place,
        repos: Option<&SecretRepos>,
    ) -> Result<Option<Self>, AppError> {
        let Place::Org { id, .. } = place else {
            return Ok(None);
        };
        let chosen = match repos {
            Some(SecretRepos::Chosen(names)) => names.as_slice(),
            _ => &[],
        };
        let (names, has_more) = state.services.repos_for_ci_secret(s, *id, chosen).await?;
        let is_chosen = |name: &String| chosen.iter().any(|c| c.eq_ignore_ascii_case(name));
        let repos_shown = names.into_iter().map(|name| RepoChoice {
            is_chosen: is_chosen(&name),
            name,
        });
        Ok(Some(Self {
            is_all: repos == Some(&SecretRepos::All),
            repos: repos_shown.collect(),
            has_more,
        }))
    }
}

struct VariableRow {
    name: String,
    value: String,
    is_external: bool,
    updated: Time,
}

/// A form for a secret or a variable as it was sent, with what's wrong. The
/// value of a secret never comes back.
#[derive(Default)]
struct ValueForm {
    name: String,
    value: String,
    is_external: bool,
    repos: Option<SecretRepos>,
    errors: Vec<FieldError>,
}

impl ValueForm {
    fn error(&self, field: &str) -> &str {
        error_for(&self.errors, field).unwrap_or_default()
    }
}

struct Values {
    secrets: Vec<SecretRow>,
    variables: Vec<VariableRow>,
}

/// What jobs have left of one kind.
struct StorageRow {
    name: &'static str,
    icon: &'static str,
    used: String,
    most: String,
    percent: i64,
    /// What goes when there's no more room.
    note: &'static str,
    can_delete: bool,
}

impl StorageRow {
    /// None of what isn't there.
    fn all((artifacts, caches): (Stored, Stored)) -> Vec<Self> {
        let row = |stored: Stored, name, icon, note| Self {
            name,
            icon,
            used: size(stored.bytes),
            most: size(stored.most),
            // Something is never shown as nothing.
            percent: (stored.bytes.saturating_mul(100) / stored.most.max(1)).clamp(1, 100),
            note,
            can_delete: name == "Caches",
        };
        let artifacts = (
            artifacts,
            "Artifacts",
            "package",
            "If it's full, the oldest go first",
        );
        let caches = (
            caches,
            "Caches",
            "database",
            "If it's full, the least used go first",
        );
        let all = [artifacts, caches].into_iter();
        all.filter(|(stored, ..)| stored.count > 0)
            .map(|(stored, name, icon, note)| row(stored, name, icon, note))
            .collect()
    }
}

/// What came of a form.
#[derive(Default)]
struct Outcome {
    message: Option<&'static str>,
    errors: Vec<FieldError>,
    registration: Option<Registration>,
    secret: ValueForm,
    variable: ValueForm,
}

struct CiView {
    base: String,
    /// `repository`, `organization`, or `instance`.
    what: &'static str,
    /// The repository belongs to an organization, which may have runners.
    has_org: bool,
    /// The instance runs workflows at all.
    is_enabled: bool,
    runners: Vec<RunnerRow>,
    new_runner: Option<NewRunner>,
    rules: Option<Settings>,
    values: Option<Values>,
    storage: Vec<StorageRow>,
    message: Option<&'static str>,
    errors: Vec<FieldError>,
    secret: ValueForm,
    picker: Option<RepoPicker>,
    variable: ValueForm,
}

#[derive(Template)]
#[template(path = "repo/settings_ci.html")]
struct RepoCi {
    ctx: PageCtx,
    header: RepoHeader,
    v: CiView,
}

#[derive(Template)]
#[template(path = "org_ci.html")]
struct OrgCi {
    ctx: PageCtx,
    org: String,
    v: CiView,
}

#[derive(Template)]
#[template(path = "org_ci_secret.html")]
struct OrgCiSecret {
    ctx: PageCtx,
    org: String,
    base: String,
    name: String,
    updated: Time,
    picker: RepoPicker,
    form: ValueForm,
}

#[derive(Template)]
#[template(path = "admin/ci.html")]
struct InstanceCi {
    ctx: PageCtx,
    section: &'static str,
    v: CiView,
}

async fn view(
    state: &AppState,
    s: &Subject,
    place: &Place,
    outcome: Outcome,
) -> Result<CiView, AppError> {
    let services = &state.services;
    let runners = services.ci_runners(s, place.runners()).await?;
    let runners = runners.into_iter();
    let values = match place.values() {
        Some(owner) => Some(Values {
            secrets: secret_rows(services.ci_secrets(s, owner).await?),
            variables: variable_rows(services.ci_variables(s, owner).await?),
        }),
        None => None,
    };
    let rules = match place {
        Place::Repo(a) => Some(
            services
                .ci_settings(s, &a.repo.namespace, &a.repo.name)
                .await?,
        ),
        _ => None,
    };
    let storage = match place {
        Place::Repo(a) => {
            let stored = services.ci_storage(s, (&a.repo.namespace, &a.repo.name));
            StorageRow::all(stored.await?)
        }
        _ => Vec::new(),
    };
    let picker = RepoPicker::load(state, s, place, outcome.secret.repos.as_ref()).await?;
    let new_runner = outcome.registration.map(|new| NewRunner {
        command: format!(
            "slath-runner register {} --token {}",
            state.config.server.public_url.origin(),
            new.token.expose()
        ),
        expires: new.expires_at.into(),
    });
    Ok(CiView {
        base: place.base(),
        what: place.word(),
        has_org: matches!(place, Place::Repo(a) if a.repo.namespace_kind == "org"),
        is_enabled: state.config.ci.enabled,
        runners: runners.map(|r| RunnerRow::new(state, r)).collect(),
        new_runner,
        rules,
        values,
        storage,
        message: outcome.message,
        errors: outcome.errors,
        secret: outcome.secret,
        picker,
        variable: outcome.variable,
    })
}

fn secret_rows(secrets: Vec<SecretInfo>) -> Vec<SecretRow> {
    let rows = secrets.into_iter().map(|secret| SecretRow {
        name: secret.name,
        repos: match secret.repos {
            None => String::new(),
            Some(SecretRepos::All) => "All repositories".to_owned(),
            Some(SecretRepos::Chosen(names)) => match names.len() {
                0 => "No repository".to_owned(),
                1 => "1 repository".to_owned(),
                n => format!("{n} repositories"),
            },
        },
        updated: secret.updated_at.into(),
    });
    rows.collect()
}

fn variable_rows(variables: Vec<Variable>) -> Vec<VariableRow> {
    let rows = variables.into_iter().map(|variable| VariableRow {
        name: variable.name,
        value: variable.value,
        is_external: variable.expose_to_external,
        updated: variable.updated_at.into(),
    });
    rows.collect()
}

async fn page(
    state: &AppState,
    ctx: PageCtx,
    s: &Subject,
    place: Place,
    outcome: Outcome,
) -> Result<Response, AppError> {
    let has_token = outcome.registration.is_some();
    let v = view(state, s, &place, outcome).await?;
    let is_wrong = [&v.errors, &v.secret.errors, &v.variable.errors];
    let is_wrong = is_wrong.iter().any(|errors| !errors.is_empty());
    let mut res = match place {
        Place::Repo(a) => {
            let header = RepoHeader::load(state, &a, s, "settings").await;
            render(&RepoCi { ctx, header, v })
        }
        Place::Org { name, .. } => render(&OrgCi { ctx, org: name, v }),
        Place::Instance => {
            let section = "ci";
            render(&InstanceCi { ctx, section, v })
        }
    };
    if is_wrong {
        *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
    }
    if has_token {
        let no_store = HeaderValue::from_static("no-store");
        res.headers_mut().insert(header::CACHE_CONTROL, no_store);
    }
    Ok(res)
}

#[derive(Deserialize)]
struct Told {
    status: Option<String>,
}

fn message(status: Option<&str>) -> Option<&'static str> {
    Some(match status? {
        "runner" => "Runner changed.",
        "runner-deleted" => "Runner deleted. It's locked out.",
        "rules" => "Rules saved.",
        "secret" => "Secret saved.",
        "secret-deleted" => "Secret deleted.",
        "variable" => "Variable saved.",
        "variable-deleted" => "Variable deleted.",
        "caches-deleted" => "Caches deleted. Later runs save new ones.",
        _ => return None,
    })
}

async fn show(
    state: &AppState,
    ctx: PageCtx,
    s: &Subject,
    place: Place,
    told: &Told,
) -> Result<Response, AppError> {
    let outcome = Outcome {
        message: message(told.status.as_deref()),
        ..Outcome::default()
    };
    page(state, ctx, s, place, outcome).await
}

fn back(place: &Place, status: &str) -> Response {
    Redirect::to(&format!("{}?status={status}", place.base())).into_response()
}

async fn add_runner(
    state: &AppState,
    ctx: PageCtx,
    s: &Subject,
    place: Place,
) -> Result<Response, AppError> {
    let new = state
        .services
        .create_runner_registration(s, place.runners());
    let outcome = Outcome {
        registration: Some(new.await?),
        ..Outcome::default()
    };
    page(state, ctx, s, place, outcome).await
}

/// One button of a runner's menu.
#[derive(Deserialize)]
struct RunnerForm {
    #[serde(rename = "do", default)]
    what: String,
}

async fn change_runner(
    state: &AppState,
    ctx: PageCtx,
    s: &Subject,
    (place, id): (Place, &str),
    form: &RunnerForm,
) -> Result<Response, AppError> {
    let id = id.parse().map_err(|_| AppError::not_found())?;
    let services = &state.services;
    let mut change = RunnerChange::default();
    match form.what.as_str() {
        "disable" => change.is_disabled = Some(true),
        "enable" => change.is_disabled = Some(false),
        "accept" => change.accepts_external = Some(true),
        "refuse" => change.accepts_external = Some(false),
        "delete" => {
            services.delete_ci_runner(s, place.runners(), id).await?;
            return Ok(back(&place, "runner-deleted"));
        }
        _ => return Err(AppError::bad_request("There's nothing like that to do.")),
    }
    let changed = services.update_ci_runner(s, place.runners(), id, change);
    match changed.await {
        Ok(_) => Ok(back(&place, "runner")),
        Err(ServiceError::Invalid(errors)) => {
            let outcome = Outcome {
                errors,
                ..Outcome::default()
            };
            page(state, ctx, s, place, outcome).await
        }
        Err(e) => Err(e.into()),
    }
}

#[derive(Deserialize)]
struct RulesForm {
    github: Option<String>,
    bots: Option<String>,
    #[serde(default)]
    auto_approve: String,
}

async fn save_rules(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path((ns, repo)): Path<(String, String)>,
    Form(form): Form<RulesForm>,
) -> Result<Response, AppError> {
    let place = repo_place(&state, &s.subject, (&ns, &repo)).await?;
    let change = Change {
        read_github_workflows: Some(form.github.is_some()),
        trust_bot_runs: Some(form.bots.is_some()),
        auto_approve_external_for: Some(&form.auto_approve),
    };
    let services = &state.services;
    let saved = services.set_ci_settings(&s.subject, (&ns, &repo), change);
    match saved.await {
        Ok(()) => Ok(back(&place, "rules")),
        Err(ServiceError::Invalid(errors)) => {
            let outcome = Outcome {
                errors,
                ..Outcome::default()
            };
            page(&state, ctx, &s.subject, place, outcome).await
        }
        Err(e) => Err(e.into()),
    }
}

/// A secret, or a variable.
#[derive(Default, Deserialize)]
struct ValueSent {
    #[serde(default)]
    name: String,
    #[serde(default)]
    value: String,
    external: Option<String>,
    /// For a secret of an organization, whose form sends many `repo`.
    #[serde(skip)]
    repos: Option<SecretRepos>,
}

type Fields = Form<Vec<(String, String)>>;

impl ValueSent {
    fn of_org(Form(fields): Fields) -> Self {
        let mut sent = Self::default();
        let (mut is_all, mut chosen) = (false, Vec::new());
        for (key, value) in fields {
            match key.as_str() {
                "name" => sent.name = value,
                "value" => sent.value = value,
                "external" => sent.external = Some(value),
                "to" => is_all = value == "all",
                "repo" => chosen.push(value),
                _ => {}
            }
        }
        sent.repos = Some(if is_all {
            SecretRepos::All
        } else {
            SecretRepos::Chosen(chosen)
        });
        sent
    }
}

async fn save_secret(
    state: &AppState,
    ctx: PageCtx,
    s: &Subject,
    place: Place,
    sent: ValueSent,
) -> Result<Response, AppError> {
    let owner = place.values().ok_or_else(AppError::not_found)?;
    let (name, value) = (sent.name.trim(), Secret::new(sent.value));
    let change = SecretChange {
        value: Some(&value),
        // Without a choice, one with this name keeps the one it has, and a
        // new one is refused.
        repos: (sent.repos.clone()).filter(|repos| *repos != SecretRepos::Chosen(Vec::new())),
    };
    match state.services.set_ci_secret(s, owner, name, change).await {
        Ok(()) => Ok(back(&place, "secret")),
        Err(ServiceError::Invalid(errors)) => {
            let secret = ValueForm {
                name: sent.name,
                repos: sent.repos,
                errors,
                ..ValueForm::default()
            };
            let outcome = Outcome {
                secret,
                ..Outcome::default()
            };
            page(state, ctx, s, place, outcome).await
        }
        Err(e) => Err(e.into()),
    }
}

async fn save_variable(
    state: &AppState,
    ctx: PageCtx,
    s: &Subject,
    place: Place,
    sent: ValueSent,
) -> Result<Response, AppError> {
    let owner = place.values().ok_or_else(AppError::not_found)?;
    let variable = (sent.name.trim(), &*sent.value, sent.external.is_some());
    match state.services.set_ci_variable(s, owner, variable).await {
        Ok(()) => Ok(back(&place, "variable")),
        Err(ServiceError::Invalid(errors)) => {
            let variable = ValueForm {
                is_external: sent.external.is_some(),
                name: sent.name,
                value: sent.value,
                errors,
                ..ValueForm::default()
            };
            let outcome = Outcome {
                variable,
                ..Outcome::default()
            };
            page(state, ctx, s, place, outcome).await
        }
        Err(e) => Err(e.into()),
    }
}

/// A secret of an organization, to change its value or who gets it.
async fn org_secret(
    state: &AppState,
    ctx: PageCtx,
    s: &Subject,
    (place, name): (&Place, &str),
    form: ValueForm,
) -> Result<Response, AppError> {
    let owner = place.values().ok_or_else(AppError::not_found)?;
    let secrets = state.services.ci_secrets(s, owner).await?;
    let secret = secrets.into_iter().find(|secret| secret.name == name);
    let secret = secret.ok_or_else(AppError::not_found)?;
    let repos = form.repos.as_ref().or(secret.repos.as_ref());
    let picker = RepoPicker::load(state, s, place, repos).await?;
    let is_wrong = !form.errors.is_empty();
    let mut res = render(&OrgCiSecret {
        ctx,
        org: place.org().to_owned(),
        base: place.base(),
        name: secret.name,
        updated: secret.updated_at.into(),
        picker: picker.ok_or_else(AppError::not_found)?,
        form,
    });
    if is_wrong {
        *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
    }
    Ok(res)
}

async fn delete_value(
    state: &AppState,
    s: &Subject,
    place: Place,
    (kind, name): (&str, &str),
) -> Result<Response, AppError> {
    let owner = place.values().ok_or_else(AppError::not_found)?;
    let services = &state.services;
    let status = match kind {
        "secrets" => {
            services.delete_ci_secret(s, owner, name).await?;
            "secret-deleted"
        }
        "variables" => {
            services.delete_ci_variable(s, owner, name).await?;
            "variable-deleted"
        }
        _ => return Err(AppError::not_found()),
    };
    Ok(back(&place, status))
}

type RepoAt = Path<(String, String)>;

async fn repo_page(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path((ns, repo)): RepoAt,
    Query(told): Query<Told>,
) -> Result<Response, AppError> {
    let s = session.subject();
    let place = repo_place(&state, &s, (&ns, &repo)).await?;
    show(&state, ctx, &s, place, &told).await
}

async fn repo_add_runner(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path((ns, repo)): RepoAt,
) -> Result<Response, AppError> {
    let place = repo_place(&state, &s.subject, (&ns, &repo)).await?;
    add_runner(&state, ctx, &s.subject, place).await
}

async fn repo_change_runner(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path((ns, repo, id)): Path<(String, String, String)>,
    Form(form): Form<RunnerForm>,
) -> Result<Response, AppError> {
    let place = repo_place(&state, &s.subject, (&ns, &repo)).await?;
    change_runner(&state, ctx, &s.subject, (place, &id), &form).await
}

async fn repo_save_value(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path((ns, repo, kind)): Path<(String, String, String)>,
    Form(sent): Form<ValueSent>,
) -> Result<Response, AppError> {
    let place = repo_place(&state, &s.subject, (&ns, &repo)).await?;
    save_value(&state, ctx, &s.subject, (place, &kind), sent).await
}

async fn repo_delete_value(
    State(state): State<AppState>,
    Sudo(s): Sudo,
    Path((ns, repo, kind, name)): Path<(String, String, String, String)>,
) -> Result<Response, AppError> {
    let place = repo_place(&state, &s.subject, (&ns, &repo)).await?;
    delete_value(&state, &s.subject, place, (&kind, &name)).await
}

async fn repo_delete_caches(
    State(state): State<AppState>,
    Sudo(s): Sudo,
    Path((ns, repo)): RepoAt,
) -> Result<Response, AppError> {
    let place = repo_place(&state, &s.subject, (&ns, &repo)).await?;
    let removed = state
        .services
        .remove_ci_caches(&s.subject, (&ns, &repo), None);
    removed.await?;
    Ok(back(&place, "caches-deleted"))
}

async fn save_value(
    state: &AppState,
    ctx: PageCtx,
    s: &Subject,
    (place, kind): (Place, &str),
    sent: ValueSent,
) -> Result<Response, AppError> {
    match kind {
        "secrets" => save_secret(state, ctx, s, place, sent).await,
        "variables" => save_variable(state, ctx, s, place, sent).await,
        _ => Err(AppError::not_found()),
    }
}

async fn org_page(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path(org): Path<String>,
    Query(told): Query<Told>,
) -> Result<Response, AppError> {
    let s = session.subject();
    let place = org_place(&state, &s, &org).await?;
    show(&state, ctx, &s, place, &told).await
}

async fn org_add_runner(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path(org): Path<String>,
) -> Result<Response, AppError> {
    let place = org_place(&state, &s.subject, &org).await?;
    add_runner(&state, ctx, &s.subject, place).await
}

async fn org_change_runner(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path((org, id)): Path<(String, String)>,
    Form(form): Form<RunnerForm>,
) -> Result<Response, AppError> {
    let place = org_place(&state, &s.subject, &org).await?;
    change_runner(&state, ctx, &s.subject, (place, &id), &form).await
}

async fn org_save_value(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path((org, kind)): Path<(String, String)>,
    fields: Fields,
) -> Result<Response, AppError> {
    let place = org_place(&state, &s.subject, &org).await?;
    let sent = ValueSent::of_org(fields);
    save_value(&state, ctx, &s.subject, (place, &kind), sent).await
}

async fn org_secret_page(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path((org, name)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let s = session.subject();
    let place = org_place(&state, &s, &org).await?;
    org_secret(&state, ctx, &s, (&place, &name), ValueForm::default()).await
}

async fn org_change_secret(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path((org, name)): Path<(String, String)>,
    fields: Fields,
) -> Result<Response, AppError> {
    let place = org_place(&state, &s.subject, &org).await?;
    let owner = place.values().ok_or_else(AppError::not_found)?;
    let sent = ValueSent::of_org(fields);
    let value = Some(Secret::new(sent.value)).filter(|value| !value.expose().is_empty());
    let change = SecretChange {
        value: value.as_ref(),
        repos: sent.repos.clone(),
    };
    let services = &state.services;
    match services
        .set_ci_secret(&s.subject, owner, &name, change)
        .await
    {
        Ok(()) => Ok(back(&place, "secret")),
        Err(ServiceError::Invalid(errors)) => {
            let form = ValueForm {
                repos: sent.repos,
                errors,
                ..ValueForm::default()
            };
            org_secret(&state, ctx, &s.subject, (&place, &name), form).await
        }
        Err(e) => Err(e.into()),
    }
}

async fn org_delete_value(
    State(state): State<AppState>,
    Sudo(s): Sudo,
    Path((org, kind, name)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let place = org_place(&state, &s.subject, &org).await?;
    delete_value(&state, &s.subject, place, (&kind, &name)).await
}

async fn instance_page(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Query(told): Query<Told>,
) -> Result<Response, AppError> {
    let s = session.subject();
    state.services.require_site_admin(&s)?;
    show(&state, ctx, &s, Place::Instance, &told).await
}

async fn instance_add_runner(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
) -> Result<Response, AppError> {
    state.services.require_site_admin(&s.subject)?;
    add_runner(&state, ctx, &s.subject, Place::Instance).await
}

async fn instance_change_runner(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path(id): Path<String>,
    Form(form): Form<RunnerForm>,
) -> Result<Response, AppError> {
    state.services.require_site_admin(&s.subject)?;
    change_runner(&state, ctx, &s.subject, (Place::Instance, &id), &form).await
}

pub fn router() -> Router<AppState> {
    let resource = Access::Resource;
    let admin = Access::SiteAdmin;
    Router::new()
        .route_as(
            "/{ns}/{repo}/settings/ci",
            resource,
            get(repo_page).post(save_rules),
        )
        .route_as(
            "/{ns}/{repo}/settings/ci/runners",
            resource,
            post(repo_add_runner),
        )
        .route_as(
            "/{ns}/{repo}/settings/ci/runners/{id}",
            resource,
            post(repo_change_runner),
        )
        .route_as(
            "/{ns}/{repo}/settings/ci/values/{kind}",
            resource,
            post(repo_save_value),
        )
        .route_as(
            "/{ns}/{repo}/settings/ci/values/{kind}/{name}/delete",
            resource,
            post(repo_delete_value),
        )
        .route_as(
            "/{ns}/{repo}/settings/ci/caches/delete",
            resource,
            post(repo_delete_caches),
        )
        .route_as("/{org}/-/ci", resource, get(org_page))
        .route_as("/{org}/-/ci/runners", resource, post(org_add_runner))
        .route_as(
            "/{org}/-/ci/runners/{id}",
            resource,
            post(org_change_runner),
        )
        .route_as("/{org}/-/ci/values/{kind}", resource, post(org_save_value))
        .route_as(
            "/{org}/-/ci/values/secrets/{name}",
            resource,
            get(org_secret_page).post(org_change_secret),
        )
        .route_as(
            "/{org}/-/ci/values/{kind}/{name}/delete",
            resource,
            post(org_delete_value),
        )
        .route_as("/-/admin/ci", admin, get(instance_page))
        .route_as("/-/admin/ci/runners", admin, post(instance_add_runner))
        .route_as(
            "/-/admin/ci/runners/{id}",
            admin,
            post(instance_change_runner),
        )
}
