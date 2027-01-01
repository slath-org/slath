// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Typed configuration with defaults.
//!
//! These are plain data types: loading (TOML file, `SLATH__SECTION__KEY`
//! environment overrides, `*_file` secrets) lives in the `slath` binary.
//! Every struct rejects unknown keys, so a typo is an error that names the key.

use std::collections::BTreeMap;
use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use serde::{Deserialize, Deserializer};

use crate::Secret;

/// The complete configuration.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub server: Server,
    #[serde(default)]
    pub database: Database,
    #[serde(default)]
    pub storage: Storage,
    #[serde(default)]
    pub secrets: Secrets,
    #[serde(default)]
    pub git: Git,
    #[serde(default)]
    pub auth: Auth,
    #[serde(default)]
    pub smtp: Smtp,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub ci: Ci,
    #[serde(default)]
    pub maintenance: Maintenance,
    #[serde(default)]
    pub ui: Ui,
    #[serde(default)]
    pub import: Import,
    #[serde(default)]
    pub webhooks: Webhooks,
    #[serde(default)]
    pub upgrade: Upgrade,
    #[serde(default)]
    pub push_protection: PushProtection,
    #[serde(default)]
    pub sensitive_paths: SensitivePathsConfig,
    #[serde(default)]
    pub backup: Backup,
    #[serde(default)]
    pub log: Log,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    /// Origin used for links, cookies, and CSRF checks. Required.
    pub public_url: PublicUrl,
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,
    /// `X-Forwarded-For` is honoured only from these networks.
    #[serde(default = "default_trusted_proxies")]
    pub trusted_proxies: Vec<String>,
    /// Optional separate origin for raw files and attachments.
    #[serde(default)]
    pub usercontent_url: String,
    /// Prometheus listener; empty disables it.
    #[serde(default = "default_metrics_listen")]
    pub metrics_listen: String,
    /// What `/robots.txt` says to crawlers, in place of Slath's own rules.
    #[serde(default)]
    pub robots_file: Option<PathBuf>,
}

fn default_listen() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 3000))
}

fn default_trusted_proxies() -> Vec<String> {
    vec!["127.0.0.1/32".to_owned()]
}

fn default_metrics_listen() -> String {
    "127.0.0.1:9100".to_owned()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Database {
    /// Connection URL. Prefer `url_file`.
    #[serde(default)]
    pub url: Option<Secret<String>>,
    /// File containing the connection URL.
    #[serde(default)]
    pub url_file: Option<PathBuf>,
    #[serde(default = "default_max_connections")]
    pub max_connections: u32,
}

fn default_max_connections() -> u32 {
    20
}

impl Default for Database {
    fn default() -> Self {
        Self {
            url: None,
            url_file: None,
            max_connections: default_max_connections(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Storage {
    #[serde(default = "default_data_dir")]
    pub data_dir: PathBuf,
    #[serde(default = "default_run_dir")]
    pub run_dir: PathBuf,
    /// Group (name or numeric ID) whose members may connect to the IPC
    /// socket: the SSH login's group. Unset, only the server's user can.
    #[serde(default, deserialize_with = "name_or_id")]
    pub socket_group: Option<String>,
}

impl Default for Storage {
    fn default() -> Self {
        Self {
            data_dir: default_data_dir(),
            run_dir: default_run_dir(),
            socket_group: None,
        }
    }
}

/// A group given by name or numeric ID (`"git"`, `"10002"`, or `10002`, as
/// environment overrides of digits arrive as numbers).
fn name_or_id<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Group {
        Name(String),
        Id(u32),
    }
    Ok(Option::<Group>::deserialize(d)?.map(|g| match g {
        Group::Name(n) => n,
        Group::Id(id) => id.to_string(),
    }))
}

fn default_data_dir() -> PathBuf {
    PathBuf::from("/var/lib/slath")
}

fn default_run_dir() -> PathBuf {
    PathBuf::from("/run/slath")
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Secrets {
    #[serde(default)]
    pub master_key_file: Option<PathBuf>,
    #[serde(default)]
    pub old_key_files: Vec<PathBuf>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Git {
    #[serde(default = "default_git_binary")]
    pub binary: PathBuf,
    #[serde(default = "default_ssh_user")]
    pub ssh_user: String,
    /// Host shown in SSH clone URLs; empty means the host of `public_url`.
    #[serde(default)]
    pub ssh_host: String,
    #[serde(default = "default_ssh_port")]
    pub ssh_port: u16,
}

fn default_git_binary() -> PathBuf {
    PathBuf::from("/usr/bin/git")
}

fn default_ssh_user() -> String {
    "git".to_owned()
}

const fn default_ssh_port() -> u16 {
    22
}

impl Default for Git {
    fn default() -> Self {
        Self {
            binary: default_git_binary(),
            ssh_user: default_ssh_user(),
            ssh_host: String::new(),
            ssh_port: default_ssh_port(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Registration {
    #[default]
    Disabled,
    Invite,
    Open,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Auth {
    #[serde(default)]
    pub registration: Registration,
    #[serde(default = "yes")]
    pub require_mfa_for_admins: bool,
    #[serde(default = "default_idle_days")]
    pub session_idle_days: u32,
    #[serde(default = "default_absolute_days")]
    pub session_absolute_days: u32,
    /// Whether any user may create organizations (otherwise site admins only).
    #[serde(default = "yes")]
    pub users_can_create_orgs: bool,
    /// Days a new bot token is valid unless its owner chooses otherwise.
    #[serde(default = "default_bot_token_days")]
    pub bot_token_default_days: u32,
    /// The longest validity a bot token can have, in days.
    #[serde(default = "default_bot_token_max_days")]
    pub bot_token_max_days: u32,
    /// OpenID Connect providers people can sign in with.
    #[serde(default)]
    pub oidc: Vec<OidcProvider>,
}

/// An OpenID Connect provider (`[[auth.oidc]]`).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OidcProvider {
    /// Short identifier used in URLs, e.g. `company`.
    pub key: String,
    /// Shown on the sign-in button.
    pub display_name: String,
    /// Must match the `iss` of the provider's tokens exactly.
    pub issuer: String,
    pub client_id: String,
    /// File holding the client secret.
    pub client_secret_file: PathBuf,
    #[serde(default = "default_oidc_scopes")]
    pub scopes: Vec<String>,
    /// Use the provider's verified email to offer linking to an existing
    /// account (after the person signs in to it).
    #[serde(default)]
    pub trust_email: bool,
    /// Create an account at the first sign-in with an unknown identity.
    #[serde(default)]
    pub allow_registration: bool,
    /// Anybody can get an account at this provider, as at a public code
    /// host. The accounts it brings count as those of strangers.
    #[serde(default)]
    pub open_to_anyone: bool,
    /// Sign-ins through this provider satisfy second-factor requirements.
    #[serde(default)]
    pub counts_as_mfa: bool,
}

impl Auth {
    /// Whether strangers can make themselves an account.
    #[must_use]
    pub fn is_open_to_strangers(&self) -> bool {
        let is_open = |p: &OidcProvider| p.allow_registration && p.open_to_anyone;
        self.registration == Registration::Open || self.oidc.iter().any(is_open)
    }
}

fn default_oidc_scopes() -> Vec<String> {
    vec![
        "openid".to_owned(),
        "email".to_owned(),
        "profile".to_owned(),
    ]
}

const fn yes() -> bool {
    true
}

const fn default_idle_days() -> u32 {
    14
}

const fn default_absolute_days() -> u32 {
    30
}

const fn default_bot_token_days() -> u32 {
    30
}

const fn default_bot_token_max_days() -> u32 {
    90
}

impl Default for Auth {
    fn default() -> Self {
        Self {
            registration: Registration::default(),
            require_mfa_for_admins: true,
            session_idle_days: default_idle_days(),
            session_absolute_days: default_absolute_days(),
            users_can_create_orgs: true,
            bot_token_default_days: default_bot_token_days(),
            bot_token_max_days: default_bot_token_max_days(),
            oidc: Vec::new(),
        }
    }
}

/// How the SMTP connection is secured.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SmtpTls {
    /// Plain connection upgraded with STARTTLS (required, not opportunistic).
    #[default]
    Starttls,
    /// TLS from the start (port 465).
    Tls,
    /// No encryption: only for a relay on the same host or a test catcher.
    None,
}

/// Outbound email. Without `host`, email is off and the UI hides it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Smtp {
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_smtp_port")]
    pub port: u16,
    #[serde(default)]
    pub tls: SmtpTls,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password_file: Option<PathBuf>,
    /// Sender, e.g. `Slath <noreply@example.org>`.
    #[serde(default)]
    pub from: String,
}

impl Smtp {
    /// True if email is configured.
    #[must_use]
    pub fn enabled(&self) -> bool {
        !self.host.trim().is_empty()
    }
}

const fn default_smtp_port() -> u16 {
    587
}

impl Default for Smtp {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: default_smtp_port(),
            tls: SmtpTls::default(),
            username: String::new(),
            password_file: None,
            from: String::new(),
        }
    }
}

/// Every limit Slath enforces. Nothing is unbounded.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    /// Tree, blob, log, diff, and blame operations.
    pub git_read_timeout: Dur,
    /// Upload/receive-pack with no I/O.
    pub git_transport_idle_timeout: Dur,
    /// Concurrent Git processes for transfers and one-off commands; 0
    /// means 2 × CPUs. A push's hooks run on the permit of the push, and
    /// object readers kept open while other commands run aren't counted.
    pub git_max_concurrent: usize,
    /// Maximum pack size of one push.
    pub push_max_bytes: Bytes,
    /// Size above which a warning is shown after a push; 0 disables it.
    pub repo_soft_quota_bytes: Bytes,
    /// Largest file that is highlighted or rendered as Markdown.
    pub render_max_file_bytes: Bytes,
    /// HTML of a file's lines in the source and blame views: shown without
    /// highlighting if that would take more, and cut after the lines that
    /// fit.
    pub source_max_html_bytes: Bytes,
    pub diff_max_files: usize,
    pub diff_max_lines: usize,
    /// Longer lines get no character-level emphasis.
    pub diff_intraline_max_line_bytes: usize,
    /// Files with more paired lines get no character-level emphasis.
    pub diff_intraline_max_pairs: usize,
    /// Diffs highlight a file's sides only up to this size each; larger
    /// files show plain, with a note.
    pub diff_highlight_max_file_bytes: Bytes,
    /// And only up to this much source per diff page in all.
    pub diff_highlight_max_bytes: Bytes,
    pub review_max_commits: usize,
    /// Recording merge request revisions during a push, for its feedback.
    pub push_feedback_timeout: Dur,
    /// Request bodies (API and UI); pushes are limited separately.
    pub http_max_body_bytes: Bytes,
    pub attachment_max_bytes: Bytes,
    /// Width times height of an uploaded image, and of all frames of an
    /// animated one together, as their container declares them (only the
    /// first frame is decoded); larger images are refused.
    pub image_max_pixels: u64,
    /// Image decodes (attachments, avatars, logos) running at once; more
    /// wait their turn.
    pub image_max_concurrent: usize,
    /// The longest a repository import may run.
    pub import_timeout: Dur,
    /// Uploaded avatar images (before re-encoding).
    pub avatar_max_bytes: Bytes,
    /// Uploaded instance logos (SVG, or PNG or WebP before re-encoding).
    pub logo_max_bytes: Bytes,
    /// How long an unused attachment or avatar file is kept before it is
    /// deleted (backups taken meanwhile still find it).
    pub blob_grace_period: Dur,
    /// The subject of a commit or tag, and a person's name and address in
    /// it, where lists show them; longer ones are cut (at least 256 bytes
    /// stay).
    pub commit_subject_max_bytes: Bytes,
    /// Issue and merge request descriptions and comments.
    pub text_max_bytes: Bytes,
    /// How deep quotes, lists, and other markup of a rendered document may
    /// be nested; deeper markup is left out and its text kept.
    pub markdown_max_nesting: usize,
    /// HTML of a rendered document; one with more is shown as its source.
    pub markdown_max_html_bytes: Bytes,
    /// Maximum `limit` of list endpoints.
    pub api_page_max: usize,
    pub archive_timeout: Dur,
    /// Webhooks per repository or organization.
    pub webhooks_per_owner: usize,
    /// Email addresses of one account, its primary one included.
    pub emails_per_account: usize,
    /// Branches and tags of one push that start workflows. A push of more,
    /// such as that of a whole mirror, does so only for the default branch.
    pub ci_refs_per_push: usize,
    /// The inputs of a workflow that is started by hand, names and values
    /// together, in characters.
    pub ci_input_chars: usize,
    /// The changed test files that a workflow can read. If a merge request
    /// changes more, it reads none.
    pub ci_changed_tests: usize,
    /// The log of one CI job.
    pub ci_log_bytes: Bytes,
    /// The end of a failed job's log in answers for agents.
    pub failure_log_lines: u64,
    pub failure_log_bytes: Bytes,
    /// All outputs of one CI job together.
    pub ci_output_bytes: Bytes,
    /// One artifact of a CI job.
    pub ci_artifact_bytes: Bytes,
    pub ci_artifacts_per_run: usize,
    /// One file of a release.
    pub release_asset_bytes: Bytes,
    pub release_assets: usize,
    /// How often a run can be started, the first time included.
    pub ci_attempts_per_run: usize,
    /// The changes at the front of a merge queue that are tested at once.
    pub merge_queue_candidates: usize,
    /// Most commits that a merge queue with lanes tests at the same time,
    /// over all lanes.
    pub merge_queue_lane_candidates: usize,
    /// One entry of a cache of CI jobs.
    pub ci_cache_bytes: Bytes,
    pub ci_caches_per_repo: usize,
    /// The log rows that a runner sends at once.
    pub ci_report_bytes: Bytes,
    /// The identities for other services that one job gets.
    pub ci_identities_per_job: u32,
    /// How long a runner's request for a job waits until there is one.
    pub ci_task_wait: Dur,
    /// The CI secrets of a repository or an organization, and as many
    /// variables.
    pub ci_values_per_owner: usize,
    pub ci_secret_bytes: Bytes,
    /// The repositories chosen for one secret of an organization.
    pub ci_repositories_per_secret: usize,
    /// Each run keeps its variables, so they're small.
    pub ci_variable_bytes: Bytes,
    /// Line annotations (findings) per commit status.
    pub status_annotations: usize,
    /// The longest message of one annotation.
    pub status_annotation_max_bytes: Bytes,
    /// Affected targets per commit status.
    pub status_targets: usize,
    /// How long one search in the files of a commit may take, how much it
    /// may read, and how many lines it finds. It returns what it has when
    /// it reaches one of these.
    pub code_search_time: Dur,
    pub code_search_bytes: Bytes,
    pub code_search_lines: usize,
    /// Larger files aren't searched.
    pub code_search_file_bytes: Bytes,
    /// Searches in files at the same time. Everybody has one of them, and
    /// visitors without an account at most half of them together.
    pub code_searches: usize,
    /// The longest interdiff a merge request iteration response carries;
    /// the plain-text interdiff serves longer ones.
    pub iteration_interdiff_max_bytes: Bytes,
    /// The longest an agent's request waits for a change. Proxies often
    /// give up after 60 seconds.
    pub agent_wait: Dur,
    /// How many requests of one account wait at the same time.
    pub agent_waits_per_user: u32,
    /// The longest one repository maintenance run may take, regular or
    /// deep; also its lease.
    pub repo_maintenance_timeout: Dur,
    /// Computing a tree view's last change per entry in the request; past
    /// it a background job finishes it.
    pub tree_last_change_timeout: Dur,
    /// The source of one Mermaid diagram in a rendered document; larger
    /// ones stay code.
    pub diagram_max_source_bytes: Bytes,
    /// Mermaid diagrams drawn per rendered document; the rest stay code.
    pub diagrams_per_document: usize,
    /// Drawing all Mermaid diagrams of one rendered document; those left
    /// when it's over stay code.
    pub diagram_render_timeout: Dur,
    /// Outdated readiness snapshots one merge request list view (or one
    /// Your work page) computes before grouping; any more are grouped as
    /// not computed yet.
    pub mr_list_readiness_rebuilds: usize,
    /// Saved merge request list views per user and repository.
    pub saved_views_per_repo: usize,
    /// Merge requests in one linked group.
    pub mr_group_members: usize,
    /// Concurrent archive downloads.
    pub archive_max_concurrent: usize,
    /// API requests per hour for an authenticated principal.
    pub api_requests_per_hour: u32,
    /// API requests per hour per IP for anonymous clients.
    pub api_anonymous_requests_per_hour: u32,
    /// API requests per hour for a bot account (lower than for people).
    pub bot_requests_per_hour: u32,
    /// Pushes per hour for a bot account (over HTTP and SSH together);
    /// people's pushes aren't limited.
    pub bot_pushes_per_hour: u32,
    /// Failed logins per account per 15 minutes before throttling.
    pub login_failures_per_account: u32,
    /// Failed logins per IP per 15 minutes before throttling.
    pub login_failures_per_ip: u32,
    /// SSH key lookups per second (sshd's `AuthorizedKeysCommand`).
    pub ssh_key_lookups_per_second: u32,
    /// Background jobs run concurrently by one server.
    pub job_workers: usize,
    /// Items per batch of a background migration.
    pub background_migration_batch: u32,
    /// Pause between batches of a background migration (rate limit).
    pub background_migration_interval: Dur,
    /// Largest agent context record (the request body).
    pub context_record_max_bytes: Bytes,
    /// Transcript entries per agent context record.
    pub context_transcript_entries: usize,
    /// Largest change brief (the request body).
    pub brief_max_bytes: Bytes,
    /// Images one brief item may show.
    pub brief_item_media: usize,
    /// Images the briefs of one merge request revision may show together.
    pub brief_revision_media: usize,
    /// Largest lockfile whose packages a diff's facts compare.
    pub facts_file_max_bytes: Bytes,
    /// Diffs whose Git facts are kept in memory (0: none).
    pub facts_cache_entries: usize,
    /// Files of the default branch's tree the path classes page counts
    /// and proposes classes from; past it, counts are cut and say so.
    pub path_classes_tree_max_files: usize,
    /// Issue templates read from a default branch; the rest is reported.
    pub issue_templates: usize,
    /// Private security reports that an account can file within a day, in
    /// all repositories together.
    pub reports_per_day: u32,
    /// Issues, comments, accounts, and other things that an account can
    /// report to the administrators within a day.
    pub content_reports_per_day: u32,
    /// Days after which a report to the administrators that they have
    /// resolved is deleted, with its copy of what was reported.
    pub content_report_days: u32,
    /// Days for which an account that a stranger has made counts as new, and
    /// can make only the following within a day; 0 turns this off. Issues,
    /// merge requests, and comments count where the account has no role.
    pub new_account_days: u32,
    /// Issues and merge requests together.
    pub new_account_items_per_day: u32,
    pub new_account_comments_per_day: u32,
    /// Forks and imports, too.
    pub new_account_repositories_per_day: u32,
    /// Owner files (`OWNERS.toml`) read from a default branch; past it, the
    /// owners requirement fails closed.
    pub owner_files_max: usize,
    /// Owners requested as reviewers per revision of a merge request.
    pub owner_requests_per_revision: usize,
    /// Text of agent instruction files delivered at once, in path order;
    /// files past it come without their text.
    pub instructions_max_bytes: Bytes,
    /// Agent instruction files delivered at once; past it, the list is cut
    /// and says so.
    pub instructions_max_files: usize,
    /// Paths a work order's scoped tree lists at once; past it, the list
    /// is cut and says so.
    pub scope_tree_max_paths: usize,
    /// Merge requests one hourly sweep of review reminders looks at, those
    /// waiting longest first; the rest wait for the next sweep.
    pub review_reminders_per_sweep: usize,
    /// What a change of a branch is compared with: more commits in one
    /// update only count together, and a longer patch, or one that changes
    /// lines of more files, isn't compared with what landed before.
    pub outcome_commits: usize,
    pub outcome_patch_bytes: usize,
    pub outcome_files: usize,
    /// Most commits of a branch in `maintenance.outcome_days`.
    pub outcome_history: usize,
    /// Most revisions a work order may make, over all its merge requests.
    pub work_order_max_revisions: u32,
    /// Most minutes CI may work for a work order, over all its jobs.
    pub work_order_max_ci_minutes: u32,
    /// Longest a work order may run, in days.
    pub work_order_max_days: u32,
    /// How long a work order's task token lasts before it's claimed again.
    pub task_token_minutes: u32,
    /// Largest text file push protection scans; a bigger one rejects the push.
    pub secret_scan_file_max_bytes: Bytes,
    /// Most new content one push may have for the scan; more rejects it.
    pub secret_scan_push_max_bytes: Bytes,
    /// The longest the scan of one push may take; longer rejects it.
    pub secret_scan_timeout: Dur,
}

impl Default for Limits {
    fn default() -> Self {
        const MIB: u64 = 1024 * 1024;
        Self {
            git_read_timeout: Dur::secs(30),
            git_transport_idle_timeout: Dur::secs(600),
            git_max_concurrent: 0,
            push_max_bytes: Bytes(2 * 1024 * MIB),
            repo_soft_quota_bytes: Bytes(0),
            render_max_file_bytes: Bytes(MIB),
            source_max_html_bytes: Bytes(8 * MIB),
            diff_max_files: 300,
            diff_max_lines: 20_000,
            diff_intraline_max_line_bytes: 1000,
            diff_intraline_max_pairs: 2000,
            diff_highlight_max_file_bytes: Bytes(512 * 1024),
            diff_highlight_max_bytes: Bytes(4 * MIB),
            review_max_commits: 250,
            push_feedback_timeout: Dur::secs(3),
            http_max_body_bytes: Bytes(10 * MIB),
            attachment_max_bytes: Bytes(25 * MIB),
            image_max_pixels: 40_000_000,
            image_max_concurrent: 2,
            avatar_max_bytes: Bytes(5 * MIB),
            logo_max_bytes: Bytes(MIB),
            import_timeout: Dur::secs(3600),
            blob_grace_period: Dur::secs(86_400),
            commit_subject_max_bytes: Bytes(1024),
            text_max_bytes: Bytes(256 * 1024),
            markdown_max_nesting: 100,
            markdown_max_html_bytes: Bytes(4 * MIB),
            api_page_max: 100,
            archive_timeout: Dur::secs(120),
            webhooks_per_owner: 20,
            emails_per_account: 10,
            ci_refs_per_push: 20,
            ci_input_chars: 65_535,
            ci_changed_tests: 1000,
            ci_log_bytes: Bytes(64 * 1024 * 1024),
            failure_log_lines: 100,
            failure_log_bytes: Bytes(8 * 1024),
            ci_output_bytes: Bytes(1024 * 1024),
            ci_artifact_bytes: Bytes(1024 * MIB),
            ci_artifacts_per_run: 500,
            release_asset_bytes: Bytes(2048 * MIB),
            release_assets: 100,
            ci_attempts_per_run: 20,
            merge_queue_candidates: 5,
            merge_queue_lane_candidates: 20,
            ci_cache_bytes: Bytes(2048 * MIB),
            ci_caches_per_repo: 5000,
            ci_report_bytes: Bytes(1024 * 1024),
            ci_identities_per_job: 100,
            ci_task_wait: Dur::secs(30),
            ci_values_per_owner: 100,
            ci_secret_bytes: Bytes(48 * 1024),
            ci_repositories_per_secret: 500,
            ci_variable_bytes: Bytes(4 * 1024),
            status_annotations: 50,
            status_annotation_max_bytes: Bytes(4096),
            status_targets: 500,
            code_search_time: Dur::secs(10),
            code_search_bytes: Bytes(2048 * MIB),
            code_search_lines: 1000,
            code_search_file_bytes: Bytes(MIB),
            code_searches: 4,
            iteration_interdiff_max_bytes: Bytes(1024 * 1024),
            agent_wait: Dur::secs(50),
            agent_waits_per_user: 20,
            repo_maintenance_timeout: Dur::secs(3600),
            tree_last_change_timeout: Dur::secs(2),
            diagram_max_source_bytes: Bytes(32 * 1024),
            diagrams_per_document: 20,
            diagram_render_timeout: Dur::secs(1),
            mr_list_readiness_rebuilds: 100,
            saved_views_per_repo: 20,
            mr_group_members: 10,
            archive_max_concurrent: 4,
            api_requests_per_hour: 5000,
            api_anonymous_requests_per_hour: 300,
            bot_requests_per_hour: 2000,
            bot_pushes_per_hour: 600,
            login_failures_per_account: 10,
            login_failures_per_ip: 50,
            ssh_key_lookups_per_second: 200,
            job_workers: 4,
            background_migration_batch: 500,
            background_migration_interval: Dur::millis(100),
            context_record_max_bytes: Bytes(MIB),
            context_transcript_entries: 2000,
            brief_max_bytes: Bytes(64 * 1024),
            brief_item_media: 10,
            brief_revision_media: 50,
            facts_file_max_bytes: Bytes(8 * 1024 * 1024),
            facts_cache_entries: 512,
            path_classes_tree_max_files: 100_000,
            issue_templates: 50,
            reports_per_day: 10,
            content_reports_per_day: 20,
            content_report_days: 90,
            new_account_days: 3,
            new_account_items_per_day: 10,
            new_account_comments_per_day: 50,
            new_account_repositories_per_day: 10,
            owner_files_max: 10_000,
            owner_requests_per_revision: 20,
            instructions_max_bytes: Bytes(256 * 1024),
            instructions_max_files: 100,
            scope_tree_max_paths: 10_000,
            review_reminders_per_sweep: 1000,
            outcome_commits: 100,
            outcome_patch_bytes: 1024 * 1024,
            outcome_files: 200,
            outcome_history: 20_000,
            work_order_max_revisions: 200,
            work_order_max_ci_minutes: 10_000,
            work_order_max_days: 30,
            task_token_minutes: 60,
            secret_scan_file_max_bytes: Bytes(8 * MIB),
            secret_scan_push_max_bytes: Bytes(512 * MIB),
            secret_scan_timeout: Dur::secs(60),
        }
    }
}

impl Limits {
    /// `git_max_concurrent`, with 0 resolved to 2 × CPUs.
    #[must_use]
    pub fn git_max_concurrent(&self, cpus: usize) -> usize {
        if self.git_max_concurrent == 0 {
            2 * cpus.max(1)
        } else {
            self.git_max_concurrent
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ci {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_ci_concurrent")]
    pub max_concurrent_per_repo: u32,
    /// How long a runner can say nothing about its job before the job is
    /// taken away from it.
    #[serde(default = "default_ci_idle")]
    pub task_idle_timeout: Dur,
    #[serde(default = "default_ci_artifacts")]
    pub max_artifact_bytes_per_repo: Bytes,
    /// The longest that artifacts are kept, and how long if the workflow
    /// doesn't say it.
    #[serde(default = "default_ci_artifact_retention")]
    pub artifact_retention_days: u32,
    /// What CI jobs keep for later runs. The least used goes first.
    #[serde(default = "default_ci_caches")]
    pub max_cache_bytes_per_repo: Bytes,
    /// How long an entry is kept that nobody uses.
    #[serde(default = "default_ci_cache_retention")]
    pub cache_retention_days: u32,
    #[serde(default = "default_ci_retention")]
    pub run_retention_days: u32,
    /// Inputs that an action runs as a script, by action (`owner/name`).
    /// Like `run`, they can't contain expressions. `script` of
    /// `actions/github-script` always counts.
    #[serde(default)]
    pub script_inputs: BTreeMap<String, Vec<String>>,
    /// Namespaces of this instance with actions, such as mirrors, in the
    /// order in which they're searched.
    #[serde(default)]
    pub action_sources: Vec<String>,
    /// Where single actions are (`namespace/name`), by the name that
    /// workflows use (`owner/name`). Comes before the sources.
    #[serde(default)]
    pub actions: BTreeMap<String, String>,
}

impl Ci {
    /// Says what's wrong with the names in it.
    pub fn validate(&self) -> Result<(), String> {
        let is_part = |part: &str| {
            let is_known = |b: u8| b.is_ascii_alphanumeric() || b"-_.".contains(&b);
            !part.is_empty() && !part.starts_with(['.', '-']) && part.bytes().all(is_known)
        };
        if let Some(bad) = self.action_sources.iter().find(|name| !is_part(name)) {
            return Err(format!("ci.action_sources: {bad:?} isn’t a namespace"));
        }
        let names = self.actions.iter().flat_map(|(name, at)| [name, at]);
        for name in names {
            if !name
                .split_once('/')
                .is_some_and(|(a, b)| is_part(a) && is_part(b))
            {
                return Err(format!(
                    "ci.actions: {name:?} isn’t a repository like “owner/name”"
                ));
            }
        }
        Ok(())
    }

    /// Whether jobs may take actions from an internal repository, too.
    #[must_use]
    pub fn has_actions(&self, namespace: &str, name: &str) -> bool {
        let is_source = |source: &String| source.eq_ignore_ascii_case(namespace);
        self.action_sources.iter().any(is_source)
            || self.actions.values().any(|at| {
                at.split_once('/').is_some_and(|(ns, repo)| {
                    ns.eq_ignore_ascii_case(namespace) && repo.eq_ignore_ascii_case(name)
                })
            })
    }

    /// Where a repository of actions can be on this instance, the likeliest
    /// place first.
    #[must_use]
    pub fn places_of(&self, owner: &str, name: &str) -> Vec<(String, String)> {
        let asked = format!("{owner}/{name}");
        let mapped = self.actions.iter();
        let mapped = mapped.filter(|(of, _)| of.eq_ignore_ascii_case(&asked));
        let mapped = mapped.filter_map(|(_, at)| at.split_once('/'));
        let sources = self.action_sources.iter().map(|source| (&**source, name));
        let all = mapped.chain(sources).chain([(owner, name)]);
        all.map(|(ns, name)| (ns.to_owned(), name.to_owned()))
            .collect()
    }
}

const fn default_ci_concurrent() -> u32 {
    4
}

const fn default_ci_idle() -> Dur {
    Dur::secs(120)
}

const fn default_ci_artifacts() -> Bytes {
    Bytes(2 * 1024 * 1024 * 1024)
}

const fn default_ci_artifact_retention() -> u32 {
    30
}

const fn default_ci_caches() -> Bytes {
    Bytes(5 * 1024 * 1024 * 1024)
}

const fn default_ci_cache_retention() -> u32 {
    30
}

const fn default_ci_retention() -> u32 {
    90
}

impl Default for Ci {
    fn default() -> Self {
        Self {
            enabled: false,
            max_concurrent_per_repo: default_ci_concurrent(),
            task_idle_timeout: default_ci_idle(),
            max_artifact_bytes_per_repo: default_ci_artifacts(),
            artifact_retention_days: default_ci_artifact_retention(),
            max_cache_bytes_per_repo: default_ci_caches(),
            cache_retention_days: default_ci_cache_retention(),
            run_retention_days: default_ci_retention(),
            script_inputs: BTreeMap::new(),
            action_sources: Vec::new(),
            actions: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Maintenance {
    #[serde(default = "default_reconcile_interval")]
    pub reconcile_interval: Dur,
    #[serde(default = "default_deleted_repo_days")]
    pub deleted_repo_days: u32,
    #[serde(default = "default_audit_retention_days")]
    pub audit_retention_days: u32,
    /// Days between full repacks of a repository with path-walk packing;
    /// 0: never.
    #[serde(default = "default_deep_repack_days")]
    pub deep_repack_days: u32,
    /// Days in which a change of lines that have landed says something about
    /// their review.
    #[serde(default = "default_outcome_days")]
    pub outcome_days: u32,
    /// How often review reminders that are due go out.
    #[serde(default = "default_review_reminder_interval")]
    pub review_reminder_interval: Dur,
}

const fn default_outcome_days() -> u32 {
    14
}

const fn default_review_reminder_interval() -> Dur {
    Dur::secs(3600)
}

const fn default_deep_repack_days() -> u32 {
    30
}

const fn default_reconcile_interval() -> Dur {
    Dur::secs(3600)
}

const fn default_deleted_repo_days() -> u32 {
    7
}

const fn default_audit_retention_days() -> u32 {
    365
}

impl Default for Maintenance {
    fn default() -> Self {
        Self {
            reconcile_interval: default_reconcile_interval(),
            deleted_repo_days: default_deleted_repo_days(),
            audit_retention_days: default_audit_retention_days(),
            deep_repack_days: default_deep_repack_days(),
            outcome_days: default_outcome_days(),
            review_reminder_interval: default_review_reminder_interval(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ui {
    /// Let user content (README images, badges) load from `https:` origins.
    #[serde(default = "yes")]
    pub external_images: bool,
    /// Links at the end of every page, such as an imprint or a privacy policy.
    #[serde(default)]
    pub footer_links: Vec<FooterLink>,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            external_images: true,
            footer_links: Vec::new(),
        }
    }
}

/// A link that the instance's administrators show on every page.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FooterLink {
    pub title: String,
    pub url: String,
}

impl Ui {
    /// The most links, and the longest title, that fit under a page.
    const MAX_FOOTER_LINKS: usize = 6;
    const MAX_FOOTER_TITLE: usize = 40;

    /// # Errors
    /// Names the link that can't be shown, and why.
    pub fn validate(&self) -> Result<(), String> {
        if self.footer_links.len() > Self::MAX_FOOTER_LINKS {
            let most = Self::MAX_FOOTER_LINKS;
            return Err(format!("ui.footer_links: at most {most} links"));
        }
        for FooterLink { title, url } in &self.footer_links {
            let length = title.chars().count();
            if title.trim().is_empty() || length > Self::MAX_FOOTER_TITLE {
                let most = Self::MAX_FOOTER_TITLE;
                return Err(format!(
                    "ui.footer_links: the title {title:?} needs 1 to {most} characters"
                ));
            }
            let host = ["https://", "http://"]
                .iter()
                .find_map(|scheme| url.strip_prefix(scheme));
            let is_plain = |c: char| !c.is_whitespace() && !c.is_control();
            if !host
                .is_some_and(|h| h.starts_with(char::is_alphanumeric) && h.chars().all(is_plain))
            {
                return Err(format!(
                    "ui.footer_links: {url:?} isn’t an address that starts with https://"
                ));
            }
        }
        Ok(())
    }
}

/// A time of day in UTC, written `HH:MM`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DailyTime {
    pub hour: u8,
    pub minute: u8,
}

impl std::str::FromStr for DailyTime {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let bad = || format!("invalid time {s:?} (use HH:MM, in UTC)");
        let (h, m) = s.split_once(':').ok_or_else(bad)?;
        let (hour, minute): (u8, u8) =
            (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
        if h.len() != 2 || m.len() != 2 || hour > 23 || minute > 59 {
            return Err(bad());
        }
        Ok(Self { hour, minute })
    }
}

impl<'de> Deserialize<'de> for DailyTime {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

impl DailyTime {
    /// Seconds from `now` (Unix seconds) until the next occurrence.
    #[must_use]
    pub fn seconds_until_next(self, now: i64) -> i64 {
        let day = 86_400;
        let at = i64::from(self.hour) * 3600 + i64::from(self.minute) * 60;
        let today = now.rem_euclid(day);
        let wait = (at - today).rem_euclid(day);
        if wait == 0 { day } else { wait }
    }
}

/// Scheduled backups into `<data_dir>/backups`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backup {
    /// Daily, at this UTC time; none without it.
    #[serde(default)]
    pub schedule: Option<DailyTime>,
    /// Newest scheduled backups to keep (others are deleted; at least 1).
    #[serde(default = "default_backup_keep")]
    pub keep: u32,
}

impl Default for Backup {
    fn default() -> Self {
        Self {
            schedule: None,
            keep: default_backup_keep(),
        }
    }
}

fn default_backup_keep() -> u32 {
    7
}

/// How strictly push protection treats a repository's findings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScanMode {
    /// No scanning.
    #[default]
    Off,
    /// Findings are reported but don't block.
    Warn,
    /// Findings of block rules reject the push.
    Block,
}

impl ScanMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Warn => "warn",
            Self::Block => "block",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "off" => Some(Self::Off),
            "warn" => Some(Self::Warn),
            "block" => Some(Self::Block),
            _ => None,
        }
    }
}

/// Sensitive paths for every repository, on top of the built-in ones.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SensitivePathsConfig {
    /// Globs added for every repository; nothing removes built-in paths.
    #[serde(default)]
    pub extra: Vec<String>,
}

impl SensitivePathsConfig {
    /// Checks the globs as repositories' own are checked.
    pub fn validate(&self) -> Result<(), String> {
        use crate::sensitive_paths::{MAX_EXTRA, invalid_glob};
        if self.extra.len() > MAX_EXTRA {
            return Err(format!("sensitive_paths.extra: at most {MAX_EXTRA} globs"));
        }
        for g in &self.extra {
            if let Some(why) = invalid_glob(g) {
                return Err(format!("sensitive_paths.extra: {g:?} {why}"));
            }
        }
        Ok(())
    }
}

/// Push protection: secrets are rejected before they enter a repository.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PushProtection {
    /// The mode every repository has at least (repositories choose a
    /// stricter one; new ones start with `block`).
    #[serde(default)]
    pub minimum: ScanMode,
    /// Built-in rule IDs to turn off.
    #[serde(default)]
    pub disable: Vec<String>,
    /// Additional rules.
    #[serde(default, rename = "rule")]
    pub rules: Vec<ScanRule>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScanRule {
    pub id: String,
    pub description: String,
    /// A regular expression (Rust `regex` syntax); a `secret` group, if
    /// present, is the secret.
    pub regex: String,
    /// `block` or `warn`.
    pub tier: ScanMode,
}

impl PushProtection {
    /// The rule set this configuration describes.
    pub fn rule_set(&self) -> Result<crate::secret_scan::RuleSet, String> {
        let custom = self
            .rules
            .iter()
            .map(|r| {
                let tier = match r.tier {
                    ScanMode::Block => crate::secret_scan::Tier::Block,
                    ScanMode::Warn => crate::secret_scan::Tier::Warn,
                    ScanMode::Off => {
                        return Err(format!(
                            "push_protection rule {}: tier must be block or warn",
                            r.id
                        ));
                    }
                };
                Ok(crate::secret_scan::CustomRule {
                    id: r.id.clone(),
                    description: r.description.clone(),
                    regex: r.regex.clone(),
                    tier,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        crate::secret_scan::RuleSet::new(&self.disable, &custom).map_err(|e| e.to_string())
    }
}

/// Importing repositories from other servers.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Import {
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Also allow `http://` URLs (credentials and data travel unencrypted).
    #[serde(default)]
    pub allow_http: bool,
    /// Networks that may be imported from although the address policy
    /// denies them (internal servers), e.g. `["10.20.0.0/16"]`.
    #[serde(default, deserialize_with = "cidrs")]
    pub allow_networks: Vec<crate::net::Cidr>,
}

fn cidrs<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<crate::net::Cidr>, D::Error> {
    Vec::<String>::deserialize(d)?
        .iter()
        .map(|s| s.parse().map_err(serde::de::Error::custom))
        .collect()
}

impl Default for Import {
    fn default() -> Self {
        Self {
            enabled: true,
            allow_http: false,
            allow_networks: Vec::new(),
        }
    }
}

/// Outbound webhook deliveries.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Webhooks {
    /// Also allow `http://` URLs (payloads travel unencrypted).
    #[serde(default)]
    pub allow_http: bool,
    /// Networks webhooks may reach although the address policy denies
    /// them (internal receivers), e.g. `["10.20.0.0/16"]`.
    #[serde(default, deserialize_with = "cidrs")]
    pub allow_networks: Vec<crate::net::Cidr>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Upgrade {
    /// Back up before `serve` applies an update at start.
    #[serde(default = "yes")]
    pub auto_backup: bool,
    /// Newest pre-upgrade backups kept after a new one succeeds (0: all).
    #[serde(default = "default_backups_kept")]
    pub backups_kept: u32,
    /// Opt-in: ask `feed_url` for new releases once a day.
    #[serde(default)]
    pub check_for_updates: bool,
    #[serde(default = "default_feed_url")]
    pub feed_url: String,
}

impl Default for Upgrade {
    fn default() -> Self {
        Self {
            auto_backup: true,
            backups_kept: default_backups_kept(),
            check_for_updates: false,
            feed_url: default_feed_url(),
        }
    }
}

fn default_backups_kept() -> u32 {
    2
}

fn default_feed_url() -> String {
    "https://api.github.com/repos/slath-org/slath/releases".to_owned()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Log {
    #[serde(default)]
    pub format: LogFormat,
    #[serde(default = "default_level")]
    pub level: String,
}

fn default_level() -> String {
    "info".to_owned()
}

impl Default for Log {
    fn default() -> Self {
        Self {
            format: LogFormat::default(),
            level: default_level(),
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    #[default]
    Json,
    Pretty,
}

/// `server.public_url`: an `http`/`https` origin without path, query, or
/// fragment, stored without a trailing slash.
#[derive(Clone, PartialEq, Eq)]
pub struct PublicUrl {
    origin: String,
    https: bool,
    host: String,
}

impl PublicUrl {
    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim_end_matches('/');
        let (https, rest) = if let Some(r) = s.strip_prefix("https://") {
            (true, r)
        } else if let Some(r) = s.strip_prefix("http://") {
            (false, r)
        } else {
            return Err("public_url must start with http:// or https://".to_owned());
        };
        if rest.is_empty()
            || rest
                .bytes()
                .any(|b| matches!(b, b'/' | b'?' | b'#' | b'@') || b.is_ascii_whitespace())
        {
            return Err("public_url must be an origin like https://git.example.org".to_owned());
        }
        let (host, port) = if let Some(v6) = rest.strip_prefix('[') {
            let (h, after) = v6
                .split_once(']')
                .ok_or("public_url has an unterminated IPv6 address")?;
            (h, after.strip_prefix(':'))
        } else {
            match rest.split_once(':') {
                Some((h, p)) => (h, Some(p)),
                None => (rest, None),
            }
        };
        if host.is_empty() || port.is_some_and(|p| p.parse::<u16>().is_err()) {
            return Err("public_url has an invalid host or port".to_owned());
        }
        Ok(Self {
            origin: format!("{}://{}", if https { "https" } else { "http" }, rest),
            https,
            host: host.to_owned(),
        })
    }

    /// `scheme://host[:port]`, without a trailing slash.
    #[must_use]
    pub fn origin(&self) -> &str {
        &self.origin
    }

    #[must_use]
    pub const fn is_https(&self) -> bool {
        self.https
    }

    /// Host name without port or brackets.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Joins an absolute path (starting with `/`) to the origin.
    #[must_use]
    pub fn join(&self, path: &str) -> String {
        format!("{}{path}", self.origin)
    }
}

impl fmt::Debug for PublicUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PublicUrl({})", self.origin)
    }
}

impl fmt::Display for PublicUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.origin)
    }
}

impl<'de> Deserialize<'de> for PublicUrl {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::parse(&s).map_err(serde::de::Error::custom)
    }
}

/// A duration written as `500ms`, `30s`, `10m`, `1h`, `7d`, or plain seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Dur(pub Duration);

impl Dur {
    #[must_use]
    pub const fn secs(s: u64) -> Self {
        Self(Duration::from_secs(s))
    }

    #[must_use]
    pub const fn millis(ms: u64) -> Self {
        Self(Duration::from_millis(ms))
    }

    #[must_use]
    pub const fn get(self) -> Duration {
        self.0
    }
}

impl FromStr for Dur {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let s = s.trim();
        let split = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
        let (num, unit) = s.split_at(split);
        let n: u64 = num
            .parse()
            .map_err(|_| format!("invalid duration {s:?} (examples: 30s, 10m, 1h)"))?;
        let d = match unit.trim() {
            "" | "s" => Duration::from_secs(n),
            "ms" => Duration::from_millis(n),
            "m" => Duration::from_secs(n.saturating_mul(60)),
            "h" => Duration::from_secs(n.saturating_mul(3600)),
            "d" => Duration::from_secs(n.saturating_mul(86_400)),
            _ => {
                return Err(format!(
                    "invalid duration unit in {s:?} (use ms, s, m, h, d)"
                ));
            }
        };
        Ok(Self(d))
    }
}

impl<'de> Deserialize<'de> for Dur {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Int(u64),
            Str(String),
        }
        match Raw::deserialize(d)? {
            Raw::Int(n) => Ok(Self::secs(n)),
            Raw::Str(s) => s.parse().map_err(serde::de::Error::custom),
        }
    }
}

/// A byte count written as an integer or with a unit (`10MiB`, `2GiB`, `512KiB`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Bytes(pub u64);

impl Bytes {
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    /// The value as `usize`, saturating on 32-bit targets.
    #[must_use]
    pub fn as_usize(self) -> usize {
        usize::try_from(self.0).unwrap_or(usize::MAX)
    }
}

impl FromStr for Bytes {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let s = s.trim();
        let split = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
        let (num, unit) = s.split_at(split);
        let n: u64 = num
            .parse()
            .map_err(|_| format!("invalid size {s:?} (examples: 1048576, 10MiB, 2GiB)"))?;
        let mult: u64 = match unit.trim() {
            "" | "B" => 1,
            "KiB" => 1 << 10,
            "MiB" => 1 << 20,
            "GiB" => 1 << 30,
            "TiB" => 1 << 40,
            _ => {
                return Err(format!(
                    "invalid size unit in {s:?} (use B, KiB, MiB, GiB, TiB)"
                ));
            }
        };
        n.checked_mul(mult)
            .map(Self)
            .ok_or_else(|| format!("size {s:?} is too large"))
    }
}

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Int(u64),
            Str(String),
        }
        match Raw::deserialize(d)? {
            Raw::Int(n) => Ok(Self(n)),
            Raw::Str(s) => s.parse().map_err(serde::de::Error::custom),
        }
    }
}

#[cfg(test)]
mod backup_tests {
    use super::DailyTime;

    #[test]
    fn daily_times() {
        let t: DailyTime = "03:15".parse().unwrap();
        assert_eq!((t.hour, t.minute), (3, 15));
        for bad in ["3:15", "24:00", "03:60", "0315", "03:15:00", ""] {
            assert!(bad.parse::<DailyTime>().is_err(), "{bad}");
        }
        // 2026-11-08T03:00:00Z → 15 minutes; right at 03:15 → a day.
        let three = 1_794_106_800;
        assert_eq!(t.seconds_until_next(three), 900);
        assert_eq!(t.seconds_until_next(three + 900), 86_400);
        assert_eq!(t.seconds_until_next(three + 901), 86_399);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!("30s".parse::<Dur>().unwrap().get(), Duration::from_secs(30));
        assert_eq!(
            "10m".parse::<Dur>().unwrap().get(),
            Duration::from_secs(600)
        );
        assert_eq!(
            "1h".parse::<Dur>().unwrap().get(),
            Duration::from_secs(3600)
        );
        assert_eq!(
            "250ms".parse::<Dur>().unwrap().get(),
            Duration::from_millis(250)
        );
        assert_eq!("45".parse::<Dur>().unwrap().get(), Duration::from_secs(45));
        assert!("1y".parse::<Dur>().is_err());
        assert!("h".parse::<Dur>().is_err());
    }

    #[test]
    fn one_setting_is_a_whole_configuration() {
        let all = "[server]\npublic_url = \"https://git.example.org\"\n";
        let c: Config = toml::from_str(all).unwrap();
        assert_eq!(c.storage.data_dir, default_data_dir());
        assert_eq!(c.storage.run_dir, default_run_dir());
    }

    #[test]
    fn conf_docs_01_the_guide_has_every_setting_of_ci() {
        let guide = include_str!("../../../docs/ci/server.md");
        let row = |name: &str| guide.contains(&format!("\n| `{name}` | "));
        let known = |error: String| {
            let (_, names) = error.split_once("expected one of ").unwrap();
            let names = names.split('`').skip(1).step_by(2);
            names.map(str::to_owned).collect::<Vec<_>>()
        };
        let settings = known(toml::from_str::<Ci>("nothing = 1").unwrap_err().to_string());
        assert!(settings.len() > 10, "{settings:?}");
        for name in &settings {
            assert!(row(name), "{name}");
        }
        let limits = known(
            toml::from_str::<Limits>("nothing = 1")
                .unwrap_err()
                .to_string(),
        );
        let rows = guide.lines().filter_map(|line| line.strip_prefix("| `"));
        for name in rows.filter_map(|row| row.split('`').next()) {
            let is_there = |all: &[String]| all.iter().any(|known| known == name);
            assert!(is_there(&settings) || is_there(&limits), "{name} is gone");
        }
    }

    #[test]
    fn byte_sizes() {
        assert_eq!("10MiB".parse::<Bytes>().unwrap().get(), 10 << 20);
        assert_eq!("2GiB".parse::<Bytes>().unwrap().get(), 2 << 30);
        assert_eq!("17".parse::<Bytes>().unwrap().get(), 17);
        assert!("10MB".parse::<Bytes>().is_err());
        assert!("99999999999TiB".parse::<Bytes>().is_err());
    }

    #[test]
    fn public_urls() {
        let u = PublicUrl::parse("https://git.example.org/").unwrap();
        assert_eq!(u.origin(), "https://git.example.org");
        assert_eq!(u.host(), "git.example.org");
        assert!(u.is_https());
        let u = PublicUrl::parse("http://127.0.0.1:3000").unwrap();
        assert_eq!(u.host(), "127.0.0.1");
        assert_eq!(u.join("/-/login"), "http://127.0.0.1:3000/-/login");
        let u = PublicUrl::parse("http://[::1]:8080").unwrap();
        assert_eq!(u.host(), "::1");
        for bad in [
            "git.example.org",
            "ftp://x",
            "https://",
            "https://x/path",
            "https://x?q",
            "https://u@x",
            "https://x:port",
        ] {
            assert!(PublicUrl::parse(bad).is_err(), "{bad}");
        }
    }
}

/// A configuration key that was renamed. Deprecated keys keep working for
/// at least two minor releases and are never removed within a major
/// version: loading maps them to their replacement with a warning, and
/// `slath config migrate` rewrites files to the replacement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deprecation {
    /// Dotted path of the old key, e.g. `ci.max_parallel`.
    pub old: &'static str,
    /// Dotted path of the replacement.
    pub new: &'static str,
    /// Release that deprecated the key.
    pub since: &'static str,
    /// Release that may remove it (a new major version).
    pub removal: &'static str,
}

/// Every deprecated key. Each entry also needs a `[[deprecation]]` entry in
/// the upgrade notes of the release that introduces it.
pub const DEPRECATED_KEYS: &[Deprecation] = &[];
