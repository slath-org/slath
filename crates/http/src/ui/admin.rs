// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Site administration pages (`/-/admin/…`) and the organization audit log.
//! Everyone but site administrators gets "not found".

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Form, Router};
use serde::Deserialize;
use slath_core::Secret;
use slath_core::authz::{RepoState, Subject, UserState};
use slath_service::{FieldError, ServiceError};

use super::issues::enc;
use super::settings::error_for;
use super::{PageCtx, Time, render};
use crate::AppState;
use crate::attachments::unreadable;
use crate::auth::{MaybeSession, Sudo};
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

const PER_PAGE: usize = 100;

#[derive(Deserialize, Default)]
struct ListQuery {
    status: Option<String>,
}

pub(super) fn status_message(s: Option<&str>) -> Option<&'static str> {
    Some(match s? {
        "created" => "User created.",
        "suspended" => "User suspended. Their sessions and tokens were revoked.",
        "unsuspended" => "User reactivated.",
        "hidden" => "The account is suspended, and what it wrote is hidden.",
        "shown" => "What the account wrote is shown again.",
        "admin-granted" => "Site administration granted.",
        "admin-revoked" => "Site administration revoked.",
        "restored" => "Repository restored.",
        "paused" => "Background migration paused after its current batch.",
        "resumed" => "Background migration resumed.",
        "retried" => "Background migration will run again.",
        "email-queued" => "Test message queued. Failures show up as dead jobs below.",
        "logo-saved" => "Logo saved. Every page shows it now.",
        "logo-reset" => "The Slath logo is back.",
        _ => return None,
    })
}

struct UserRow {
    name: String,
    display_name: Option<String>,
    email: String,
    admin: bool,
    suspended: bool,
    /// What they wrote is hidden.
    hidden: bool,
    created: Time,
}

#[derive(Template)]
#[template(path = "admin/users.html")]
struct UsersPage<'a> {
    ctx: PageCtx,
    section: &'static str,
    users: Vec<UserRow>,
    message: Option<&'a str>,
    errors: Vec<FieldError>,
    username: String,
    email: String,
    password: Option<String>,
}

impl UsersPage<'_> {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }
}

/// The create-user form's state, and the generated password after success.
#[derive(Default)]
struct Draft {
    errors: Vec<FieldError>,
    username: String,
    email: String,
    password: Option<String>,
}

async fn users_page(
    state: &AppState,
    ctx: PageCtx,
    subject: &Subject,
    message: Option<&str>,
    draft: Draft,
) -> Result<Response, AppError> {
    let Draft {
        errors,
        username,
        email,
        password,
    } = draft;
    let hidden = state.services.hidden_accounts(subject).await?;
    let users = state
        .services
        .admin_users(subject, 0, 1000)
        .await?
        .into_iter()
        .map(|u| UserRow {
            suspended: u.state == UserState::Suspended,
            hidden: hidden.contains(&u.id),
            name: u.name,
            display_name: u.display_name,
            email: u.email.unwrap_or_default(),
            admin: u.is_admin,
            created: u.created_at.into(),
        })
        .collect();
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let mut res = render(&UsersPage {
        ctx,
        section: "users",
        users,
        message,
        errors,
        username,
        email,
        password,
    });
    *res.status_mut() = status;
    Ok(res)
}

async fn users(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Query(q): Query<ListQuery>,
) -> Result<Response, AppError> {
    users_page(
        &state,
        ctx,
        &session.subject(),
        status_message(q.status.as_deref()),
        Draft::default(),
    )
    .await
}

#[derive(Deserialize)]
struct NewUserForm {
    #[serde(default)]
    username: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    admin: Option<String>,
}

async fn create_user(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Form(f): Form<NewUserForm>,
) -> Result<Response, AppError> {
    state.services.require_site_admin(&s.subject)?;
    // The administrator hands this one-time password to the user.
    let bytes = slath_auth::token::random_bytes::<18>().map_err(|e| AppError::internal(&e))?;
    let password = crate::auth::b64url(&bytes);
    let result = state
        .services
        .create_account(
            &s.subject,
            slath_service::accounts::NewAccount {
                username: f.username.clone(),
                email: (!f.email.trim().is_empty()).then(|| f.email.clone()),
                display_name: None,
                password: Some(Secret::new(password.clone())),
                is_admin: f.admin.is_some(),
            },
        )
        .await;
    match result {
        Ok(_) => {
            let mut res = users_page(
                &state,
                ctx,
                &s.subject,
                Some("User created. Give them this password; it won't be shown again."),
                Draft {
                    password: Some(password),
                    ..Draft::default()
                },
            )
            .await?;
            res.headers_mut().insert(
                axum::http::header::CACHE_CONTROL,
                axum::http::HeaderValue::from_static("no-store"),
            );
            Ok(res)
        }
        Err(ServiceError::Invalid(errors)) => {
            let draft = Draft {
                errors,
                username: f.username,
                email: f.email,
                password: None,
            };
            users_page(&state, ctx, &s.subject, None, draft).await
        }
        Err(e) => Err(e.into()),
    }
}

#[derive(Default, Deserialize)]
struct BackForm {
    /// The list the button is in, if not that of the accounts.
    #[serde(default)]
    back: String,
}

async fn user_action(
    State(state): State<AppState>,
    Sudo(s): Sudo,
    Path((name, op)): Path<(String, String)>,
    Form(f): Form<BackForm>,
) -> Result<Response, AppError> {
    let svc = &state.services;
    let status = match op.as_str() {
        "suspend" => svc
            .admin_set_suspended(&s.subject, true, &name, true)
            .await
            .map(|()| "suspended"),
        "unsuspend" => svc
            .admin_set_suspended(&s.subject, true, &name, false)
            .await
            .map(|()| "unsuspended"),
        "suspend-and-hide" => {
            svc.admin_set_suspended(&s.subject, true, &name, true)
                .await?;
            svc.admin_set_hidden(&s.subject, true, &name, true)
                .await
                .map(|()| "hidden")
        }
        "show" => svc
            .admin_set_hidden(&s.subject, true, &name, false)
            .await
            .map(|()| "shown"),
        "grant-admin" => svc
            .admin_set_admin(&s.subject, true, &name, true)
            .await
            .map(|()| "admin-granted"),
        "revoke-admin" => svc
            .admin_set_admin(&s.subject, true, &name, false)
            .await
            .map(|()| "admin-revoked"),
        _ => return Err(AppError::not_found()),
    }?;
    let list = match f.back.as_str() {
        "reported" => "reported",
        _ => "users",
    };
    Ok(Redirect::to(&format!("/-/admin/{list}?status={status}")).into_response())
}

struct OrgRow {
    name: String,
    display_name: Option<String>,
    created: Time,
}

#[derive(Template)]
#[template(path = "admin/orgs.html")]
struct OrgsPage {
    ctx: PageCtx,
    section: &'static str,
    orgs: Vec<OrgRow>,
}

async fn orgs(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
) -> Result<Response, AppError> {
    let orgs = state
        .services
        .admin_orgs(&session.subject(), 0, 1000)
        .await?
        .into_iter()
        .map(|o| OrgRow {
            name: o.name,
            display_name: o.display_name,
            created: o.created_at.into(),
        })
        .collect();
    Ok(render(&OrgsPage {
        ctx,
        section: "orgs",
        orgs,
    }))
}

struct RepoRow {
    id: String,
    full_name: String,
    visibility: &'static str,
    state: &'static str,
    deleted: Option<Time>,
    size: i64,
}

#[derive(Template)]
#[template(path = "admin/repos.html")]
struct ReposPage<'a> {
    ctx: PageCtx,
    section: &'static str,
    repos: Vec<RepoRow>,
    message: Option<&'a str>,
}

async fn repos(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Query(q): Query<ListQuery>,
) -> Result<Response, AppError> {
    let repos = state
        .services
        .admin_repos(&session.subject(), 0, 1000)
        .await?
        .into_iter()
        .map(|r| RepoRow {
            id: r.id.to_string(),
            full_name: format!("{}/{}", r.namespace, r.name),
            visibility: slath_db::repos::visibility_str(r.visibility),
            state: match r.state {
                RepoState::Active => "Active",
                RepoState::Archived => "Archived",
                RepoState::Deleting => "Deleted",
                RepoState::Locked => "Locked (lost parent access)",
            },
            deleted: r.deleted_at.map(Into::into),
            size: r.size_bytes,
        })
        .collect();
    Ok(render(&ReposPage {
        ctx,
        section: "repos",
        repos,
        message: status_message(q.status.as_deref()),
    }))
}

async fn restore(
    State(state): State<AppState>,
    Sudo(s): Sudo,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    state.services.require_site_admin(&s.subject)?;
    let id = id.parse().map_err(|_| AppError::not_found())?;
    state.services.restore_repo(&s.subject, id).await?;
    Ok(Redirect::to("/-/admin/repos?status=restored").into_response())
}

struct EventRow {
    time: Time,
    /// None for Slath itself or a deleted account.
    actor: Option<String>,
    ip: String,
    action: String,
    /// What kind of thing it's about, in words.
    target_kind: String,
    /// Its name and its page; None if it has no name or is gone.
    target: Option<(String, String)>,
    /// Its ID, shown only without a name.
    target_id: String,
    /// The details as names and values.
    data: Vec<(String, String)>,
    /// Those that fold, if there are many.
    more: Vec<(String, String)>,
}

impl EventRow {
    fn more_label(&self) -> String {
        format!("{} more", self.more.len())
    }
}

/// How many details an event shows without folding any.
const DETAILS_SHOWN: usize = 6;

/// The details of an event as names and values. A value that's empty or
/// not set says so: that something was cleared is what the event is about.
/// Values that contain more than one thing stay JSON, except lists of words.
fn audit_details(data: &serde_json::Value) -> Vec<(String, String)> {
    fn text(v: &serde_json::Value) -> String {
        match v {
            serde_json::Value::Null => "none".to_owned(),
            serde_json::Value::Array(a) if a.is_empty() => "none".to_owned(),
            serde_json::Value::Object(o) if o.is_empty() => "none".to_owned(),
            serde_json::Value::String(s) if !s.is_empty() => s.clone(),
            serde_json::Value::Array(a) if a.iter().all(serde_json::Value::is_string) => {
                let words: Vec<_> = a.iter().filter_map(serde_json::Value::as_str).collect();
                words.join(", ")
            }
            v => v.to_string(),
        }
    }
    match data {
        serde_json::Value::Object(map) => map
            .iter()
            .map(|(k, v)| (k.replace('_', " "), text(v)))
            .collect(),
        serde_json::Value::Null => Vec::new(),
        v => vec![(String::new(), text(v))],
    }
}

/// Splits many details into those that say which thing it is, such as the
/// branches a rule is for, and the rest.
fn fold_details(all: Vec<(String, String)>) -> (Vec<(String, String)>, Vec<(String, String)>) {
    if all.len() <= DETAILS_SHOWN {
        return (all, Vec::new());
    }
    all.into_iter()
        .partition(|(k, _)| matches!(k.as_str(), "name" | "number" | "pattern" | "tag"))
}

/// The page of what an audit event is about, from its kind and name.
fn audit_target(kind: &str, name: String) -> (String, String) {
    let href = match (kind, name.rsplit_once('!')) {
        ("merge_request", Some((repo, number))) => format!("/{repo}/merge-requests/{number}"),
        _ => format!("/{name}"),
    };
    (name, href)
}

#[derive(Template)]
#[template(path = "admin/audit.html")]
struct AuditPage {
    ctx: PageCtx,
    section: &'static str,
    events: Vec<EventRow>,
    action: String,
    actor: String,
    /// Set for an organization's audit log.
    org: Option<String>,
    page: usize,
    next: bool,
}

impl AuditPage {
    /// Page `number` with the same filters.
    fn page_href(&self, number: usize) -> String {
        let (action, actor) = (enc(&self.action), enc(&self.actor));
        format!("?action={action}&actor={actor}&page={number}")
    }

    /// The page with newer entries; empty on the first.
    fn newer(&self) -> String {
        if self.page > 1 {
            self.page_href(self.page - 1)
        } else {
            String::new()
        }
    }

    /// The page with older entries; empty on the last.
    fn older(&self) -> String {
        if self.next {
            self.page_href(self.page + 1)
        } else {
            String::new()
        }
    }
}

#[derive(Deserialize, Default)]
struct AuditQuery {
    action: Option<String>,
    actor: Option<String>,
    page: Option<usize>,
}

async fn audit_page(
    state: &AppState,
    ctx: PageCtx,
    subject: &Subject,
    q: AuditQuery,
    org: Option<(String, uuid::Uuid)>,
) -> Result<Response, AppError> {
    let page = q.page.unwrap_or(1).clamp(1, 1000);
    let filter = slath_db::audit::Filter {
        action: q.action.clone().filter(|a| !a.trim().is_empty()),
        actor: q.actor.clone().filter(|a| !a.trim().is_empty()),
        org_id: org.as_ref().map(|(_, id)| *id),
    };
    let mut events = state
        .services
        .audit_events(subject, &filter, (page - 1) * PER_PAGE, PER_PAGE + 1)
        .await?;
    let next = events.len() > PER_PAGE;
    events.truncate(PER_PAGE);
    Ok(render(&AuditPage {
        ctx,
        section: "audit",
        events: events
            .into_iter()
            .map(|e| (fold_details(audit_details(&e.data)), e))
            .map(|((data, more), e)| EventRow {
                time: e.created_at.into(),
                actor: e.actor,
                ip: e.actor_ip.unwrap_or_default(),
                action: e.action,
                target: e.target_name.map(|n| audit_target(&e.target_kind, n)),
                target_kind: e.target_kind.replace('_', " "),
                target_id: e.target_id.map(|t| t.to_string()).unwrap_or_default(),
                data,
                more,
            })
            .collect(),
        action: q.action.unwrap_or_default(),
        actor: q.actor.unwrap_or_default(),
        org: org.map(|(n, _)| n),
        page,
        next,
    }))
}

async fn audit(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Query(q): Query<AuditQuery>,
) -> Result<Response, AppError> {
    audit_page(&state, ctx, &session.subject(), q, None).await
}

async fn org_audit(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path(org): Path<String>,
    Query(q): Query<AuditQuery>,
) -> Result<Response, AppError> {
    let Some((name, slath_db::orgs::NamespaceKind::Org(id))) =
        state.services.resolve_namespace(&org).await?
    else {
        return Err(AppError::not_found());
    };
    audit_page(
        &state,
        ctx,
        &session.subject(),
        q,
        Some((name, *id.as_uuid())),
    )
    .await
}

/// The update check's result for the Health and Upgrades pages.
struct UpdateView {
    /// Version and release notes link of a newer release.
    available: Option<(String, String)>,
    error: Option<String>,
    checked: Time,
}

async fn update_view(
    state: &AppState,
    subject: &slath_core::authz::Subject,
) -> Result<Option<UpdateView>, AppError> {
    Ok(state
        .services
        .update_status(subject)
        .await?
        .map(|u| UpdateView {
            checked: u.checked_at_time().into(),
            available: u.available.map(|r| (r.version, r.url)),
            error: u.error,
        }))
}

#[derive(Template)]
#[template(path = "admin/health.html")]
struct HealthPage {
    ctx: PageCtx,
    update: Option<UpdateView>,
    section: &'static str,
    git: String,
    git_ok: bool,
    schema: i32,
    required_schema: i32,
    version: &'static str,
    jobs: Vec<(String, String, i64)>,
    /// `host:port` of the SMTP relay; `None` when email is off.
    smtp: Option<String>,
    /// Scheduled backups: the schedule and the last outcome.
    backup: String,
    backup_failed: bool,
    message: Option<&'static str>,
}

async fn health(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Query(q): Query<ListQuery>,
) -> Result<Response, AppError> {
    let h = state.services.health(&session.subject()).await?;
    let update = update_view(&state, &session.subject()).await?;
    let last = state
        .services
        .last_scheduled_backup(&session.subject())
        .await?;
    let backup_failed = last.as_ref().is_some_and(|l| l.result.is_err());
    let backup = match (state.config.backup.schedule, last) {
        (None, _) => "Not scheduled (set [backup] schedule)".to_owned(),
        (Some(t), None) => format!("Daily at {:02}:{:02} UTC; none yet", t.hour, t.minute),
        (Some(t), Some(l)) => {
            let at = Time::from(
                time::OffsetDateTime::from_unix_timestamp(l.at)
                    .unwrap_or(time::OffsetDateTime::UNIX_EPOCH),
            )
            .text;
            match l.result {
                Ok(_) => format!(
                    "Daily at {:02}:{:02} UTC; the last one succeeded {at}",
                    t.hour, t.minute
                ),
                Err(e) => format!(
                    "Daily at {:02}:{:02} UTC; the last one failed {at}: {e}",
                    t.hour, t.minute
                ),
            }
        }
    };
    let smtp = &state.config.smtp;
    Ok(render(&HealthPage {
        ctx,
        update,
        section: "health",
        git_ok: h.git_version.is_ok(),
        git: h.git_version.unwrap_or_else(|e| e),
        schema: h.schema,
        required_schema: h.required_schema,
        version: env!("CARGO_PKG_VERSION"),
        jobs: h.jobs,
        backup,
        backup_failed,
        smtp: smtp
            .enabled()
            .then(|| format!("{}:{}", smtp.host, smtp.port)),
        message: status_message(q.status.as_deref()),
    }))
}

#[derive(Template)]
#[template(path = "admin/appearance.html")]
struct AppearancePage {
    ctx: PageCtx,
    section: &'static str,
    /// An administrator's logo is in use (for either theme).
    custom: bool,
    max_kib: u64,
    message: Option<&'static str>,
    errors: Vec<FieldError>,
}

impl AppearancePage {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }
}

async fn appearance_page(
    state: &AppState,
    ctx: PageCtx,
    subject: &Subject,
    message: Option<&'static str>,
    errors: Vec<FieldError>,
) -> Result<Response, AppError> {
    state.services.require_site_admin(subject)?;
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let mut res = render(&AppearancePage {
        custom: !state.services.instance_logos().await.is_empty(),
        max_kib: state.config.limits.logo_max_bytes.0 / 1024,
        ctx,
        section: "appearance",
        message,
        errors,
    });
    *res.status_mut() = status;
    Ok(res)
}

/// `GET /-/admin/appearance`: the instance logo.
async fn appearance(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Query(q): Query<ListQuery>,
) -> Result<Response, AppError> {
    let message = status_message(q.status.as_deref());
    appearance_page(&state, ctx, &session.subject(), message, Vec::new()).await
}

/// `POST /-/admin/appearance`: new logos (multipart fields `logo_light`
/// and `logo_dark`; either may be left empty).
async fn appearance_save(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(session): Sudo,
    form: Result<axum::extract::Multipart, axum::extract::multipart::MultipartRejection>,
) -> Result<Response, AppError> {
    let subject = session.subject.clone();
    // Nobody else learns anything, not even that the form was malformed.
    state.services.require_site_admin(&subject)?;
    let bad = |_| AppError::bad_request("The upload isn't a valid form.");
    let mut form = form.map_err(bad)?;
    let mut uploads: Vec<(&str, Vec<u8>)> = Vec::new();
    while let Some(field) = form.next_field().await.map_err(|e| unreadable(&e))? {
        let theme = match field.name() {
            Some("logo_light") => "light",
            Some("logo_dark") => "dark",
            _ => continue,
        };
        let data = field.bytes().await.map_err(|e| unreadable(&e))?;
        if !data.is_empty() {
            uploads.push((theme, data.to_vec()));
        }
    }
    match state.services.set_instance_logos(&subject, &uploads).await {
        Ok(()) => Ok(Redirect::to("/-/admin/appearance?status=logo-saved").into_response()),
        Err(e) => {
            let errors = super::settings::field_errors(e)?;
            appearance_page(&state, ctx, &subject, None, errors).await
        }
    }
}

/// `POST /-/admin/appearance/reset`: the bundled logo again.
async fn appearance_reset(
    State(state): State<AppState>,
    Sudo(session): Sudo,
) -> Result<Response, AppError> {
    state
        .services
        .reset_instance_logos(&session.subject)
        .await?;
    Ok(Redirect::to("/-/admin/appearance?status=logo-reset").into_response())
}

#[derive(Deserialize)]
struct TestEmailForm {
    #[serde(default)]
    to: String,
}

/// `POST /-/admin/health/test-email`: queues the test message.
async fn test_email(
    State(state): State<AppState>,
    Sudo(session): Sudo,
    Form(f): Form<TestEmailForm>,
) -> Result<Response, AppError> {
    let subject = session.subject.clone();
    state.services.require_site_admin(&subject)?;
    let to = f.to.trim();
    if to.is_empty() || to.contains(['\r', '\n']) || !to.contains('@') {
        return Err(AppError::bad_request("Enter an email address."));
    }
    if !state.services.queue_test_email(&subject, to).await? {
        return Err(AppError::not_found());
    }
    Ok(Redirect::to("/-/admin/health?status=email-queued").into_response())
}

struct BgRow {
    name: String,
    introduced_in: String,
    state: &'static str,
    error: Option<String>,
    percent: Option<u8>,
    processed: i64,
    total: Option<i64>,
    eta: Option<String>,
    /// Available control: (path segment, button label).
    action: Option<(&'static str, &'static str)>,
}

struct UpgradeRow {
    from: String,
    to: String,
    started: Time,
    outcome: String,
    backup: Option<String>,
    error: Option<String>,
}

#[derive(Template)]
#[template(path = "admin/upgrades.html")]
struct UpgradesPage<'a> {
    ctx: PageCtx,
    version: &'static str,
    update: Option<UpdateView>,
    section: &'static str,
    message: Option<&'a str>,
    migrations: Vec<BgRow>,
    history: Vec<UpgradeRow>,
}

/// A rough, readable duration ("3 minutes").
fn rough_duration(d: std::time::Duration) -> String {
    let s = d.as_secs();
    match s {
        0..=59 => "less than a minute".to_owned(),
        60..=5399 => format!("{} minutes", s.div_ceil(60)),
        _ => format!("{} hours", s.div_ceil(3600)),
    }
}

async fn upgrades(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Query(q): Query<ListQuery>,
) -> Result<Response, AppError> {
    use slath_db::bgmigrations::State as S;
    let subject = session.subject();
    state.services.require_site_admin(&subject)?;
    let now = time::OffsetDateTime::now_utc();
    let migrations = state
        .services
        .background_migration_status(&subject)
        .await?
        .into_iter()
        .map(|m| BgRow {
            percent: m.percent(),
            eta: m.eta(now).map(rough_duration),
            action: match m.state {
                S::Pending | S::Running => Some(("pause", "Pause")),
                S::Paused => Some(("resume", "Resume")),
                S::Failed => Some(("retry", "Retry")),
                S::Done => None,
            },
            state: m.state.as_str(),
            name: m.name,
            introduced_in: m.introduced_in,
            error: m.last_error,
            processed: m.processed,
            total: m.total_estimate,
        })
        .collect();
    let history = state
        .services
        .upgrade_history(&subject)
        .await?
        .into_iter()
        .map(|u| UpgradeRow {
            from: u.from_version.map_or_else(
                || format!("schema {}", u.from_schema),
                |v| format!("v{v} (schema {})", u.from_schema),
            ),
            to: format!("v{} (schema {})", u.to_version, u.to_schema),
            started: u.started_at.into(),
            outcome: u.outcome.unwrap_or_else(|| "interrupted".to_owned()),
            backup: u.backup_path,
            error: u.error,
        })
        .collect();
    let update = update_view(&state, &subject).await?;
    Ok(render(&UpgradesPage {
        ctx,
        version: env!("CARGO_PKG_VERSION"),
        update,
        section: "upgrades",
        message: status_message(q.status.as_deref()),
        migrations,
        history,
    }))
}

async fn control_background(
    State(state): State<AppState>,
    Sudo(session): Sudo,
    Path((name, op)): Path<(String, String)>,
) -> Result<Response, AppError> {
    use slath_db::bgmigrations::Control;
    let subject = session.subject.clone();
    state.services.require_site_admin(&subject)?;
    let (c, status) = match op.as_str() {
        "pause" => (Control::Pause, "paused"),
        "resume" => (Control::Resume, "resumed"),
        "retry" => (Control::Retry, "retried"),
        _ => return Err(AppError::not_found()),
    };
    state
        .services
        .control_background_migration(&subject, &name, c)
        .await?;
    Ok(Redirect::to(&format!("/-/admin/upgrades?status={status}")).into_response())
}

async fn index(State(state): State<AppState>, session: MaybeSession) -> Result<Redirect, AppError> {
    state.services.require_site_admin(&session.subject())?;
    Ok(Redirect::to("/-/admin/users"))
}

pub fn router() -> Router<AppState> {
    use axum::routing::{get, post};
    Router::new()
        .route_as("/-/admin", Access::SiteAdmin, get(index))
        .route_as(
            "/-/admin/users",
            Access::SiteAdmin,
            get(users).post(create_user),
        )
        .route_as(
            "/-/admin/users/{name}/{op}",
            Access::SiteAdmin,
            post(user_action),
        )
        .route_as("/-/admin/orgs", Access::SiteAdmin, get(orgs))
        .route_as("/-/admin/repos", Access::SiteAdmin, get(repos))
        .route_as(
            "/-/admin/repos/{id}/restore",
            Access::SiteAdmin,
            post(restore),
        )
        .route_as("/-/admin/audit", Access::SiteAdmin, get(audit))
        .route_as("/-/admin/health", Access::SiteAdmin, get(health))
        .route_as(
            "/-/admin/health/test-email",
            Access::SiteAdmin,
            post(test_email),
        )
        .route_as("/-/admin/upgrades", Access::SiteAdmin, get(upgrades))
        .route_as(
            "/-/admin/appearance",
            Access::SiteAdmin,
            get(appearance).post(appearance_save),
        )
        .route_as(
            "/-/admin/appearance/reset",
            Access::SiteAdmin,
            post(appearance_reset),
        )
        .route_as(
            "/-/admin/upgrades/background/{name}/{op}",
            Access::SiteAdmin,
            post(control_background),
        )
        .route_as("/{org}/-/audit", Access::Resource, get(org_audit))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{audit_details, audit_target, fold_details};

    #[test]
    fn audit_details_are_names_and_values() {
        let pairs = |v| {
            audit_details(&v)
                .into_iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
        };
        assert_eq!(pairs(json!({})), [""; 0]);
        assert_eq!(pairs(json!(null)), [""; 0]);
        assert_eq!(
            pairs(json!({"name": "acme/app", "open_max": 3, "is_on": true})),
            ["is on=true", "name=acme/app", "open max=3"]
        );
        assert_eq!(pairs(json!({"paths": ["a/**", "b"]})), ["paths=a/**, b"]);
        // Clearing something is what such an event is about.
        assert_eq!(
            pairs(json!({"by": {}, "days": null, "paths": [], "text": ""})),
            ["by=none", "days=none", "paths=none", "text=\"\""]
        );
        assert_eq!(
            pairs(json!({"files": [{"name": "x"}]})),
            [r#"files=[{"name":"x"}]"#]
        );
        assert_eq!(pairs(json!("odd")), ["=odd"]);
    }

    #[test]
    fn many_audit_details_fold_except_what_names_the_thing() {
        let mut data = json!({"a": 1, "b": 2, "c": 3, "d": 4, "e": 5, "pattern": "main"});
        let (shown, more) = fold_details(audit_details(&data));
        assert_eq!((shown.len(), more.len()), (6, 0));
        data["f"] = json!(6);
        let (shown, more) = fold_details(audit_details(&data));
        assert_eq!(shown, [("pattern".to_owned(), "main".to_owned())]);
        assert_eq!(more.len(), 6);
    }

    #[test]
    fn audit_targets_lead_to_their_pages() {
        let href = |kind, name: &str| audit_target(kind, name.to_owned()).1;
        assert_eq!(href("repository", "acme/app"), "/acme/app");
        assert_eq!(href("organization", "acme"), "/acme");
        assert_eq!(href("user", "ada"), "/ada");
        assert_eq!(
            href("merge_request", "acme/app!7"),
            "/acme/app/merge-requests/7"
        );
    }
}
