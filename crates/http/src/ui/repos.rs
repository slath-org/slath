// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Repository pages: creation, the repository home, and settings.

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Form, Router};
use serde::Deserialize;
use slath_core::authz::{Action, RepoState, Role, Subject, Visibility};
use slath_core::config::ScanMode;
use slath_service::mr_settings::MrSettings;
use slath_service::releases::release_path;
use slath_service::repos::{NewRepoInput, RepoAccess};
use slath_service::{FieldError, ServiceError};

use super::settings::{error_for, number_from};
use super::{PageCtx, Time, render};
use crate::AppState;
use crate::auth::{MaybeSession, RequireSession, Sudo};
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// The form and badge value of a visibility.
#[must_use]
pub const fn visibility_name(v: Visibility) -> &'static str {
    slath_db::repos::visibility_str(v)
}

/// A visibility from a form or API value.
#[must_use]
pub fn parse_visibility(s: &str) -> Option<Visibility> {
    match s {
        "public" => Some(Visibility::Public),
        "internal" => Some(Visibility::Internal),
        "private" => Some(Visibility::Private),
        _ => None,
    }
}

/// A repository in a list (profile pages, explore).
#[derive(Debug, Clone)]
pub struct RepoCard {
    pub namespace: String,
    pub name: String,
    pub description: Option<String>,
    /// `public`, `internal`, or `private`.
    pub visibility: &'static str,
    pub archived: bool,
}

impl From<&slath_db::repos::Repo> for RepoCard {
    fn from(r: &slath_db::repos::Repo) -> Self {
        Self {
            namespace: r.namespace.clone(),
            name: r.name.clone(),
            description: r.description.clone(),
            visibility: visibility_name(r.visibility),
            archived: r.state == RepoState::Archived,
        }
    }
}

/// The repositories of a namespace the subject can see.
pub async fn cards_for_namespace(
    state: &AppState,
    subject: &Subject,
    ns: &str,
) -> Result<Vec<RepoCard>, AppError> {
    let Some((ns_id, _, _)) = slath_db::orgs::resolve_namespace(&state.pool, ns)
        .await
        .map_err(|e| AppError::internal(&e))?
    else {
        return Ok(Vec::new());
    };
    Ok(state
        .services
        .list_namespace_repos(subject, ns_id)
        .await?
        .iter()
        .map(Into::into)
        .collect())
}

/// Data for the repository header shown on every repository page.
#[derive(Debug, Clone)]
pub struct RepoHeader {
    pub id: slath_core::ids::RepoId,
    pub namespace: String,
    pub name: String,
    /// `public`, `internal`, or `private`.
    pub visibility: &'static str,
    pub archived: bool,
    pub can_admin: bool,
    /// The repository has issues.
    pub issues: bool,
    /// Without issues, whose page leads to them, the menu has the private
    /// reports: it takes some, or the viewer sees one.
    pub reports: bool,
    /// The repository has merge requests.
    pub merge_requests: bool,
    /// The repository had CI runs.
    pub runs: bool,
    /// The page's section: `code` (files), `commits`, `branches`, `tags`,
    /// `forks`, `fork`, `projects`, `push`, `issues`, `reports`,
    /// `merge-requests`, `runs`, or `settings`.
    pub tab: &'static str,
    /// The viewer's subscription (`watching`, `ignoring`, `default`), shown
    /// to signed-in viewers on every repository page.
    pub watch: Option<&'static str>,
    /// Whether the viewer starred it, shown to signed-in viewers.
    pub starred: Option<bool>,
    /// The import status, shown on the front page.
    pub import: Option<ImportView>,
    /// Branches the viewer pushed recently without a merge request (front
    /// page and branches).
    pub recent_pushes: Vec<String>,
    /// What it's a fork of, and whether the copy is done.
    pub fork: Option<slath_service::forks::ForkView>,
    /// The repository's one-line description, under its name.
    pub description: Option<String>,
    /// The viewer may fork it somewhere other than its own namespace.
    pub can_fork: bool,
    /// Its latest release: the tag, its page, and when (front page only).
    pub release: Option<(String, String, Time)>,
    /// A fork's default branch next to the parent's (front page only).
    pub fork_compare: Option<slath_service::forks::BranchCompare>,
    /// The viewer may sync the fork's branches.
    pub can_sync: bool,
    /// The repository has projects (code area only): show their tab.
    pub projects: bool,
    /// The viewer's tool, for the clone commands (code area only).
    pub tool: ToolChoice,
}

/// The viewer's tool for command blocks: preselected when known (setting
/// or recent pushes); otherwise Git is, and the browser remembers a pick.
#[derive(Debug, Clone, Copy, Default)]
pub struct ToolChoice {
    pub git: bool,
    pub jj: bool,
}

impl ToolChoice {
    #[must_use]
    pub fn known(&self) -> bool {
        self.git || self.jj
    }
}

pub async fn tool_choice(state: &AppState, subject: &Subject) -> Result<ToolChoice, AppError> {
    use slath_service::tools::Tool;
    let t = state.services.tool_pref(subject).await?.effective();
    Ok(ToolChoice {
        git: t == Some(Tool::Git),
        jj: t == Some(Tool::Jj),
    })
}

/// The clone menu's commands per tool: its id, its name, and the command
/// the URL follows.
#[must_use]
pub fn clone_tools() -> [(&'static str, &'static str, &'static str); 2] {
    [("git", "Git", "git clone "), ("jj", "jj", "jj git clone ")]
}

/// An import as the front page shows it.
#[derive(Debug, Clone)]
pub struct ImportView {
    /// `queued`, `running`, `done`, or `failed`.
    pub state: String,
    /// Source URL and details (administrators only).
    pub url: Option<String>,
    pub error: Option<String>,
    pub branches: i32,
    pub tags: i32,
    /// Possible secrets in the imported history (administrators only).
    pub secrets: i32,
    /// Findings the repository's allowlist covers, counted apart.
    pub secrets_allowed: i32,
}

impl RepoHeader {
    /// The side menu's area the page belongs to: `code`, `issues`,
    /// `merge-requests`, `runs`, or `settings`.
    #[must_use]
    pub fn area(&self) -> &'static str {
        match self.tab {
            "reports" if self.issues => "issues",
            // The labels and milestones of a repository without issues.
            "issues" if !self.issues => "merge-requests",
            "issues" | "reports" | "merge-requests" | "runs" | "settings" => self.tab,
            _ => "code",
        }
    }

    /// Where a merge request from a recently pushed branch starts, up to
    /// its `source=` parameter: the parent's compare page for a fork that
    /// contributes there, this repository's otherwise.
    #[must_use]
    pub fn compare_href(&self) -> String {
        match self.contribute_to() {
            Some(p) => {
                let enc = |v: &str| {
                    percent_encoding::utf8_percent_encode(v, percent_encoding::NON_ALPHANUMERIC)
                        .to_string()
                };
                format!(
                    "/{p}/compare?source_repo={}%2F{}&",
                    enc(&self.namespace),
                    enc(&self.name)
                )
            }
            None => format!("/{}/{}/compare?", self.namespace, self.name),
        }
    }

    /// The parent a merge request from this fork goes to, if the viewer
    /// can open one there.
    pub fn contribute_to(&self) -> Option<&str> {
        self.fork
            .as_ref()
            .filter(|f| f.contribute)
            .and_then(|f| f.parent.as_deref())
    }

    #[must_use]
    pub fn new(a: &RepoAccess, subject: &Subject, tab: &'static str) -> Self {
        Self {
            id: a.repo.id,
            namespace: a.repo.namespace.clone(),
            name: a.repo.name.clone(),
            visibility: visibility_name(a.repo.visibility),
            archived: a.repo.state == RepoState::Archived,
            can_admin: a.can(subject, Action::RepoSettings),
            issues: a.repo.issues_enabled,
            reports: false,
            merge_requests: false,
            runs: false,
            tab,
            watch: None,
            starred: None,
            import: None,
            recent_pushes: Vec::new(),
            fork: None,
            description: a.repo.description.clone().filter(|d| !d.trim().is_empty()),
            can_fork: false,
            release: None,
            fork_compare: None,
            can_sync: a.can(subject, Action::RepoPush),
            projects: false,
            tool: ToolChoice::default(),
        }
    }

    /// The header with the viewer's watch state.
    pub async fn load(
        state: &AppState,
        a: &RepoAccess,
        subject: &Subject,
        tab: &'static str,
    ) -> Self {
        let mut header = Self::new(a, subject, tab);
        header.merge_requests = state.services.mrs_enabled(a).await;
        header.runs = state.services.has_ci_runs(a).await;
        if !header.issues {
            let seen = state.services.open_reports(subject, a).await;
            header.reports = a.repo.private_reports || matches!(seen, Ok(Some(_)));
        }
        if header.area() == "code" {
            header.projects = state.services.repo_has_projects(a).await;
            header.tool = tool_choice(state, subject).await.unwrap_or_default();
        }
        match state.services.fork_status(subject, a).await {
            Ok(f) => header.fork = f,
            Err(e) => tracing::warn!(error = %e, "looking up the fork's parent failed"),
        }
        match state.services.fork_targets(subject, a).await {
            Ok(t) => header.can_fork = !t.is_empty(),
            Err(e) => tracing::warn!(error = %e, "looking up where the viewer can fork to failed"),
        }
        if !matches!(subject, Subject::Anonymous) {
            use slath_service::notifications::Subscription;
            header.watch = Some(match state.services.repo_subscription(subject, a).await {
                Subscription::Watching => "watching",
                Subscription::Ignoring => "ignoring",
                Subscription::Default => "default",
            });
            header.starred = state.services.starred(subject, a).await;
            state.services.note_visit(subject, a).await;
        }
        header
    }

    /// Adds the "Recently pushed" banner.
    pub async fn with_recent_pushes(
        mut self,
        state: &AppState,
        a: &RepoAccess,
        subject: &Subject,
    ) -> Self {
        match state.services.recently_pushed(subject, a).await {
            Ok(b) => self.recent_pushes = b,
            Err(e) => tracing::warn!(error = %e, "looking up recent pushes failed"),
        }
        self
    }

    /// Adds how a fork's default branch compares with its parent's (front
    /// page only).
    pub async fn with_fork_compare(
        mut self,
        state: &AppState,
        a: &RepoAccess,
        subject: &Subject,
    ) -> Self {
        if self.fork.as_ref().is_some_and(|f| f.state == "done") {
            match state
                .services
                .fork_compare(subject, a, &a.repo.default_branch)
                .await
            {
                Ok(c) => self.fork_compare = c,
                Err(e) => tracing::warn!(error = %e, "comparing a fork with its parent failed"),
            }
        }
        self
    }

    /// Adds the latest release (front page only).
    pub async fn with_release(mut self, state: &AppState, a: &RepoAccess) -> Self {
        match state.services.newest_release(a).await {
            Ok(found) => {
                self.release = found.map(|newest| {
                    let href = release_path(&a.repo, &newest.tag);
                    (newest.tag, href, newest.published_at.into())
                });
            }
            Err(e) => tracing::warn!(error = %e, "looking up the latest release failed"),
        }
        self
    }

    /// Adds the import status (front page only).
    pub async fn with_import(
        mut self,
        state: &AppState,
        a: &RepoAccess,
        subject: &Subject,
    ) -> Self {
        // Finished imports are reported for a week.
        let week_ago = time::OffsetDateTime::now_utc() - time::Duration::days(7);
        if let Ok(Some(i)) = state.services.import_report(subject, a).await
            && !(i.state == "done" && i.finished_at.is_some_and(|t| t < week_ago))
        {
            let admin = self.can_admin;
            self.import = Some(ImportView {
                state: i.state,
                url: admin.then_some(i.url),
                error: if admin { i.error } else { None },
                branches: i.branches.unwrap_or(0),
                tags: i.tags.unwrap_or(0),
                secrets: if admin {
                    i.secret_findings.unwrap_or(0)
                } else {
                    0
                },
                secrets_allowed: if admin {
                    i.secret_findings_allowed.unwrap_or(0)
                } else {
                    0
                },
            });
        }
        self
    }
}

#[derive(Template)]
#[template(path = "repo/new.html")]
struct NewRepoPage {
    ctx: PageCtx,
    namespaces: Vec<String>,
    selected: String,
    name: String,
    description: String,
    visibility: &'static str,
    default_branch: String,
    errors: Vec<FieldError>,
}

impl NewRepoPage {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }
}

pub(super) async fn creatable_namespaces(
    state: &AppState,
    session: &slath_service::sessions::Session,
) -> Result<Vec<String>, AppError> {
    let mut out = vec![session.row.user_name.clone()];
    for (org, _) in slath_db::orgs::for_user(&state.pool, session.user_id())
        .await
        .map_err(|e| AppError::internal(&e))?
    {
        out.push(org);
    }
    Ok(out)
}

#[derive(Deserialize, Default)]
struct NewQuery {
    namespace: Option<String>,
}

async fn new_repo(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(session): RequireSession,
    Query(q): Query<NewQuery>,
) -> Result<Response, AppError> {
    let namespaces = creatable_namespaces(&state, &session).await?;
    let selected = q
        .namespace
        .filter(|n| namespaces.iter().any(|x| x.eq_ignore_ascii_case(n)))
        .unwrap_or_else(|| session.row.user_name.clone());
    Ok(render(&NewRepoPage {
        ctx,
        namespaces,
        selected,
        name: String::new(),
        description: String::new(),
        visibility: "private",
        default_branch: "main".to_owned(),
        errors: Vec::new(),
    }))
}

#[derive(Deserialize)]
struct NewRepoForm {
    #[serde(default)]
    namespace: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    visibility: String,
    #[serde(default)]
    default_branch: String,
}

async fn create_repo(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(session): RequireSession,
    Form(f): Form<NewRepoForm>,
) -> Result<Response, AppError> {
    let visibility = parse_visibility(&f.visibility).unwrap_or(Visibility::Private);
    let input = NewRepoInput {
        namespace: f.namespace.clone(),
        name: f.name.clone(),
        description: f.description.clone(),
        visibility,
        default_branch: f.default_branch.clone(),
    };
    match state.services.create_repo(&session.subject, input).await {
        Ok(a) => {
            Ok(Redirect::to(&format!("/{}/{}", a.repo.namespace, a.repo.name)).into_response())
        }
        Err(ServiceError::Invalid(errors)) => {
            let namespaces = creatable_namespaces(&state, &session).await?;
            let mut res = render(&NewRepoPage {
                ctx,
                namespaces,
                selected: f.namespace,
                name: f.name,
                description: f.description,
                visibility: visibility_name(visibility),
                default_branch: f.default_branch,
                errors,
            });
            *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
            Ok(res)
        }
        Err(e) => Err(e.into()),
    }
}

#[derive(Template)]
#[template(path = "repo/home.html")]
struct RepoHome {
    ctx: PageCtx,
    header: RepoHeader,
    https_url: String,
    ssh_url: String,
    empty: bool,
    can_push: bool,
    /// Commands that push an existing repository here, and that start a
    /// new one.
    push_existing: String,
    start_new: String,
    push_existing_jj: String,
    start_new_jj: String,
}

impl RepoHome {
    /// Per tool: its id, its name, and the commands that push an existing
    /// repository and that start a new one.
    fn starts(&self) -> [(&'static str, &'static str, &str, &str); 2] {
        [
            ("git", "Git", &self.push_existing, &self.start_new),
            ("jj", "jj", &self.push_existing_jj, &self.start_new_jj),
        ]
    }
}

/// Clone URLs: HTTPS from `public_url`, SSH from `[git]`.
pub fn clone_urls(state: &AppState, ns: &str, name: &str) -> (String, String) {
    let cfg = &state.config;
    let https = cfg.server.public_url.join(&format!("/{ns}/{name}.git"));
    let host = if cfg.git.ssh_host.is_empty() {
        cfg.server.public_url.host()
    } else {
        cfg.git.ssh_host.as_str()
    };
    let ssh = if cfg.git.ssh_port == 22 {
        format!("{}@{host}:{ns}/{name}.git", cfg.git.ssh_user)
    } else {
        format!(
            "ssh://{}@{host}:{}/{ns}/{name}.git",
            cfg.git.ssh_user, cfg.git.ssh_port
        )
    };
    (https, ssh)
}

/// `GET /{ns}/{repo}`.
pub async fn repo_home(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let a = state
        .services
        .repo_access(&subject, &ns, &repo, Action::RepoRead)
        .await?;
    let empty = slath_git::storage::is_empty(&state.runner, &state.services.repo_path(a.repo.id))
        .await
        .map_err(|e| AppError::internal(&e))?;
    if !empty {
        return super::browse::repo_home_with_content(state, ctx, subject, a).await;
    }
    let (https_url, ssh_url) = clone_urls(&state, &a.repo.namespace, &a.repo.name);
    let url = slath_core::work_scope::shell_quote(&https_url);
    let branch = slath_core::work_scope::shell_quote(&a.repo.default_branch);
    let name = slath_core::work_scope::shell_quote(&a.repo.name);
    Ok(render(&RepoHome {
        header: RepoHeader::load(&state, &a, &subject, "code")
            .await
            .with_import(&state, &a, &subject)
            .await
            .with_recent_pushes(&state, &a, &subject)
            .await,
        can_push: a.can(&subject, Action::RepoPush),
        push_existing: format!("git remote add origin {url}\ngit push -u origin {branch}"),
        // A clone takes the object format and the branch from here. From 3.0
        // on, `git init` makes SHA-256 repositories, which can't be pushed.
        start_new: format!(
            "git clone {url}\ncd {name}\ngit commit --allow-empty -m 'Initial commit'\ngit push"
        ),
        push_existing_jj: format!(
            "# in a jj repository whose {branch} bookmark points at what to push\njj git remote add origin {url}\njj git push --bookmark {branch}"
        ),
        start_new_jj: format!(
            "jj git clone {url}\ncd {name}\njj describe -m 'Initial commit'\njj bookmark create {branch} -r @\njj git push --bookmark {branch}"
        ),
        ctx,
        https_url,
        ssh_url,
        empty,
    }))
}

#[derive(Template)]
#[template(path = "repo/settings_general.html")]
struct GeneralSettings<'a> {
    ctx: PageCtx,
    header: RepoHeader,
    description: String,
    default_branch: String,
    name: String,
    visibility: &'static str,
    archived: bool,
    /// This repository's push protection mode, and the site's minimum.
    push_protection: &'static str,
    push_protection_minimum: &'static str,
    /// Only administrators may allow findings.
    admins_allow: bool,
    /// Days without activity that make a merge request stalled.
    /// Its own value; empty for none.
    stalled_after_days: String,
    /// What counts without one, in words.
    stalled_otherwise: String,
    /// The reminder ages as their field's text (`2, 7`).
    review_reminder_days: String,
    /// The prefix of change sources; empty for none.
    change_source_prefix: String,
    /// Agent context: who sees records, what they keep, for how long,
    /// and whether Entire checkpoints are accepted.
    context_visibility: String,
    context_detail: String,
    context_retention_days: Option<i32>,
    context_entire_import: bool,
    /// The plan setting of new work orders, and its choices.
    work_order_plan: String,
    /// Which merge requests need a disclosure of AI involvement.
    ai_disclosure: String,
    /// Whose merge requests from outside it takes, and how many of one
    /// person at once.
    outside_merge_requests: String,
    outside_open_max: String,
    /// Who may show images in brief items.
    claim_media: String,
    plan_choices: &'static [(&'static str, &'static str, &'static str)],
    /// Whether people can report security problems privately.
    private_reports: bool,
    message: Option<&'a str>,
    errors: Vec<FieldError>,
}

impl GeneralSettings<'_> {
    /// The visibilities offered: a fork's cap, else all.
    fn max_visibility(&self) -> u8 {
        self.header
            .fork
            .as_ref()
            .map_or(2, |f| super::forks::visibility_rank(f.max_visibility))
    }

    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }
}

#[derive(Deserialize, Default)]
struct StatusQuery {
    status: Option<String>,
}

fn status_message(s: Option<&str>) -> Option<&'static str> {
    Some(match s? {
        "saved" => "Settings saved.",
        "visibility" => "Visibility changed.",
        "renamed" => "Repository renamed. The old name redirects here.",
        "push-protection" => "Push protection changed.",
        "merge-requests" => "Merge request settings saved.",
        "private-reports" => "Private reports changed.",
        "issues" => "Issues changed.",
        "context" => "Agent settings saved.",
        "archived" => "Repository archived. It’s read-only now.",
        "unarchived" => "Repository unarchived.",
        "collaborator-saved" => "Collaborator saved.",
        "collaborator-removed" => "Collaborator removed.",
        "team-saved" => "Team access saved.",
        "collaborator-saved-policy-ended" => {
            "Collaborator saved. The one-maintainer policy no longer applies: open merge requests need approvals from someone other than their author again."
        }
        "team-saved-policy-ended" => {
            "Team access saved. The one-maintainer policy no longer applies: open merge requests need approvals from someone other than their author again."
        }
        "rule-saved" => "Protection rule saved.",
        "rule-removed" => "Protection rule removed.",
        "sensitive-saved" => "Sensitive paths saved.",
        "team-removed" => "Team access removed.",
        "key-added" => "Deploy key added.",
        "key-removed" => "Deploy key removed.",
        _ => return None,
    })
}

async fn settings_access(
    state: &AppState,
    subject: &Subject,
    ns: &str,
    repo: &str,
) -> Result<RepoAccess, AppError> {
    // Settings pages exist only for administrators; others get "not found".
    // Gate on archiving, which administrators keep on archived repositories
    // (to unarchive); each change is checked again for its own action.
    match state
        .services
        .repo_access(subject, ns, repo, Action::RepoArchive)
        .await
    {
        Err(ServiceError::Forbidden) => Err(AppError::not_found()),
        other => Ok(other?),
    }
}

fn general_page<'a>(
    header: RepoHeader,
    a: &RepoAccess,
    ctx: PageCtx,
    more: MoreSettings,
    message: Option<&'a str>,
    errors: Vec<FieldError>,
) -> GeneralSettings<'a> {
    let own_days = a.repo.stalled_after_days;
    GeneralSettings {
        push_protection: more.push_protection.as_str(),
        push_protection_minimum: more.push_protection_minimum.as_str(),
        admins_allow: more.admins_allow,
        private_reports: a.repo.private_reports,
        stalled_after_days: own_days.map_or_else(String::new, |days| days.to_string()),
        stalled_otherwise: match a.repo.org_stalled_after_days {
            Some(days) => format!("Leave it empty to use the organization’s default ({days})."),
            None => {
                let days = slath_db::repos::STALLED_AFTER_DAYS;
                format!("Leave it empty for the default ({days}).")
            }
        },
        review_reminder_days: a
            .repo
            .review_reminder_days
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", "),
        change_source_prefix: a.repo.change_source_prefix.clone(),
        context_visibility: a.repo.context_visibility.clone(),
        context_detail: a.repo.context_detail.clone(),
        context_retention_days: a.repo.context_retention_days,
        context_entire_import: a.repo.context_entire_import,
        work_order_plan: a.repo.work_order_plan.clone(),
        ai_disclosure: a.repo.ai_disclosure.clone(),
        outside_merge_requests: a.repo.outside_merge_requests.clone(),
        outside_open_max: a
            .repo
            .outside_open_max
            .map(|n| n.to_string())
            .unwrap_or_default(),
        claim_media: a.repo.claim_media.clone(),
        plan_choices: &super::work_orders::PLAN_CHOICES,
        header,
        description: a.repo.description.clone().unwrap_or_default(),
        default_branch: a.repo.default_branch.clone(),
        name: a.repo.name.clone(),
        visibility: visibility_name(a.repo.visibility),
        archived: a.repo.state == RepoState::Archived,
        ctx,
        message,
        errors,
    }
}

async fn settings_general(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path((ns, repo)): Path<(String, String)>,
    Query(q): Query<StatusQuery>,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let a = settings_access(&state, &subject, &ns, &repo).await?;
    let more = MoreSettings::load(&state, &a).await?;
    let page = general_page(
        RepoHeader::load(&state, &a, &subject, "settings").await,
        &a,
        ctx,
        more,
        status_message(q.status.as_deref()),
        Vec::new(),
    );
    Ok(render(&page))
}

/// The settings that aren't loaded with the repository.
struct MoreSettings {
    /// The repository's own mode, and the site's minimum.
    push_protection: ScanMode,
    push_protection_minimum: ScanMode,
    /// Only administrators may allow findings.
    admins_allow: bool,
}

impl MoreSettings {
    async fn load(state: &AppState, a: &RepoAccess) -> Result<Self, AppError> {
        let services = &state.services;
        let own = slath_db::repos::push_protection(&services.pool, a.repo.id)
            .await
            .map_err(ServiceError::from)?;
        Ok(Self {
            push_protection: ScanMode::parse(&own).unwrap_or_default(),
            push_protection_minimum: state.config.push_protection.minimum,
            admins_allow: services.allowances_need_admin(a.repo.id).await?,
        })
    }
}

/// A single checkbox.
#[derive(Deserialize)]
struct SwitchForm {
    #[serde(default)]
    on: Option<String>,
}

async fn save_issues(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo)): Path<(String, String)>,
    Form(f): Form<SwitchForm>,
) -> Result<Redirect, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    let services = &state.services;
    services
        .set_issues_enabled(&s.subject, &a, f.on.is_some())
        .await?;
    let to = repo_url(&a, "/settings/general?status=issues");
    Ok(Redirect::to(&to))
}

async fn save_private_reports(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo)): Path<(String, String)>,
    Form(f): Form<SwitchForm>,
) -> Result<Redirect, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    let services = &state.services;
    let set = services.set_private_reports(&s.subject, (&ns, &repo), f.on.is_some());
    set.await?;
    let to = repo_url(&a, "/settings/general?status=private-reports");
    Ok(Redirect::to(&to))
}

#[derive(Deserialize)]
struct PushProtectionForm {
    #[serde(default)]
    mode: String,
    /// Checkbox: only administrators may allow findings.
    #[serde(default)]
    admins_allow: Option<String>,
}

async fn save_push_protection(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path((ns, repo)): Path<(String, String)>,
    Form(f): Form<PushProtectionForm>,
) -> Result<Response, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    let Some(mode) = ScanMode::parse(&f.mode) else {
        return invalid_page(
            &state,
            &a,
            &s.subject,
            ctx,
            ServiceError::invalid("push_protection", "invalid", "Choose block, warn, or off."),
        )
        .await;
    };
    match state
        .services
        .set_push_protection(&s.subject, &a, mode, f.admins_allow.is_some())
        .await
    {
        Ok(()) => Ok(
            Redirect::to(&repo_url(&a, "/settings/general?status=push-protection")).into_response(),
        ),
        Err(e) => invalid_page(&state, &a, &s.subject, ctx, e).await,
    }
}

#[derive(Deserialize)]
struct MergeRequestSettingsForm {
    #[serde(default)]
    stalled_after_days: String,
    /// Left alone when the form doesn't send it.
    review_reminder_days: Option<String>,
    /// Likewise.
    change_source_prefix: Option<String>,
    /// Likewise.
    ai_disclosure: Option<String>,
    /// Likewise.
    outside_merge_requests: Option<String>,
    #[serde(default)]
    outside_open_max: String,
}

async fn save_merge_request_settings(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): Path<(String, String)>,
    Form(f): Form<MergeRequestSettingsForm>,
) -> Result<Response, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    let svc = &state.services;
    let settings = MrSettings {
        stalled_after_days: Some(number_from(&f.stalled_after_days)),
        review_reminder_days: f
            .review_reminder_days
            .as_deref()
            .map(slath_service::waiting::parse_ages),
        change_source_prefix: f.change_source_prefix.as_deref(),
        ai_disclosure: f.ai_disclosure.as_deref(),
        outside: f
            .outside_merge_requests
            .as_deref()
            .map(|takes| (takes, number_from(&f.outside_open_max))),
    };
    let errors = match svc.check_mr_settings(&s.subject, &a, settings) {
        Ok(checked) => {
            svc.save_mr_settings(&s.subject, &a, checked).await?;
            let saved = repo_url(&a, "/settings/general?status=merge-requests");
            return Ok(Redirect::to(&saved).into_response());
        }
        Err(ServiceError::Invalid(errors)) => errors,
        Err(ServiceError::Forbidden) => return Err(AppError::not_found()),
        Err(e) => return Err(e.into()),
    };
    // With what was entered, so that only the mistakes have to be corrected.
    let header = RepoHeader::load(&state, &a, &s.subject, "settings").await;
    let more = MoreSettings::load(&state, &a).await?;
    let mut page = general_page(header, &a, ctx, more, None, errors);
    page.stalled_after_days = f.stalled_after_days;
    for (shown, entered) in [
        (&mut page.review_reminder_days, f.review_reminder_days),
        (&mut page.change_source_prefix, f.change_source_prefix),
        (&mut page.ai_disclosure, f.ai_disclosure),
        (&mut page.outside_merge_requests, f.outside_merge_requests),
    ] {
        if let Some(entered) = entered {
            *shown = entered;
        }
    }
    page.outside_open_max = f.outside_open_max;
    let mut res = render(&page);
    *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
    Ok(res)
}

#[derive(Deserialize)]
struct ContextSettingsForm {
    #[serde(default)]
    visibility: String,
    #[serde(default)]
    detail: String,
    #[serde(default)]
    retention_days: String,
    /// Checkbox: accept Entire checkpoints.
    #[serde(default)]
    entire_import: Option<String>,
    #[serde(default)]
    work_order_plan: String,
    #[serde(default)]
    claim_media: String,
}

async fn save_context_settings(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path((ns, repo)): Path<(String, String)>,
    Form(f): Form<ContextSettingsForm>,
) -> Result<Response, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    let days = f.retention_days.trim();
    let retention = if days.is_empty() {
        None
    } else {
        // Not a number: the service says what fits.
        Some(days.parse::<i32>().unwrap_or(0))
    };
    let settings = slath_db::context_records::Settings {
        visibility: Some(f.visibility.as_str()),
        detail: Some(f.detail.as_str()),
        retention_days: Some(retention),
        entire_import: Some(f.entire_import.is_some()),
        work_order_plan: Some(f.work_order_plan.as_str()).filter(|p| !p.is_empty()),
        claim_media: Some(f.claim_media.as_str()).filter(|c| !c.is_empty()),
    };
    match state
        .services
        .set_context_settings(&s.subject, &a, &settings)
        .await
    {
        Ok(()) => {
            Ok(Redirect::to(&repo_url(&a, "/settings/general?status=context")).into_response())
        }
        Err(e) => invalid_page(&state, &a, &s.subject, ctx, e).await,
    }
}

fn repo_url(a: &RepoAccess, rest: &str) -> String {
    format!("/{}/{}{rest}", a.repo.namespace, a.repo.name)
}

async fn invalid_page(
    state: &AppState,
    a: &RepoAccess,
    subject: &Subject,
    ctx: PageCtx,
    e: ServiceError,
) -> Result<Response, AppError> {
    match e {
        ServiceError::Invalid(errors) => {
            let header = RepoHeader::load(state, a, subject, "settings").await;
            let more = MoreSettings::load(state, a).await?;
            let page = general_page(header, a, ctx, more, None, errors);
            let mut res = render(&page);
            *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
            Ok(res)
        }
        ServiceError::Forbidden => Err(AppError::not_found()),
        e => Err(e.into()),
    }
}

#[derive(Deserialize)]
struct GeneralForm {
    #[serde(default)]
    description: String,
    #[serde(default)]
    default_branch: String,
}

async fn save_general(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): Path<(String, String)>,
    Form(f): Form<GeneralForm>,
) -> Result<Response, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    match state
        .services
        .update_repo_settings(&s.subject, &a, &f.description, &f.default_branch)
        .await
    {
        Ok(()) => Ok(Redirect::to(&repo_url(&a, "/settings/general?status=saved")).into_response()),
        Err(e) => invalid_page(&state, &a, &s.subject, ctx, e).await,
    }
}

#[derive(Deserialize)]
struct VisibilityForm {
    #[serde(default)]
    visibility: String,
}

async fn save_visibility(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path((ns, repo)): Path<(String, String)>,
    Form(f): Form<VisibilityForm>,
) -> Result<Response, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    let v = match parse_visibility(&f.visibility) {
        Some(v) => v,
        None => {
            return invalid_page(
                &state,
                &a,
                &s.subject,
                ctx,
                ServiceError::invalid(
                    "visibility",
                    "invalid",
                    "Choose private, internal, or public.",
                ),
            )
            .await;
        }
    };
    match state
        .services
        .set_repo_visibility(&s.subject, true, &a, v)
        .await
    {
        Ok(()) => {
            Ok(Redirect::to(&repo_url(&a, "/settings/general?status=visibility")).into_response())
        }
        Err(e) => invalid_page(&state, &a, &s.subject, ctx, e).await,
    }
}

#[derive(Deserialize)]
struct RenameForm {
    #[serde(default)]
    name: String,
}

async fn rename(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): Path<(String, String)>,
    Form(f): Form<RenameForm>,
) -> Result<Response, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    match state.services.rename_repo(&s.subject, &a, &f.name).await {
        Ok(new) => Ok(Redirect::to(&format!(
            "/{}/{new}/settings/general?status=renamed",
            a.repo.namespace
        ))
        .into_response()),
        Err(e) => invalid_page(&state, &a, &s.subject, ctx, e).await,
    }
}

async fn archive(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, op)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    let archived = match op.as_str() {
        "archive" => true,
        "unarchive" => false,
        _ => return Err(AppError::not_found()),
    };
    state
        .services
        .set_repo_archived(&s.subject, &a, archived)
        .await?;
    let status = if archived { "archived" } else { "unarchived" };
    Ok(Redirect::to(&repo_url(&a, &format!("/settings/general?status={status}"))).into_response())
}

struct CollaboratorView {
    name: String,
    role: &'static str,
}

#[derive(Template)]
#[template(path = "repo/settings_access.html")]
struct AccessSettings<'a> {
    ctx: PageCtx,
    header: RepoHeader,
    collaborators: Vec<CollaboratorView>,
    message: Option<&'a str>,
    errors: Vec<FieldError>,
    username: String,
    /// Teams with access; `None` for repositories of users (no teams).
    teams: Option<Vec<(String, &'static str)>>,
}

impl AccessSettings<'_> {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }
}

const ROLES: [(&str, Role); 4] = [
    ("read", Role::Read),
    ("write", Role::Write),
    ("maintain", Role::Maintain),
    ("admin", Role::Admin),
];

async fn access_page(
    state: &AppState,
    ctx: PageCtx,
    subject: &Subject,
    a: &RepoAccess,
    message: Option<&str>,
    errors: Vec<FieldError>,
    username: String,
) -> Result<Response, AppError> {
    let collaborators = state
        .services
        .list_collaborators(subject, a)
        .await?
        .into_iter()
        .map(|c| CollaboratorView {
            name: c.name,
            role: slath_db::repos::role_str(c.role),
        })
        .collect();
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let teams = if a.repo.namespace_kind == "org" {
        Some(
            state
                .services
                .repo_teams(subject, &a.repo.namespace, &a.repo.name)
                .await?
                .into_iter()
                .map(|(n, r)| (n, slath_db::repos::role_str(r)))
                .collect(),
        )
    } else {
        None
    };
    let mut res = render(&AccessSettings {
        ctx,
        header: RepoHeader::load(state, a, subject, "settings").await,
        collaborators,
        message,
        errors,
        username,
        teams,
    });
    *res.status_mut() = status;
    Ok(res)
}

async fn settings_access_page(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path((ns, repo)): Path<(String, String)>,
    Query(q): Query<StatusQuery>,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let a = settings_access(&state, &subject, &ns, &repo).await?;
    access_page(
        &state,
        ctx,
        &subject,
        &a,
        status_message(q.status.as_deref()),
        Vec::new(),
        String::new(),
    )
    .await
}

#[derive(Deserialize)]
struct CollaboratorForm {
    #[serde(default)]
    username: String,
    #[serde(default)]
    role: String,
}

async fn add_collaborator(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): Path<(String, String)>,
    Form(f): Form<CollaboratorForm>,
) -> Result<Response, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    let role = ROLES
        .iter()
        .find(|(n, _)| *n == f.role)
        .map_or(Role::Read, |(_, r)| *r);
    let alone = state.services.one_maintainer_in_effect(&a).await?;
    match state
        .services
        .set_collaborator(&s.subject, &a, &f.username, role)
        .await
    {
        Ok(()) => {
            let status = if alone && !state.services.one_maintainer_in_effect(&a).await? {
                "collaborator-saved-policy-ended"
            } else {
                "collaborator-saved"
            };
            Ok(
                Redirect::to(&repo_url(&a, &format!("/settings/access?status={status}")))
                    .into_response(),
            )
        }
        Err(ServiceError::Invalid(errors)) => {
            access_page(&state, ctx, &s.subject, &a, None, errors, f.username).await
        }
        Err(e) => Err(e.into()),
    }
}

async fn remove_collaborator(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, user)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    state
        .services
        .remove_collaborator(&s.subject, &a, &user)
        .await?;
    Ok(Redirect::to(&repo_url(
        &a,
        "/settings/access?status=collaborator-removed",
    ))
    .into_response())
}

struct DeployKeyView {
    id: String,
    title: String,
    key_type: String,
    fingerprint: String,
    can_push: bool,
    added_by: super::Who,
    created: super::Time,
    last_used: Option<super::Time>,
}

#[derive(Template)]
#[template(path = "repo/settings_keys.html")]
struct DeployKeysSettings<'a> {
    ctx: PageCtx,
    header: RepoHeader,
    keys: Vec<DeployKeyView>,
    message: Option<&'a str>,
    errors: Vec<FieldError>,
    title: String,
    key: String,
    can_push: bool,
}

impl DeployKeysSettings<'_> {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }
}

#[derive(Deserialize)]
struct DeployKeyForm {
    #[serde(default)]
    title: String,
    #[serde(default)]
    key: String,
    can_push: Option<String>,
}

async fn deploy_keys_page(
    state: &AppState,
    ctx: PageCtx,
    subject: &Subject,
    a: &RepoAccess,
    message: Option<&str>,
    errors: Vec<FieldError>,
    form: DeployKeyForm,
) -> Result<Response, AppError> {
    let (_, keys) = state
        .services
        .deploy_keys(subject, &a.repo.namespace, &a.repo.name)
        .await?;
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let mut res = render(&DeployKeysSettings {
        ctx,
        header: RepoHeader::load(state, a, subject, "settings").await,
        keys: keys
            .into_iter()
            .map(|k| DeployKeyView {
                id: k.id.to_string(),
                title: k.title,
                key_type: k.key_type,
                fingerprint: k.fingerprint,
                can_push: k.can_push,
                added_by: super::Who::account(k.added_by),
                created: k.created_at.into(),
                last_used: k.last_used_at.map(Into::into),
            })
            .collect(),
        message,
        errors,
        title: form.title,
        key: form.key,
        can_push: form.can_push.is_some(),
    });
    *res.status_mut() = status;
    Ok(res)
}

#[derive(Template)]
#[template(path = "repo/settings_path_classes.html")]
struct PathClassesSettings {
    ctx: PageCtx,
    header: RepoHeader,
    default_branch: String,
    /// The file on the default branch, if it's there.
    file_href: Option<String>,
    classes: Vec<ClassRow>,
    errors: Vec<slath_core::path_classes::ClassError>,
    proposals: Vec<slath_core::path_classes::Proposal>,
    /// The proposals as lines for `.slath/paths.toml`.
    snippet: String,
    files_cut: bool,
    max_files: usize,
}

struct ClassRow {
    name: String,
    fold: bool,
    built_in_globs: Vec<String>,
    file_globs: Vec<String>,
    /// With hidden characters revealed.
    description: Option<String>,
    files: usize,
}

impl ClassRow {
    fn built_in_label(&self) -> String {
        format!("Built-in paths ({})", self.built_in_globs.len())
    }
}

/// Proposals as TOML tables, ready to paste.
fn proposal_snippet(proposals: &[slath_core::path_classes::Proposal]) -> String {
    proposals
        .iter()
        .map(|p| {
            let globs: Vec<String> = p.globs.iter().map(|g| format!("  {g:?},")).collect();
            format!("[{}]\npaths = [\n{}\n]\n", p.name, globs.join("\n"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

async fn settings_path_classes_page(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let a = settings_access(&state, &subject, &ns, &repo).await?;
    let v = state
        .services
        .repo_path_classes(&subject, &a.repo.namespace, &a.repo.name)
        .await?;
    let file_href = v.has_file.then(|| {
        format!(
            "/{}/{}/blob/{}/{}",
            a.repo.namespace,
            a.repo.name,
            a.repo.default_branch,
            slath_core::path_classes::FILE
        )
    });
    Ok(render(&PathClassesSettings {
        header: RepoHeader::load(&state, &a, &subject, "settings").await,
        ctx,
        default_branch: a.repo.default_branch.clone(),
        file_href,
        classes: v
            .classes
            .into_iter()
            .map(|c| ClassRow {
                name: c.class.name,
                fold: c.class.fold,
                built_in_globs: c.class.built_in_globs,
                file_globs: c.class.file_globs,
                description: c
                    .class
                    .description
                    .as_deref()
                    .map(|d| slath_markup::reveal_hidden(d).into_owned()),
                files: c.files,
            })
            .collect(),
        errors: v.errors,
        snippet: proposal_snippet(&v.proposals),
        proposals: v.proposals,
        files_cut: v.files_cut,
        max_files: state.config.limits.path_classes_tree_max_files,
    }))
}

#[derive(Template)]
#[template(path = "repo/settings_owners.html")]
struct OwnersSettings<'a> {
    ctx: PageCtx,
    header: RepoHeader,
    default_branch: String,
    files: Vec<OwnerFileRow>,
    has_errors: bool,
    unowned: Vec<slath_service::owner_checks::Unowned>,
    unowned_cut: bool,
    files_cut: bool,
    max_files: usize,
    stale: Vec<slath_service::owner_checks::Stale>,
    suggestions: Vec<SuggestionRow>,
    codeowners: Option<String>,
    /// The viewer may propose owner files (write access, not a bot).
    can_propose: bool,
    message: Option<&'a str>,
    errors: Vec<FieldError>,
}

struct OwnerFileRow {
    path: String,
    errors: Vec<String>,
    warnings: Vec<String>,
}

struct SuggestionRow {
    folder: String,
    people: Vec<(String, usize)>,
}

impl SuggestionRow {
    /// "alice (4), bob (1)".
    fn people_text(&self) -> String {
        self.people
            .iter()
            .map(|(n, k)| format!("{n} ({k})"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

async fn owners_page(
    state: &AppState,
    ctx: PageCtx,
    subject: &Subject,
    a: &RepoAccess,
    errors: Vec<FieldError>,
) -> Result<Response, AppError> {
    let v = state
        .services
        .repo_owners(subject, &a.repo.namespace, &a.repo.name)
        .await?;
    let can_propose = a.can(subject, Action::RepoPush)
        && !matches!(
            subject,
            Subject::User {
                kind: slath_core::authz::UserKind::Bot,
                ..
            }
        );
    let files: Vec<OwnerFileRow> = v
        .files
        .into_iter()
        .map(|(path, issues)| OwnerFileRow {
            path,
            errors: issues
                .iter()
                .filter(|i| i.level == "error")
                .map(|i| i.message.clone())
                .collect(),
            warnings: issues
                .iter()
                .filter(|i| i.level != "error")
                .map(|i| i.message.clone())
                .collect(),
        })
        .collect();
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let mut res = render(&OwnersSettings {
        header: RepoHeader::load(state, a, subject, "settings").await,
        ctx,
        default_branch: a.repo.default_branch.clone(),
        has_errors: files.iter().any(|f| !f.errors.is_empty()),
        files,
        unowned: v.unowned,
        unowned_cut: v.unowned_cut,
        files_cut: v.files_cut,
        max_files: state.config.limits.path_classes_tree_max_files,
        stale: v.stale,
        suggestions: v
            .suggestions
            .into_iter()
            .map(|x| SuggestionRow {
                folder: x.folder,
                people: x.people,
            })
            .collect(),
        codeowners: v.codeowners,
        can_propose,
        message: None,
        errors,
    });
    *res.status_mut() = status;
    Ok(res)
}

async fn settings_owners_page(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let a = settings_access(&state, &subject, &ns, &repo).await?;
    owners_page(&state, ctx, &subject, &a, Vec::new()).await
}

async fn propose_owners(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    match state
        .services
        .propose_owners_from_codeowners(&s.subject, &a.repo.namespace, &a.repo.name)
        .await
    {
        Ok(m) => Ok(Redirect::to(&format!(
            "/{}/{}/merge-requests/{}",
            a.repo.namespace, a.repo.name, m.number
        ))
        .into_response()),
        Err(ServiceError::Invalid(errors)) => {
            owners_page(&state, ctx, &s.subject, &a, errors).await
        }
        Err(e) => Err(e.into()),
    }
}

async fn settings_keys_page(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path((ns, repo)): Path<(String, String)>,
    Query(q): Query<StatusQuery>,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let a = settings_access(&state, &subject, &ns, &repo).await?;
    let empty = DeployKeyForm {
        title: String::new(),
        key: String::new(),
        can_push: None,
    };
    deploy_keys_page(
        &state,
        ctx,
        &subject,
        &a,
        status_message(q.status.as_deref()),
        Vec::new(),
        empty,
    )
    .await
}

async fn add_deploy_key(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path((ns, repo)): Path<(String, String)>,
    Form(f): Form<DeployKeyForm>,
) -> Result<Response, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    match state
        .services
        .add_deploy_key(
            &s.subject,
            true,
            (&a.repo.namespace, &a.repo.name),
            &f.title,
            &f.key,
            f.can_push.is_some(),
        )
        .await
    {
        Ok(_) => Ok(Redirect::to(&repo_url(&a, "/settings/keys?status=key-added")).into_response()),
        Err(ServiceError::Invalid(errors)) => {
            deploy_keys_page(&state, ctx, &s.subject, &a, None, errors, f).await
        }
        Err(e) => Err(e.into()),
    }
}

async fn remove_deploy_key(
    State(state): State<AppState>,
    Sudo(s): Sudo,
    Path((ns, repo, id)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    let id = id.parse().map_err(|_| AppError::not_found())?;
    state
        .services
        .remove_deploy_key(&s.subject, true, (&a.repo.namespace, &a.repo.name), id)
        .await?;
    Ok(Redirect::to(&repo_url(&a, "/settings/keys?status=key-removed")).into_response())
}

#[derive(Template)]
#[template(path = "repo/settings_protections.html")]
struct ProtectionsSettings<'a> {
    ctx: PageCtx,
    header: RepoHeader,
    rules: Vec<slath_db::protections::Protection>,
    /// Per rule: its required checks as text ("ci/build by bob; lint").
    checks: Vec<String>,
    /// Per rule: the bots it lets merge and push ("ci-bot, release-bot").
    bot_mergers: Vec<String>,
    /// Per rule: what needs an approval by a person ("deletes tests").
    fact_rules: Vec<String>,
    /// Per rule: its class rules as text ("migration by alice, acme/ops").
    class_rules: Vec<String>,
    /// Per rule: its tiers' names ("high, standard, docs"), empty without.
    tiers: Vec<String>,
    /// Per rule: the status that proposes a tier ("risk by eval-bot"), empty
    /// without.
    proposers: Vec<String>,
    /// Per rule: the team that may approve for any owner, empty without.
    owners_overrides: Vec<String>,
    /// What became of what landed lately, per rule and tier.
    outcomes: Vec<TierOutcome>,
    /// How many days those are, and in how many a change counts.
    outcome_days: (i32, u32),
    message: Option<&'a str>,
    errors: Vec<FieldError>,
    /// What the rule form shows.
    form: RuleValues,
    /// Built-in sensitive paths.
    sensitive_defaults: &'static [&'static str],
    /// Sensitive paths the instance adds.
    sensitive_instance: Vec<String>,
    /// The repository's own, one per line.
    sensitive_paths: String,
    /// The only person with write access, if there's exactly one.
    alone: Option<String>,
    /// What the rules require that can never be met on that person's
    /// merge requests.
    dead_ends: Vec<String>,
}

/// How the changes that landed under a tier turned out.
struct TierOutcome {
    /// "docs", or "docs (main)" if several rules have tiers.
    name: String,
    /// Whether a check proposed it.
    is_proposed: bool,
    bar: super::projects::ReadinessBar,
}

impl TierOutcome {
    async fn load(
        state: &AppState,
        a: &RepoAccess,
        rules: &[slath_db::protections::Protection],
    ) -> Result<Vec<Self>, AppError> {
        let all = state.services.rule_outcomes(a, rules).await?;
        let is_only = all.iter().filter(|of| !of.tiers.is_empty()).count() == 1;
        let mut shown = Vec::new();
        for (rule, of) in rules.iter().zip(all) {
            let tiers = of.tiers.into_iter().map(|t| (false, t));
            for (is_proposed, t) in tiers.chain(of.proposed.into_iter().map(|t| (true, t))) {
                let counts = [
                    ("done", t.held(), "held"),
                    ("changed", t.changed_again, "changed again"),
                    ("blocking", t.reverted, "reverted"),
                    ("unknown", t.open, "too recent to say"),
                    ("unknown", t.unknown, "too large to compare"),
                ];
                let tier = t.tier.unwrap_or_default();
                shown.push(Self {
                    name: match is_only {
                        true => tier,
                        false => format!("{tier} ({})", rule.pattern),
                    },
                    is_proposed,
                    bar: super::projects::ReadinessBar::of(&counts),
                });
            }
        }
        Ok(shown)
    }
}

impl ProtectionsSettings<'_> {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }
}

/// What the rule form holds: a new rule's defaults, a saved rule to
/// change, or what was sent when saving failed, so nothing is typed
/// twice.
struct RuleValues {
    /// The saved rule's pattern while changing one.
    editing: Option<String>,
    pattern: String,
    push_role: String,
    block_force_push: bool,
    block_deletion: bool,
    require_mr: bool,
    required_approvals: String,
    dismiss_stale_approvals: bool,
    dismiss_approvals_on_new_revision: bool,
    require_resolved_threads: bool,
    require_up_to_date: bool,
    bots_count_as_approvers: bool,
    fact_rules: Vec<String>,
    require_viewed_files: bool,
    /// One per line, `class by name, name`, as typed.
    class_rules: String,
    /// One tier per line, as typed.
    tiers: String,
    /// `risk by eval-bot`, as typed.
    proposed_tier: String,
    require_owners: bool,
    /// `org/team`, as typed.
    owners_override: String,
    single_maintainer: bool,
    bot_merge_allowlist: String,
    /// One per line, as typed.
    required_checks: String,
    statuses_on_head_ok: bool,
    ready_waits_for_checks: bool,
    merge_queue: bool,
    merge_queue_minutes: String,
    merge_queue_lanes: bool,
    /// `build/affected by build-bot`, as typed.
    merge_queue_targets: String,
    /// A number, as typed.
    merge_queue_batch: String,
}

/// How long an entry of the merge queue waits for its checks at most,
/// unless the form says otherwise.
const MERGE_QUEUE_MINUTES: &str = "120";

impl Default for RuleValues {
    fn default() -> Self {
        Self {
            editing: None,
            pattern: String::new(),
            push_role: "write".to_owned(),
            block_force_push: true,
            block_deletion: true,
            require_mr: false,
            required_approvals: "1".to_owned(),
            dismiss_stale_approvals: true,
            dismiss_approvals_on_new_revision: false,
            require_resolved_threads: false,
            require_up_to_date: false,
            bots_count_as_approvers: false,
            fact_rules: Vec::new(),
            require_viewed_files: false,
            class_rules: String::new(),
            tiers: String::new(),
            proposed_tier: String::new(),
            require_owners: false,
            owners_override: String::new(),
            single_maintainer: false,
            bot_merge_allowlist: String::new(),
            required_checks: String::new(),
            statuses_on_head_ok: true,
            ready_waits_for_checks: true,
            merge_queue: false,
            merge_queue_minutes: MERGE_QUEUE_MINUTES.to_owned(),
            merge_queue_lanes: false,
            merge_queue_targets: String::new(),
            merge_queue_batch: String::new(),
        }
    }
}

impl RuleValues {
    /// A saved rule, with its checks (`ci/build by bob`) and bots as the
    /// form writes them.
    fn of(
        r: &slath_db::protections::Protection,
        checks: &[String],
        bots: &str,
        classes: &[String],
        (tiers, proposed_tier, owners_override): (&str, &str, &str),
        queue_targets: &str,
    ) -> Self {
        Self {
            editing: Some(r.pattern.clone()),
            pattern: r.pattern.clone(),
            push_role: r.push_role.clone(),
            block_force_push: r.block_force_push,
            block_deletion: r.block_deletion,
            require_mr: r.require_mr,
            required_approvals: r.required_approvals.to_string(),
            dismiss_stale_approvals: r.dismiss_stale_approvals,
            dismiss_approvals_on_new_revision: r.dismiss_approvals_on_new_revision,
            require_resolved_threads: r.require_resolved_threads,
            require_up_to_date: r.require_up_to_date,
            bots_count_as_approvers: r.bots_count_as_approvers,
            fact_rules: r.fact_rules.clone(),
            require_viewed_files: r.require_viewed_files,
            class_rules: classes.join("\n"),
            tiers: tiers.to_owned(),
            proposed_tier: proposed_tier.to_owned(),
            require_owners: r.require_owners,
            owners_override: owners_override.to_owned(),
            single_maintainer: r.single_maintainer,
            bot_merge_allowlist: bots.to_owned(),
            required_checks: checks.join("\n"),
            statuses_on_head_ok: r.statuses_on_head_ok,
            ready_waits_for_checks: r.ready_waits_for_checks,
            merge_queue: r.merge_queue_minutes.is_some(),
            merge_queue_minutes: r
                .merge_queue_minutes
                .map_or(MERGE_QUEUE_MINUTES.to_owned(), |m| m.to_string()),
            merge_queue_lanes: r.merge_queue_lanes,
            merge_queue_targets: queue_targets.to_owned(),
            merge_queue_batch: r
                .merge_queue_batch
                .map(|n| n.to_string())
                .unwrap_or_default(),
        }
    }

    /// What was sent.
    fn sent(f: &RuleForm, facts: Vec<String>) -> Self {
        Self {
            editing: None,
            pattern: f.pattern.clone(),
            push_role: f.push_role.clone(),
            block_force_push: f.block_force_push.is_some(),
            block_deletion: f.block_deletion.is_some(),
            require_mr: f.require_mr.is_some(),
            required_approvals: f.required_approvals.clone(),
            dismiss_stale_approvals: f.dismiss_stale_approvals.is_some(),
            dismiss_approvals_on_new_revision: f.dismiss_approvals_on_new_revision.is_some(),
            require_resolved_threads: f.require_resolved_threads.is_some(),
            require_up_to_date: f.require_up_to_date.is_some(),
            bots_count_as_approvers: f.bots_count_as_approvers.is_some(),
            fact_rules: facts,
            require_viewed_files: f.require_viewed_files.is_some(),
            class_rules: f.class_rules.clone(),
            tiers: f.tiers.clone(),
            proposed_tier: f.proposed_tier.clone(),
            require_owners: f.require_owners.is_some(),
            owners_override: f.owners_override.clone(),
            single_maintainer: f.single_maintainer.is_some(),
            bot_merge_allowlist: f.bot_merge_allowlist.clone(),
            required_checks: f.required_checks.clone(),
            statuses_on_head_ok: f.statuses_on_head_ok.is_some(),
            ready_waits_for_checks: f.ready_waits_for_checks.is_some(),
            merge_queue: f.merge_queue.is_some(),
            merge_queue_minutes: f.merge_queue_minutes.clone(),
            merge_queue_lanes: f.merge_queue_lanes.is_some(),
            merge_queue_targets: f.merge_queue_targets.clone(),
            merge_queue_batch: f.merge_queue_batch.clone(),
        }
    }

    fn has_fact(&self, rule: &str) -> bool {
        self.fact_rules.iter().any(|f| f == rule)
    }

    /// Whether the stricter review it asks for is shown unfolded.
    fn stricter(&self) -> bool {
        !self.fact_rules.is_empty()
            || self.require_viewed_files
            || !self.class_rules.is_empty()
            || self.require_owners
            || !self.owners_override.is_empty()
    }
}

/// The form's state: a saved rule to change (by ID), or what was sent.
enum RuleState {
    Edit(Option<String>),
    Sent(Box<RuleValues>),
}

async fn protections_page(
    state: &AppState,
    ctx: PageCtx,
    subject: &Subject,
    a: &RepoAccess,
    message: Option<&str>,
    errors: Vec<FieldError>,
    // What the forms held: the rule, the sensitive paths.
    (rule, sensitive): (RuleState, Option<String>),
) -> Result<Response, AppError> {
    let rules = state
        .services
        .protections(subject, &a.repo.namespace, &a.repo.name)
        .await?;
    let current = state
        .services
        .repo_sensitive_paths(subject, &a.repo.namespace, &a.repo.name)
        .await?;
    let sensitive_instance = current.instance().to_vec();
    let sensitive_paths = sensitive.unwrap_or_else(|| current.extra().join("\n"));
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let mut check_lines: Vec<Vec<String>> = Vec::new();
    let mut bot_mergers = Vec::new();
    let fact_rules = rules
        .iter()
        .map(|r| {
            r.fact_rules
                .iter()
                .map(|f| slath_service::protections::fact_rule_phrase(f))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .collect();
    let mut class_lines: Vec<Vec<String>> = Vec::new();
    let mut tier_lines: Vec<String> = Vec::new();
    let mut tier_names: Vec<String> = Vec::new();
    let mut proposers: Vec<String> = Vec::new();
    let mut override_names: Vec<String> = Vec::new();
    let mut queue_targets: Vec<String> = Vec::new();
    for r in &rules {
        override_names.push(
            state
                .services
                .owners_override_name(r)
                .await?
                .unwrap_or_default(),
        );
        let tiers = state.services.tier_names(r).await?;
        tier_names.push(
            slath_core::tiers::ordered(&tiers, 0)
                .iter()
                .map(|t| {
                    if t.approvals == Some(0) {
                        format!("{} (merges without human review)", t.name)
                    } else {
                        t.name.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join(", "),
        );
        tier_lines.push(slath_core::tiers::format(&tiers));
        let as_typed = |check: Option<(String, Vec<String>)>| match check {
            Some((context, by)) if by.is_empty() => context,
            Some((context, by)) => format!("{context} by {}", by.join(", ")),
            None => String::new(),
        };
        proposers.push(as_typed(state.services.proposer_names(r).await?));
        queue_targets.push(as_typed(state.services.queue_target_names(r).await?));
        class_lines.push(
            state
                .services
                .class_rule_names(r)
                .await?
                .into_iter()
                .map(|(class, who)| format!("{class} by {}", who.join(", ")))
                .collect(),
        );
        bot_mergers.push(state.services.bot_merger_names(r).await?.join(", "));
        let names = state.services.reporter_names(r).await?;
        let scopes = slath_service::protections::applies_to_words(r);
        check_lines.push(
            r.required_status_contexts
                .iter()
                .map(|c| {
                    let mut line = c.clone();
                    if r.status_skipped_ok.contains(c) {
                        line.push_str(" or skipped");
                    }
                    if let Some(n) = names.get(c).filter(|n| !n.is_empty()) {
                        line = format!("{line} by {}", n.join(", "));
                    }
                    if let Some(w) = scopes.get(c).filter(|w| !w.is_empty()) {
                        line = format!("{line} when {}", w.join(", "));
                    }
                    line
                })
                .collect::<Vec<_>>(),
        );
    }
    let checks = check_lines.iter().map(|l| l.join("; ")).collect();
    let form = match rule {
        RuleState::Sent(v) => *v,
        RuleState::Edit(id) => id
            .and_then(|id| rules.iter().position(|r| r.id.to_string() == id))
            .map(|i| {
                RuleValues::of(
                    &rules[i],
                    &check_lines[i],
                    &bot_mergers[i],
                    &class_lines[i],
                    (&tier_lines[i], &proposers[i], &override_names[i]),
                    &queue_targets[i],
                )
            })
            .unwrap_or_default(),
    };
    let (alone, dead_ends) = state.services.protection_dead_ends(a, &rules).await?;
    let mut res = render(&ProtectionsSettings {
        outcomes: TierOutcome::load(state, a, &rules).await?,
        outcome_days: (slath_service::outcomes::DAYS, state.services.outcome_days()),
        alone,
        dead_ends,
        ctx,
        header: RepoHeader::load(state, a, subject, "settings").await,
        checks,
        bot_mergers,
        fact_rules,
        class_rules: class_lines.iter().map(|l| l.join("; ")).collect(),
        tiers: tier_names,
        proposers,
        owners_overrides: override_names,
        rules,
        message,
        errors,
        form,
        sensitive_defaults: slath_core::sensitive_paths::DEFAULTS,
        sensitive_instance,
        sensitive_paths,
    });
    *res.status_mut() = status;
    Ok(res)
}

#[derive(Deserialize)]
struct ProtectionsQuery {
    status: Option<String>,
    /// A rule's ID: the form opens with that rule to change it.
    edit: Option<String>,
}

async fn settings_protections_page(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path((ns, repo)): Path<(String, String)>,
    Query(q): Query<ProtectionsQuery>,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let a = settings_access(&state, &subject, &ns, &repo).await?;
    protections_page(
        &state,
        ctx,
        &subject,
        &a,
        status_message(q.status.as_deref()),
        Vec::new(),
        (RuleState::Edit(q.edit), None),
    )
    .await
}

#[derive(Deserialize)]
struct RuleForm {
    #[serde(default)]
    pattern: String,
    #[serde(default)]
    push_role: String,
    block_force_push: Option<String>,
    block_deletion: Option<String>,
    require_mr: Option<String>,
    #[serde(default)]
    required_approvals: String,
    dismiss_stale_approvals: Option<String>,
    require_resolved_threads: Option<String>,
    require_up_to_date: Option<String>,
    bots_count_as_approvers: Option<String>,
    /// One per line: `context`, optionally followed by `by name, name`
    /// and `when name, glob`.
    #[serde(default)]
    required_checks: String,
    statuses_on_head_ok: Option<String>,
    dismiss_approvals_on_new_revision: Option<String>,
    ready_waits_for_checks: Option<String>,
    single_maintainer: Option<String>,
    /// One checkbox per fact that needs an approval by a person (a form
    /// can't repeat a name into a list here).
    fact_outside_scope: Option<String>,
    fact_dependencies: Option<String>,
    fact_deleted_tests: Option<String>,
    fact_added_binaries: Option<String>,
    fact_mode_changes: Option<String>,
    fact_hidden_characters: Option<String>,
    fact_secrets: Option<String>,
    fact_bot_sign_offs: Option<String>,
    require_viewed_files: Option<String>,
    /// One per line: `class by name, name`.
    #[serde(default)]
    class_rules: String,
    /// One tier per line (`slath_core::tiers::parse`).
    #[serde(default)]
    tiers: String,
    /// `risk by eval-bot`: the check that proposes a tier.
    #[serde(default)]
    proposed_tier: String,
    require_owners: Option<String>,
    /// `org/team`, or empty.
    #[serde(default)]
    owners_override: String,
    /// Bot names, separated by commas or spaces.
    #[serde(default)]
    bot_merge_allowlist: String,
    merge_queue: Option<String>,
    #[serde(default)]
    merge_queue_minutes: String,
    merge_queue_lanes: Option<String>,
    /// The check that reports affected targets.
    #[serde(default)]
    merge_queue_targets: String,
    #[serde(default)]
    merge_queue_batch: String,
}

/// Parses the required checks field: one per line, `context`, optionally
/// with `or skipped`, `by name, name`, and `when name, glob`, in this order.
fn parse_required_checks(text: &str) -> Vec<slath_service::protections::CheckInput> {
    let list = |s: &str| -> Vec<String> {
        s.split(',')
            .map(str::trim)
            .filter(|w| !w.is_empty())
            .map(str::to_owned)
            .collect()
    };
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| {
            let (head, when) = l.split_once(" when ").unwrap_or((l, ""));
            let (context, by) = head.split_once(" by ").unwrap_or((head, ""));
            let required = context.trim_end().strip_suffix(" or skipped");
            slath_service::protections::CheckInput {
                context: required.unwrap_or(context).trim().to_owned(),
                reporters: list(by),
                when: list(when),
                skipped_ok: required.is_some(),
                ..Default::default()
            }
        })
        .collect()
}

/// Parses the path class field: one per line, `class by name, name`.
fn parse_checks(text: &str) -> Vec<(String, Vec<String>)> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| match l.split_once(" by ") {
            Some((c, who)) => (
                c.trim().to_owned(),
                who.split(',')
                    .map(|w| w.trim().to_owned())
                    .filter(|w| !w.is_empty())
                    .collect(),
            ),
            None => (l.to_owned(), Vec::new()),
        })
        .collect()
}

async fn save_protection(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): Path<(String, String)>,
    Form(f): Form<RuleForm>,
) -> Result<Response, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    let facts: Vec<String> = [
        ("outside_scope", &f.fact_outside_scope),
        ("dependencies", &f.fact_dependencies),
        ("deleted_tests", &f.fact_deleted_tests),
        ("added_binaries", &f.fact_added_binaries),
        ("mode_changes", &f.fact_mode_changes),
        ("hidden_characters", &f.fact_hidden_characters),
        ("secrets", &f.fact_secrets),
        ("bot_sign_offs", &f.fact_bot_sign_offs),
    ]
    .into_iter()
    .filter(|(_, v)| v.is_some())
    .map(|(n, _)| n.to_owned())
    .collect();
    let tiers = match slath_core::tiers::parse(&f.tiers) {
        Ok(t) => t,
        Err(e) => {
            let sent = RuleState::Sent(Box::new(RuleValues::sent(&f, facts)));
            let errors = vec![FieldError {
                field: "tiers".to_owned(),
                code: "invalid".to_owned(),
                message: e.to_string(),
            }];
            return protections_page(&state, ctx, &s.subject, &a, None, errors, (sent, None)).await;
        }
    };
    match state
        .services
        .set_protection(
            &s.subject,
            &a.repo.namespace,
            &a.repo.name,
            slath_service::protections::RuleInput {
                pattern: f.pattern.clone(),
                block_force_push: f.block_force_push.is_some(),
                block_deletion: f.block_deletion.is_some(),
                require_mr: f.require_mr.is_some(),
                push_role: f.push_role.clone(),
                // Empty is the default, 1; anything else that isn't a
                // number from 0 to 20 is reported by the service.
                required_approvals: match f.required_approvals.trim() {
                    "" => 1,
                    n => n.parse().unwrap_or(-1),
                },
                dismiss_stale_approvals: f.dismiss_stale_approvals.is_some(),
                require_resolved_threads: f.require_resolved_threads.is_some(),
                require_up_to_date: f.require_up_to_date.is_some(),
                bots_count_as_approvers: f.bots_count_as_approvers.is_some(),
                required_checks: parse_required_checks(&f.required_checks),
                statuses_on_head_ok: f.statuses_on_head_ok.is_some(),
                dismiss_approvals_on_new_revision: f.dismiss_approvals_on_new_revision.is_some(),
                ready_waits_for_checks: f.ready_waits_for_checks.is_some(),
                single_maintainer: f.single_maintainer.is_some(),
                fact_rules: facts.clone(),
                require_viewed_files: f.require_viewed_files.is_some(),
                class_rules: parse_checks(&f.class_rules),
                tiers,
                proposed_tier: parse_required_checks(&f.proposed_tier).pop(),
                require_owners: f.require_owners.is_some(),
                owners_override: f.owners_override.clone(),
                // Something that isn't a number is reported by the service.
                merge_queue_minutes: f.merge_queue.is_some().then(|| {
                    let given = f.merge_queue_minutes.trim();
                    let given = if given.is_empty() {
                        MERGE_QUEUE_MINUTES
                    } else {
                        given
                    };
                    given.parse().unwrap_or(-1)
                }),
                merge_queue_lanes: f.merge_queue.is_some() && f.merge_queue_lanes.is_some(),
                merge_queue_targets: parse_required_checks(&f.merge_queue_targets)
                    .pop()
                    .filter(|_| f.merge_queue.is_some()),
                merge_queue_batch: Some(f.merge_queue_batch.trim())
                    .filter(|given| f.merge_queue.is_some() && !given.is_empty())
                    .map(|given| given.parse().unwrap_or(-1)),
                bot_merge_allowlist: f
                    .bot_merge_allowlist
                    .split(|c: char| c == ',' || c.is_whitespace())
                    .filter(|n| !n.is_empty())
                    .map(str::to_owned)
                    .collect(),
            },
        )
        .await
    {
        Ok(()) => Ok(
            Redirect::to(&repo_url(&a, "/settings/protections?status=rule-saved")).into_response(),
        ),
        Err(ServiceError::Invalid(errors)) => {
            let sent = RuleState::Sent(Box::new(RuleValues::sent(&f, facts)));
            protections_page(&state, ctx, &s.subject, &a, None, errors, (sent, None)).await
        }
        Err(e) => Err(e.into()),
    }
}

#[derive(Deserialize)]
struct SensitivePathsForm {
    /// One glob per line.
    #[serde(default)]
    paths: String,
}

async fn save_sensitive_paths(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): Path<(String, String)>,
    Form(f): Form<SensitivePathsForm>,
) -> Result<Response, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    let globs: Vec<String> = f.paths.lines().map(str::to_owned).collect();
    match state
        .services
        .set_sensitive_paths(&s.subject, &a.repo.namespace, &a.repo.name, &globs)
        .await
    {
        Ok(_) => Ok(Redirect::to(&repo_url(
            &a,
            "/settings/protections?status=sensitive-saved#sensitive-paths",
        ))
        .into_response()),
        Err(ServiceError::Invalid(errors)) => {
            protections_page(
                &state,
                ctx,
                &s.subject,
                &a,
                None,
                errors,
                (RuleState::Edit(None), Some(f.paths)),
            )
            .await
        }
        Err(e) => Err(e.into()),
    }
}

async fn delete_protection(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, id)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    let id = id.parse().map_err(|_| AppError::not_found())?;
    state
        .services
        .delete_protection(&s.subject, &a.repo.namespace, &a.repo.name, id)
        .await?;
    Ok(Redirect::to(&repo_url(&a, "/settings/protections?status=rule-removed")).into_response())
}

#[derive(Deserialize)]
struct TeamAccessForm {
    #[serde(default)]
    team: String,
    #[serde(default)]
    role: String,
}

async fn set_team(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): Path<(String, String)>,
    Form(f): Form<TeamAccessForm>,
) -> Result<Response, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    let role = ROLES
        .iter()
        .find(|(n, _)| *n == f.role)
        .map_or(Role::Read, |(_, r)| *r);
    let alone = state.services.one_maintainer_in_effect(&a).await?;
    match state
        .services
        .set_repo_team(
            &s.subject,
            &a.repo.namespace,
            &a.repo.name,
            &f.team,
            Some(role),
        )
        .await
    {
        Ok(()) => {
            let status = if alone && !state.services.one_maintainer_in_effect(&a).await? {
                "team-saved-policy-ended"
            } else {
                "team-saved"
            };
            Ok(
                Redirect::to(&repo_url(&a, &format!("/settings/access?status={status}")))
                    .into_response(),
            )
        }
        Err(ServiceError::Invalid(errors)) => {
            access_page(&state, ctx, &s.subject, &a, None, errors, String::new()).await
        }
        Err(e) => Err(e.into()),
    }
}

async fn remove_team(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, team)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    state
        .services
        .set_repo_team(&s.subject, &a.repo.namespace, &a.repo.name, &team, None)
        .await?;
    Ok(Redirect::to(&repo_url(&a, "/settings/access?status=team-removed")).into_response())
}

#[derive(Template)]
#[template(path = "repo/settings_danger.html")]
struct DangerSettings {
    ctx: PageCtx,
    header: RepoHeader,
    full_name: String,
    error: Option<&'static str>,
}

async fn settings_danger(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let a = settings_access(&state, &subject, &ns, &repo).await?;
    Ok(render(&DangerSettings {
        header: RepoHeader::load(&state, &a, &subject, "settings").await,
        full_name: format!("{}/{}", a.repo.namespace, a.repo.name),
        ctx,
        error: None,
    }))
}

#[derive(Deserialize)]
struct DeleteForm {
    #[serde(default)]
    confirm: String,
}

async fn delete_repo(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path((ns, repo)): Path<(String, String)>,
    Form(f): Form<DeleteForm>,
) -> Result<Response, AppError> {
    let a = settings_access(&state, &s.subject, &ns, &repo).await?;
    let full_name = format!("{}/{}", a.repo.namespace, a.repo.name);
    if !f.confirm.trim().eq_ignore_ascii_case(&full_name) {
        let mut res = render(&DangerSettings {
            header: RepoHeader::load(&state, &a, &s.subject, "settings").await,
            full_name,
            ctx,
            error: Some("Type the repository’s full name to confirm."),
        });
        *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
        return Ok(res);
    }
    state.services.delete_repo(&s.subject, true, &a).await?;
    Ok(Redirect::to(&format!("/{}", a.repo.namespace)).into_response())
}

pub fn router() -> Router<AppState> {
    use axum::routing::{get, post};
    Router::new()
        .route_as("/-/new", Access::Account, get(new_repo).post(create_repo))
        .route_as("/{ns}/{repo}", Access::Resource, get(repo_home))
        .route_as(
            "/{ns}/{repo}/settings",
            Access::Resource,
            get(|Path((ns, repo)): Path<(String, String)>| async move {
                Redirect::to(&format!("/{ns}/{repo}/settings/general"))
            }),
        )
        .route_as(
            "/{ns}/{repo}/settings/general",
            Access::Resource,
            get(settings_general).post(save_general),
        )
        .route_as(
            "/{ns}/{repo}/settings/visibility",
            Access::Resource,
            post(save_visibility),
        )
        .route_as(
            "/{ns}/{repo}/settings/push-protection",
            Access::Resource,
            post(save_push_protection),
        )
        .route_as(
            "/{ns}/{repo}/settings/merge-requests",
            Access::Resource,
            post(save_merge_request_settings),
        )
        .route_as(
            "/{ns}/{repo}/settings/private-reports",
            Access::Resource,
            post(save_private_reports),
        )
        .route_as(
            "/{ns}/{repo}/settings/issues",
            Access::Resource,
            post(save_issues),
        )
        .route_as(
            "/{ns}/{repo}/settings/context",
            Access::Resource,
            post(save_context_settings),
        )
        .route_as(
            "/{ns}/{repo}/settings/rename",
            Access::Resource,
            post(rename),
        )
        .route_as(
            "/{ns}/{repo}/settings/state/{op}",
            Access::Resource,
            post(archive),
        )
        .route_as(
            "/{ns}/{repo}/settings/access",
            Access::Resource,
            get(settings_access_page).post(add_collaborator),
        )
        .route_as(
            "/{ns}/{repo}/settings/access/{user}/remove",
            Access::Resource,
            post(remove_collaborator),
        )
        .route_as(
            "/{ns}/{repo}/settings/keys",
            Access::Resource,
            get(settings_keys_page).post(add_deploy_key),
        )
        .route_as(
            "/{ns}/{repo}/settings/keys/{id}/delete",
            Access::Resource,
            post(remove_deploy_key),
        )
        .route_as(
            "/{ns}/{repo}/settings/protections",
            Access::Resource,
            get(settings_protections_page).post(save_protection),
        )
        .route_as(
            "/{ns}/{repo}/settings/path-classes",
            Access::Resource,
            get(settings_path_classes_page),
        )
        .route_as(
            "/{ns}/{repo}/settings/owners",
            Access::Resource,
            get(settings_owners_page),
        )
        .route_as(
            "/{ns}/{repo}/settings/owners/from-codeowners",
            Access::Resource,
            axum::routing::post(propose_owners),
        )
        .route_as(
            "/{ns}/{repo}/settings/sensitive-paths",
            Access::Resource,
            post(save_sensitive_paths),
        )
        .route_as(
            "/{ns}/{repo}/settings/protections/{id}/delete",
            Access::Resource,
            post(delete_protection),
        )
        .route_as(
            "/{ns}/{repo}/settings/access/teams",
            Access::Resource,
            post(set_team),
        )
        .route_as(
            "/{ns}/{repo}/settings/access/teams/{team}/remove",
            Access::Resource,
            post(remove_team),
        )
        .route_as(
            "/{ns}/{repo}/settings/danger",
            Access::Resource,
            get(settings_danger).post(delete_repo),
        )
}
