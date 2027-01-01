// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Server-rendered pages (Askama). Every page works without JavaScript;
//! htmx requests get fragments of the same templates.

pub mod account;
pub mod account_deletion;
pub mod admin;
pub mod attachment_removal;
mod blocks;
pub mod bots;
pub mod browse;
pub mod change_briefs;
pub mod ci_artifacts;
mod ci_changes;
pub mod ci_dispatch;
mod ci_graph;
pub mod ci_jobs;
mod ci_left;
mod ci_open_runs;
mod ci_runner_pages;
mod ci_runners;
pub mod ci_runs;
pub mod ci_settings;
mod code_search;
mod content_reports;
pub mod context_records;
pub mod design;
pub mod diff;
pub mod editor;
pub mod emails;
pub mod facts;
pub mod forks;
mod frame;
pub mod identicon;
pub mod import;
pub mod involvement;
mod issue_templates;
pub mod issues;
mod job_graph;
pub mod labels;
mod landings;
pub mod lessons;
pub mod merge_queue;
pub mod merge_requests;
pub mod mr_groups;
pub mod notifications;
pub mod oidc;
mod outside;
pub mod passkeys;
pub mod profiles;
pub mod projects;
pub mod recovery;
pub mod registration;
mod release_pages;
pub mod releases;
mod reports;
pub mod repos;
pub mod search;
pub mod secret_scan;
pub mod settings;
pub mod tag_rules;
pub mod teams;
pub mod webhooks;
pub mod work_orders;
pub mod your_work;

use askama::Template;
use axum::extract::{FromRequestParts, Request};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};

use crate::AppState;
use crate::error::{AppError, ErrorInfo};
use crate::middleware::Nonce;
use crate::routes::{Access, RouteExt};

/// The signed-in user as the page header shows them.
#[derive(Debug, Clone)]
pub struct NavUser {
    pub name: String,
    pub is_admin: bool,
    /// The uploaded avatar, or the pattern generated from the name.
    pub avatar_url: String,
}

impl NavUser {
    #[must_use]
    pub fn from_session(row: &slath_db::sessions::SessionRow) -> Self {
        Self {
            name: row.user_name.clone(),
            is_admin: row.is_admin,
            avatar_url: match &row.avatar_sha256 {
                Some(sha) => format!("/-/avatars/{sha}.png"),
                None => format!("/-/avatars/{}.svg", row.user_name),
            },
        }
    }
}

/// The logo in the header and as the favicon, one image per theme. Pages
/// only use these URLs, so a logo set by the instance can replace the
/// bundled one here.
#[derive(Debug, Clone)]
pub struct Logo {
    pub light_url: String,
    pub dark_url: String,
    /// The images' content types, for the favicon links.
    pub light_type: &'static str,
    pub dark_type: &'static str,
}

impl Logo {
    #[must_use]
    pub fn bundled(assets: &crate::assets::Assets) -> Self {
        Self {
            light_url: assets.url("logo-light.svg"),
            dark_url: assets.url("logo-dark.svg"),
            light_type: "image/svg+xml",
            dark_type: "image/svg+xml",
        }
    }

    /// The administrators' logos where they uploaded one, the bundled
    /// logo otherwise.
    #[must_use]
    pub fn with_uploads(
        assets: &crate::assets::Assets,
        uploads: &[slath_db::blobs::InstanceLogo],
    ) -> Self {
        let mut logo = Self::bundled(assets);
        for u in uploads {
            let (ext, ty) = if u.content_type == "image/svg+xml" {
                ("svg", "image/svg+xml")
            } else {
                ("png", "image/png")
            };
            let url = format!("/-/logos/{}.{ext}", u.blob_sha256);
            match u.theme.as_str() {
                "light" => (logo.light_url, logo.light_type) = (url, ty),
                "dark" => (logo.dark_url, logo.dark_type) = (url, ty),
                _ => {}
            }
        }
        logo
    }
}

/// Per-request data every page template needs.
#[derive(Debug, Clone)]
pub struct PageCtx {
    /// The signed-in user, if any.
    pub user: Option<NavUser>,
    /// The top bar's counts (signed-in pages; not on error pages).
    pub counts: slath_service::your_work::NavCounts,
    /// Reported things that wait for an administrator (their pages only).
    pub reported: i64,
    /// The viewer may report content here: strangers can make accounts, so
    /// not everybody knows whom to talk to.
    pub takes_reports: bool,
    /// CSP nonce of this response; stamped on scripts and htmx elements.
    pub nonce: String,
    /// CSRF token for forms and htmx requests (signed-in users only).
    pub csrf: Option<String>,
    /// Explicit theme (`light`/`dark`); `None` follows the system.
    pub theme: Option<&'static str>,
    /// `comfortable` or `compact`.
    pub density: &'static str,
    /// The signed-in user's code font size in px, if not the default.
    pub code_size: Option<i16>,
    /// The side menu is collapsed on wide screens (a per-browser cookie
    /// the page sets when it's toggled).
    pub sidebar_collapsed: bool,
    pub app_url: String,
    pub style_url: String,
    /// The regular interface font, preloaded by every page.
    pub font_url: String,
    /// The icon sprite; icons are `<use href="{icons_url}#name">`.
    pub icons_url: String,
    /// The logo for light and dark themes (the bundled Slath logo).
    pub logo: Logo,
    /// Path and query of this request (for "sign in and come back").
    pub here: String,
    /// Read-only maintenance is on (an upgrade is running).
    pub maintenance: bool,
    /// The user is an administrator who must sign in with a second factor
    /// before administration works.
    pub admin_needs_mfa: bool,
    /// The user must confirm their address before creating anything.
    pub needs_confirmation: bool,
    /// The Markdown editor mode: `wysiwyg` or `source`.
    pub editor_mode: &'static str,
    /// Diffs side by side (signed-in users' preference).
    pub diff_split: bool,
    /// Diffs ignore whitespace changes (signed-in users' preference).
    pub diff_ignore_whitespace: bool,
    /// Shortcuts of one key work (the user's setting, or the anonymous
    /// cookie); off, only shortcuts with Ctrl or Cmd act.
    pub single_keys: bool,
    /// User content may load images from other sites.
    pub external_images: bool,
    /// The administrators' links at the end of every page.
    pub footer_links: Vec<slath_core::config::FooterLink>,
    /// The instance runs workflows.
    pub ci: bool,
    /// The lowercased names of all bots, to mark them wherever names
    /// appear (empty on error pages).
    pub bots: std::sync::Arc<std::collections::HashSet<String>>,
    /// Uploaded avatars by lowercased name, to draw them next to names
    /// (empty on error pages: names then get their generated pattern).
    pub avatars: std::sync::Arc<std::collections::HashMap<String, String>>,
}

/// How an account's avatar is drawn next to its name.
#[derive(Debug, Clone)]
pub enum AvatarView {
    /// An uploaded image.
    Uploaded(String),
    /// The pattern generated from the name, drawn in the page in one of
    /// the Weave avatar tones (0–7), so it follows the theme.
    Generated(usize, String),
}

/// Returns the value of cookie `name`.
#[must_use]
pub fn cookie<'a>(headers: &'a axum::http::HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v)
}

impl PageCtx {
    fn build(
        state: &AppState,
        extensions: &axum::http::Extensions,
        headers: &axum::http::HeaderMap,
        uri: &axum::http::Uri,
    ) -> Self {
        let nonce = extensions
            .get::<Nonce>()
            .map_or_else(String::new, |n| n.0.clone());
        let theme = match cookie(headers, "slath_theme") {
            Some("light") => Some("light"),
            Some("dark") => Some("dark"),
            _ => None,
        };
        let density = match cookie(headers, "slath_density") {
            Some("compact") => "compact",
            _ => "comfortable",
        };
        let session = extensions
            .get::<crate::auth::MaybeSession>()
            .and_then(|m| m.0.as_ref());
        let csrf = extensions
            .get::<crate::auth::CsrfSeed>()
            .map(|seed| state.services.csrf.token(&seed.value));
        // The user's saved theme wins over the anonymous cookie.
        let theme = match session.map(|s| s.row.theme.as_str()) {
            Some("light") => Some("light"),
            Some("dark") => Some("dark"),
            Some(_) => None,
            None => theme,
        };
        let density = match session.map(|s| s.row.density.as_str()) {
            Some("compact") => "compact",
            Some(_) => "comfortable",
            None => density,
        };
        let code_size = session
            .map(|s| s.row.code_font_size)
            .filter(|n| (12..=20).contains(n) && *n != 14);
        Self {
            user: session.map(|s| NavUser::from_session(&s.row)),
            counts: slath_service::your_work::NavCounts::default(),
            reported: 0,
            takes_reports: session.is_some() && state.config.auth.is_open_to_strangers(),
            nonce,
            csrf,
            theme,
            density,
            code_size,
            sidebar_collapsed: cookie(headers, "slath_sidebar") == Some("collapsed"),
            app_url: state.assets.url("app.js"),
            style_url: state.assets.url("style.css"),
            font_url: state.assets.url("SourceSans3-Upright.woff2"),
            icons_url: state.assets.url("icons.svg"),
            // What the last page read (error pages can't wait for it).
            logo: state.services.cached_instance_logos().map_or_else(
                || Logo::bundled(&state.assets),
                |l| Logo::with_uploads(&state.assets, &l),
            ),
            here: uri
                .path_and_query()
                .map_or_else(|| "/".to_owned(), |p| p.as_str().to_owned()),
            maintenance: state.services.maintenance().is_on(),
            admin_needs_mfa: session.is_some_and(|s| state.services.admin_needs_mfa(s)),
            external_images: state.config.ui.external_images,
            footer_links: state.config.ui.footer_links.clone(),
            ci: state.config.ci.enabled,
            editor_mode: match session.map(|s| s.row.editor_mode.as_str()) {
                Some("source") => "source",
                _ => "wysiwyg",
            },
            diff_split: session.is_some_and(|s| s.row.diff_view == "split"),
            diff_ignore_whitespace: session.is_some_and(|s| s.row.diff_ignore_whitespace),
            single_keys: session.map_or_else(
                || cookie(headers, "slath_single_keys") != Some("off"),
                |s| s.row.single_key_shortcuts,
            ),
            needs_confirmation: session.is_some_and(|s| {
                !s.row.email_confirmed && !s.row.is_admin && state.services.confirmation_required()
            }),
            bots: std::sync::Arc::default(),
            avatars: std::sync::Arc::default(),
        }
    }

    /// Where "Sign in" leads.
    #[must_use]
    pub fn sign_in_href(&self) -> String {
        sign_in_href(&self.here)
    }

    /// The top bar's review request count as shown ("" for none).
    #[must_use]
    pub fn review_count(&self) -> String {
        slath_service::your_work::NavCounts::shown(self.counts.reviews)
    }

    /// The top bar's unread notification count as shown ("" for none).
    #[must_use]
    pub fn unread_count(&self) -> String {
        slath_service::your_work::NavCounts::shown(self.counts.unread)
    }

    /// The number of reported things as shown ("" for none).
    #[must_use]
    pub fn reported_count(&self) -> String {
        slath_service::your_work::NavCounts::shown(self.reported)
    }

    /// Whether the viewer gets an entry to report something by `author`.
    #[must_use]
    pub fn can_report(&self, author: &str) -> bool {
        self.takes_reports && self.user.as_ref().is_some_and(|u| u.name != author)
    }

    /// The avatar drawn next to `name`.
    #[must_use]
    pub fn avatar(&self, name: &str) -> AvatarView {
        match self.avatars.get(&name.to_lowercase()) {
            Some(sha) => AvatarView::Uploaded(format!("/-/avatars/{sha}.png")),
            None => {
                let (tone, path) = identicon::pattern(name);
                AvatarView::Generated(tone, path)
            }
        }
    }

    /// The Weave avatar tone of `name`'s generated avatar.
    #[must_use]
    pub fn avatar_tone(&self, name: &str) -> usize {
        identicon::pattern(name).0
    }

    /// The SVG path of `name`'s generated avatar.
    #[must_use]
    pub fn avatar_path(&self, name: &str) -> String {
        identicon::pattern(name).1
    }

    /// Whether `name` is a bot's (templates mark it as one).
    #[must_use]
    pub fn is_bot(&self, name: &str) -> bool {
        !self.bots.is_empty() && self.bots.contains(&name.to_lowercase())
    }

    #[must_use]
    pub fn from_request(state: &AppState, req: &Request) -> Self {
        Self::build(state, req.extensions(), req.headers(), req.uri())
    }

    /// The CSRF token for forms (empty if none could be computed).
    #[must_use]
    pub fn csrf_token(&self) -> &str {
        self.csrf.as_deref().unwrap_or("")
    }
}

impl FromRequestParts<AppState> for PageCtx {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let mut ctx = Self::build(state, &parts.extensions, &parts.headers, &parts.uri);
        ctx.bots = state.services.bot_names().await;
        ctx.avatars = state.services.uploaded_avatars().await;
        ctx.logo = Logo::with_uploads(&state.assets, &state.services.instance_logos().await);
        if let Some(s) = parts
            .extensions
            .get::<crate::auth::MaybeSession>()
            .and_then(|m| m.0.as_ref())
        {
            ctx.counts = state.services.nav_counts(s.row.user_id).await;
            if s.row.is_admin && parts.uri.path().starts_with("/-/admin") {
                let open = state.services.open_content_reports(&s.subject).await;
                ctx.reported = open.unwrap_or(0);
            }
        }
        Ok(ctx)
    }
}

/// Whether the request came from htmx and wants a fragment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HxRequest {
    pub htmx: bool,
    /// `HX-Request-Type: partial` (as opposed to `full`).
    pub partial: bool,
}

impl<S: Send + Sync> FromRequestParts<S> for HxRequest {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let htmx = parts
            .headers
            .get("hx-request")
            .is_some_and(|v| v.as_bytes() == b"true");
        let partial = htmx
            && parts
                .headers
                .get("hx-request-type")
                .is_none_or(|v| v.as_bytes() == b"partial");
        Ok(Self { htmx, partial })
    }
}

/// The login page's address on the page `here`, to come back to it. Nothing
/// leads back to the pages for signing in and up: each click there would
/// make the address longer, without an end for a crawler.
fn sign_in_href(here: &str) -> String {
    const ENTRANCES: [&str; 4] = [
        "/-/login/",
        "/-/register",
        "/-/password/",
        "/-/verify-email",
    ];
    // As short and readable as it can be.
    const PLAIN: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');
    let path = here.split('?').next().unwrap_or_default();
    if path == "/-/login" {
        return here.to_owned();
    }
    if ENTRANCES.iter().any(|e| path.starts_with(e)) {
        return "/-/login".to_owned();
    }
    let next = percent_encoding::utf8_percent_encode(here, PLAIN);
    format!("/-/login?next={next}")
}

/// HTML produced by `slath-markup` (sanitized Markdown, escaped and
/// highlighted code). Templates output it unescaped; nothing else may
/// construct it.
#[derive(Debug, Clone)]
pub struct MarkupHtml(String);

impl MarkupHtml {
    /// Wraps output of `slath_markup` functions that escape their input.
    #[must_use]
    pub fn from_markup(html: String) -> Self {
        Self(html)
    }
}

impl std::fmt::Display for MarkupHtml {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl askama::filters::HtmlSafe for MarkupHtml {}

/// Shell commands for people to copy, highlighted as Bash (Weave:
/// CommandBlock).
#[must_use]
pub fn shell_html(commands: impl std::fmt::Display) -> MarkupHtml {
    MarkupHtml::from_markup(slath_markup::shell(&commands.to_string()))
}

/// An issue or merge request title as HTML: text in backticks shows as
/// code, nothing else is interpreted.
#[must_use]
pub fn title_html(title: &str) -> MarkupHtml {
    MarkupHtml::from_markup(slath_markup::title_html(title))
}

/// One line for the empty sections of a details column (Weave: nothing
/// to show is one line): "No checks, labels, or milestone." for the
/// names whose flag is set, in order; `None` when none is.
#[must_use]
pub fn nothing_line(parts: &[(&str, bool)]) -> Option<String> {
    let names: Vec<&str> = parts.iter().filter(|p| p.1).map(|p| p.0).collect();
    let list = match names.as_slice() {
        [] => return None,
        [one] => (*one).to_owned(),
        [a, b] => format!("{a} or {b}"),
        [rest @ .., last] => format!("{}, or {last}", rest.join(", ")),
    };
    Some(format!("No {list}."))
}

/// Who did something, as pages name them (the people component
/// `p::who`): an account, an account that no longer exists, Slath itself
/// (jobs, the merge queue), the code of a CI job, or someone unknown (a
/// push no account made).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Who {
    Account(String),
    Deleted,
    Slath,
    CiJob,
    Unknown,
}

impl Who {
    /// An account's name, or a deleted account for `None`.
    #[must_use]
    pub fn account(name: Option<String>) -> Self {
        name.map_or(Self::Deleted, Self::Account)
    }

    /// The account's name, if it's one.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Account(n) => Some(n),
            _ => None,
        }
    }

    /// How a label (an article's name) says who it is.
    #[must_use]
    pub fn text(&self) -> &str {
        match self {
            Self::Account(n) => n,
            Self::Deleted => "a deleted user",
            Self::Slath => "Slath",
            Self::CiJob => "a CI job",
            Self::Unknown => "someone",
        }
    }
}

/// A commit status as pages show it, with its reporter.
#[derive(Clone)]
pub struct StatusRow {
    pub context: String,
    /// `pending`, `success`, `failure`, `error`, `skipped`, or `neutral`.
    pub state: String,
    /// The status line's tone: `done`, `waiting`, `blocking`, or `unknown`.
    pub tone: &'static str,
    pub reporter: Who,
    pub description: Option<String>,
    /// How its job ended in each attempt of the run, if not all
    /// succeeded.
    pub tries: Vec<ci_runs::StateView>,
    /// The page of the job of Slath's own CI that reported it.
    pub job: Option<String>,
    pub url: Option<String>,
    pub time: Time,
    /// The targets of a build tool that it says are affected.
    pub targets: Vec<String>,
}

impl From<&slath_db::statuses::Status> for Who {
    fn from(s: &slath_db::statuses::Status) -> Self {
        if s.is_ci {
            Self::Slath
        } else if s.is_by_job {
            Self::CiJob
        } else {
            Self::account(s.reporter.clone())
        }
    }
}

impl StatusRow {
    /// Whether it's folded away: nothing ran, and nobody has to look.
    pub fn is_skipped(&self) -> bool {
        self.state == "skipped"
    }

    /// Whether any stays in the open list.
    pub fn any_open(all: &[Self]) -> bool {
        all.iter().any(|s| !s.is_skipped())
    }

    /// The summary of those that are folded away, if there are any.
    pub fn skipped(all: &[Self]) -> Option<String> {
        let skipped = all.iter().filter(|s| s.is_skipped()).count();
        (skipped > 0).then(|| format!("Skipped ({skipped})"))
    }

    /// Whether it passed only when its job ran again.
    pub fn passed_later(&self) -> bool {
        self.state == "success" && self.tries.iter().any(|t| t.tone == "blocking")
    }

    /// Statuses of a commit of the repository.
    pub fn all(repo: &slath_db::repos::Repo, list: Vec<slath_db::statuses::Status>) -> Vec<Self> {
        let base = format!("/{}/{}", repo.namespace, repo.name);
        list.into_iter().map(|s| Self::new(s, &base)).collect()
    }

    fn new(s: slath_db::statuses::Status, base: &str) -> Self {
        let mut tries: Vec<&String> = s.tries.iter().chain([&s.state]).collect();
        // A job also runs again because of others in the run.
        if s.tries.is_empty() || tries.iter().all(|state| *state == "success") {
            tries.clear();
        }
        Self {
            tries: tries.iter().map(|t| ci_runs::state_view(t)).collect(),
            tone: match s.state.as_str() {
                "success" => "done",
                "pending" => "waiting",
                "skipped" | "neutral" => "unknown",
                _ => "blocking",
            },
            reporter: Who::from(&s),
            context: s.context,
            state: s.state,
            description: s.description,
            job: s.run.map(|run| format!("{base}{}", run.path())),
            url: s.target_url,
            time: s.created_at.into(),
            targets: s.affected_targets.unwrap_or_default(),
        }
    }
}

tokio::task_local! {
    /// The zone of the viewer of the page being rendered.
    static VIEWER_ZONE: slath_core::tz::Zone;
}

/// Runs `fut` with times shown in `zone` (the session middleware sets the
/// signed-in viewer's; otherwise they're in UTC).
pub async fn with_zone<F: std::future::Future>(zone: slath_core::tz::Zone, fut: F) -> F::Output {
    VIEWER_ZONE.scope(zone, fut).await
}

/// A timestamp for templates: `<time datetime="{iso}">{text}</time>`, with
/// `iso` in UTC. `text` is the exact date and time in the viewer's zone
/// with the zone's abbreviation or offset ("2026-11-14 10:05 CET");
/// `short` is what lists, timelines, and headers show: relative within
/// seven days ("3 hours ago", "in 2 days", "yesterday"), the viewer's
/// calendar date ("14 Nov 2026") otherwise. The time component shows
/// `short` with `text` in a tooltip.
#[derive(Debug, Clone)]
pub struct Time {
    pub iso: String,
    pub text: String,
    pub short: String,
}

impl From<time::OffsetDateTime> for Time {
    fn from(t: time::OffsetDateTime) -> Self {
        Self::at(t, time::OffsetDateTime::now_utc())
    }
}

impl Time {
    /// The view of `t` as seen at `now`, in the viewer's zone.
    #[must_use]
    pub fn at(t: time::OffsetDateTime, now: time::OffsetDateTime) -> Self {
        VIEWER_ZONE
            .try_with(|z| Self::at_in(t, now, z))
            .unwrap_or_else(|_| Self::at_in(t, now, &slath_core::tz::Zone::utc()))
    }

    /// The view of `t` as seen at `now` in `zone`.
    #[must_use]
    pub fn at_in(
        t: time::OffsetDateTime,
        now: time::OffsetDateTime,
        zone: &slath_core::tz::Zone,
    ) -> Self {
        let t = t.to_offset(time::UtcOffset::UTC);
        let iso = t
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_default();
        let local = zone.local(t.unix_timestamp());
        Self {
            iso,
            text: local.exact(),
            short: relative(t, now, &local),
        }
    }
}

/// The first 12 characters of a commit hash, as pages show it.
#[must_use]
pub fn short_hash(oid: &str) -> &str {
    oid.get(..12).unwrap_or(oid)
}

/// "3 hours ago", "in 2 days", "yesterday" within seven days of `now`; the
/// calendar date of `local` (the moment in the viewer's zone, "14 Nov
/// 2026") otherwise.
fn relative(
    t: time::OffsetDateTime,
    now: time::OffsetDateTime,
    local: &slath_core::tz::Local,
) -> String {
    let secs = (now - t).whole_seconds();
    let (past, n) = (secs >= 0, secs.unsigned_abs());
    let unit = |n: u64, one: &str, many: &str| {
        let w = if n == 1 { one } else { many };
        if past {
            format!("{n} {w} ago")
        } else {
            format!("in {n} {w}")
        }
    };
    match n {
        0..60 => "just now".to_owned(),
        60..3_600 => unit(n / 60, "minute", "minutes"),
        3_600..86_400 => unit(n / 3_600, "hour", "hours"),
        86_400..172_800 if past => "yesterday".to_owned(),
        86_400..172_800 => "tomorrow".to_owned(),
        172_800..604_800 => unit(n / 86_400, "day", "days"),
        _ => {
            const MONTHS: [&str; 12] = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ];
            format!(
                "{} {} {}",
                local.day,
                MONTHS[usize::from(local.month.clamp(1, 12)) - 1],
                local.year
            )
        }
    }
}

#[cfg(test)]
mod nothing_tests {
    #[test]
    fn nothing_line_lists_the_empty_sections() {
        use super::nothing_line;
        assert_eq!(nothing_line(&[("checks", false), ("labels", false)]), None);
        assert_eq!(
            nothing_line(&[("checks", false), ("labels", true)]).as_deref(),
            Some("No labels.")
        );
        assert_eq!(
            nothing_line(&[("labels", true), ("milestone", true)]).as_deref(),
            Some("No labels or milestone.")
        );
        assert_eq!(
            nothing_line(&[
                ("checks", true),
                ("assignees", true),
                ("labels", true),
                ("milestone", true)
            ])
            .as_deref(),
            Some("No checks, assignees, labels, or milestone.")
        );
    }
}

#[cfg(test)]
mod time_tests {

    use super::Time;
    use time::macros::datetime;

    #[test]
    fn short_form_is_relative_within_a_week_then_a_date() {
        let now = datetime!(2026-11-14 12:00 UTC);
        let at = |t| Time::at(t, now).short;
        assert_eq!(at(datetime!(2026-11-14 11:59:30 UTC)), "just now");
        assert_eq!(at(datetime!(2026-11-14 11:59 UTC)), "1 minute ago");
        assert_eq!(at(datetime!(2026-11-14 09:00 UTC)), "3 hours ago");
        assert_eq!(at(datetime!(2026-11-13 10:00 UTC)), "yesterday");
        assert_eq!(at(datetime!(2026-11-10 12:00 UTC)), "4 days ago");
        assert_eq!(at(datetime!(2026-11-16 13:00 UTC)), "in 2 days");
        assert_eq!(at(datetime!(2026-11-15 13:00 UTC)), "tomorrow");
        assert_eq!(at(datetime!(2026-11-01 08:00 UTC)), "1 Nov 2026");
        assert_eq!(
            Time::at(datetime!(2026-11-14 09:05 UTC), now).text,
            "2026-11-14 09:05 UTC"
        );
    }

    #[tokio::test]
    async fn the_viewers_zone_sets_text_and_dates() {
        use slath_core::tz::Zone;
        let now = datetime!(2026-11-14 12:00 UTC);
        let t = datetime!(2026-11-01 23:30 UTC);
        let berlin = super::with_zone(Zone::named("Europe/Berlin").unwrap(), async {
            Time::at(t, now)
        })
        .await;
        assert_eq!(berlin.text, "2026-11-02 00:30 CET");
        assert_eq!(berlin.short, "2 Nov 2026", "the viewer's calendar date");
        assert_eq!(
            berlin.iso, "2026-11-01T23:30:00Z",
            "machine-readable stays UTC"
        );
        let utc = Time::at(t, now);
        assert_eq!(
            (utc.text.as_str(), utc.short.as_str()),
            ("2026-11-01 23:30 UTC", "1 Nov 2026")
        );
    }
}

/// Renders a template as an HTML response.
pub fn render(t: &impl Template) -> Response {
    match t.render() {
        Ok(html) => Html(html).into_response(),
        Err(e) => AppError::internal(&e).into_response(),
    }
}

/// Renders the fragment for partial htmx requests and the full page
/// otherwise, with `Vary: HX-Request` so caches keep them apart.
pub fn render_hx(hx: HxRequest, full: &impl Template, fragment: &impl Template) -> Response {
    let mut res = if hx.partial {
        render(fragment)
    } else {
        render(full)
    };
    res.headers_mut()
        .insert(header::VARY, HeaderValue::from_static("HX-Request"));
    res
}

#[derive(Template)]
#[template(path = "error.html")]
struct ErrorPage<'a> {
    ctx: &'a PageCtx,
    status: u16,
    /// What went wrong, in the person's words.
    title: &'a str,
    /// What to do about it.
    detail: Option<&'a str>,
    request_id: &'a str,
    /// Signing in may help: the page needs an account, or a signed-out
    /// person can't see it.
    offer_sign_in: bool,
}

/// The error page's heading and what to do, for a status; the API's
/// problem title and detail where the page has nothing better.
fn error_words(info: &ErrorInfo) -> (&str, Option<&str>) {
    match info.status {
        StatusCode::NOT_FOUND => (
            "Page not found",
            Some("The page you were looking for doesn’t exist, or you don’t have access to it."),
        ),
        StatusCode::UNAUTHORIZED => (
            "Sign in to continue",
            Some("This page is for signed-in accounts."),
        ),
        StatusCode::FORBIDDEN => ("Not allowed", info.detail.as_deref()),
        StatusCode::TOO_MANY_REQUESTS if info.detail.is_none() => {
            ("Too many requests", Some("Wait a moment, then try again."))
        }
        StatusCode::INTERNAL_SERVER_ERROR => (
            "Something went wrong",
            Some(
                "Slath couldn't finish this request. Try again; if it keeps failing, give an administrator the request ID below.",
            ),
        ),
        _ => (info.title, info.detail.as_deref()),
    }
}

/// The HTML error page for `info`.
#[must_use]
pub fn error_page(ctx: &PageCtx, info: &ErrorInfo, request_id: &str) -> Response {
    let (title, detail) = error_words(info);
    let page = ErrorPage {
        ctx,
        status: info.status.as_u16(),
        title,
        detail,
        request_id,
        offer_sign_in: ctx.user.is_none()
            && matches!(
                info.status,
                StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND
            ),
    };
    let mut res = render(&page);
    *res.status_mut() = info.status;
    res
}

#[derive(Template)]
#[template(path = "home.html")]
struct Home {
    ctx: PageCtx,
    repos: Vec<repos::RepoCard>,
}

/// `GET /-/explore`: the recently active repositories the viewer may read.
pub async fn explore(
    axum::extract::State(state): axum::extract::State<AppState>,
    ctx: PageCtx,
    session: crate::auth::MaybeSession,
) -> Result<Response, AppError> {
    let repos = state
        .services
        .explore_repos(&session.subject(), 50)
        .await?
        .iter()
        .map(Into::into)
        .collect();
    Ok(render(&Home { ctx, repos }))
}

#[derive(Template)]
#[template(path = "your_work.html")]
struct YourWorkPage {
    ctx: PageCtx,
    work: slath_service::your_work::YourWork,
    reviews_bar: projects::ReadinessBar,
    mine_bar: projects::ReadinessBar,
}

impl YourWorkPage {
    /// Nothing has happened yet, as after somebody's first sign-in.
    fn is_new(&self) -> bool {
        let w = &self.work;
        w.reviews.total == 0
            && w.mine.total == 0
            && w.issues.total == 0
            && w.starred.is_empty()
            && w.recent.is_empty()
    }
}

/// `GET /`: "Your work" for signed-in people, Explore for everyone else.
pub async fn home(
    state: axum::extract::State<AppState>,
    ctx: PageCtx,
    session: crate::auth::MaybeSession,
) -> Result<Response, AppError> {
    if ctx.user.is_none() {
        return explore(state, ctx, session).await;
    }
    let work = state.services.your_work(&session.subject()).await?;
    Ok(render(&YourWorkPage {
        reviews_bar: projects::ReadinessBar::new(work.reviews.readiness),
        mine_bar: projects::ReadinessBar::new(work.mine.readiness),
        work,
        ctx,
    }))
}

#[derive(Template)]
#[template(path = "places_menu.html")]
struct PlacesMenu {
    starred: Vec<slath_db::repos::Repo>,
    recent: Vec<slath_db::repos::Repo>,
}

/// `GET /-/places`: the context switcher's list (a fragment), the
/// viewer's starred and recent repositories they can read. Asked for
/// JSON, the same as `[{name, group}]` for the command palette.
pub async fn places(
    axum::extract::State(state): axum::extract::State<AppState>,
    headers: axum::http::HeaderMap,
    session: crate::auth::RequireSession,
) -> Result<Response, AppError> {
    use slath_service::your_work::PLACES;
    let subject = &session.0.subject;
    let (starred, _) = state.services.starred_repos(subject, 0, PLACES).await?;
    let starred_ids: std::collections::HashSet<_> = starred.iter().map(|r| r.id).collect();
    // A starred one isn't repeated among the recent ones.
    let recent = state
        .services
        .recent_repos(subject, PLACES + starred.len())
        .await?
        .into_iter()
        .filter(|r| !starred_ids.contains(&r.id))
        .take(PLACES)
        .collect::<Vec<_>>();
    let json = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"));
    if json {
        let entry = |r: &slath_db::repos::Repo, group: &str| serde_json::json!({ "name": format!("{}/{}", r.namespace, r.name), "group": group });
        let list: Vec<_> = starred
            .iter()
            .map(|r| entry(r, "Starred"))
            .chain(recent.iter().map(|r| entry(r, "Recent")))
            .collect();
        return Ok(axum::Json(list).into_response());
    }
    Ok(render(&PlacesMenu { starred, recent }))
}

/// The 404 fallback for unknown UI routes.
pub async fn fallback() -> AppError {
    AppError::not_found()
}

/// Routes of the UI.
pub fn router() -> axum::Router<AppState> {
    use axum::routing::get;
    let r = axum::Router::new()
        .route_as("/", Access::Public, get(home))
        .route_as("/-/explore", Access::Public, get(explore))
        .route_as("/-/places", Access::Account, get(places))
        .merge(account::router())
        .merge(recovery::router())
        .merge(registration::router())
        .merge(release_pages::router())
        .merge(reports::router())
        .merge(releases::router())
        .merge(passkeys::router())
        .merge(oidc::router())
        .merge(editor::router())
        .merge(teams::router())
        .merge(blocks::router())
        .merge(outside::router())
        .merge(content_reports::router())
        .merge(bots::router())
        .merge(issues::router())
        .merge(merge_requests::router())
        .merge(merge_queue::router())
        .merge(lessons::router())
        .merge(ci_artifacts::router())
        .merge(ci_dispatch::router())
        .merge(ci_jobs::router())
        .merge(ci_open_runs::router())
        .merge(ci_runs::router())
        .merge(ci_settings::router())
        .merge(ci_runner_pages::router())
        .merge(involvement::router())
        .merge(mr_groups::router())
        .merge(diff::router())
        .merge(labels::router())
        .merge(secret_scan::router())
        .merge(change_briefs::router())
        .merge(work_orders::router())
        .merge(attachment_removal::router())
        .merge(context_records::router())
        .merge(notifications::router())
        .merge(your_work::router())
        .merge(search::router())
        .merge(import::router())
        .merge(forks::router())
        .merge(projects::router())
        .merge(settings::router())
        .merge(emails::router())
        .merge(account_deletion::router())
        .merge(profiles::router())
        .merge(repos::router())
        .merge(tag_rules::router())
        .merge(webhooks::router())
        .merge(browse::router())
        .merge(code_search::router())
        .merge(admin::router())
        .merge(crate::attachments::ui_router())
        .merge(crate::references::ui_router())
        .route_as(
            "/-/assets/{hash}/{*file}",
            Access::Public,
            get(crate::assets::serve),
        );
    if cfg!(debug_assertions) {
        r.merge(design::router())
    } else {
        r
    }
}

#[cfg(test)]
mod tests {
    use slath_db::statuses::Status;

    use super::*;

    #[test]
    fn signing_in_leads_back_but_never_to_itself() {
        for (here, href) in [
            (
                "/alice/my-repo/a_b.rs?tab=1&n=ü",
                "/-/login?next=/alice/my-repo/a_b.rs%3Ftab%3D1%26n%3D%C3%BC",
            ),
            ("/-/login", "/-/login"),
            ("/-/login?next=/alice", "/-/login?next=/alice"),
            ("/-/login/two-factor?next=/alice", "/-/login"),
            ("/-/register", "/-/login"),
            ("/-/password/reset", "/-/login"),
            ("/-/verify-email?token=x", "/-/login"),
        ] {
            assert_eq!(sign_in_href(here), href, "{here}");
        }
    }

    fn status(state: &str, tries: &[&str]) -> Status {
        Status {
            id: uuid::Uuid::nil(),
            commit_oid: String::new(),
            context: "ci/Checks/test".to_owned(),
            state: state.to_owned(),
            description: None,
            target_url: None,
            is_ci: true,
            ci_event: None,
            run: None,
            after_failure: false,
            tries: tries.iter().map(|&t| t.to_owned()).collect(),
            is_by_job: false,
            reporter_id: None,
            reporter: None,
            origin: slath_core::origin::Origin::Anonymous,
            created_at: time::OffsetDateTime::UNIX_EPOCH,
            annotations: Vec::new(),
            affected_targets: None,
        }
    }

    /// A job can run again because of others, such as those of its matrix.
    #[test]
    fn conf_ci_24_only_a_check_that_failed_before_passed_later() {
        let of = |state, tries: &[&str]| {
            let row = StatusRow::new(status(state, tries), "/a/b");
            let words: Vec<&str> = row.tries.iter().map(|t| t.word).collect();
            (words.join(", "), row.passed_later())
        };
        let none = String::new;
        assert_eq!(of("success", &[]), (none(), false));
        assert_eq!(of("success", &["success"]), (none(), false));
        let expected = ("Failed, Succeeded".to_owned(), true);
        assert_eq!(of("success", &["failure"]), expected);
        // It didn't run then.
        let expected = ("Skipped, Succeeded".to_owned(), false);
        assert_eq!(of("success", &["skipped"]), expected);
        let expected = ("Succeeded, Failed".to_owned(), false);
        assert_eq!(of("failure", &["success"]), expected);
    }
}
