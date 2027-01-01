// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Use cases with built-in authorization.
//!
//! Every public operation takes the acting [`Subject`] first and decides
//! itself whether the subject may perform it. Callers (HTTP handlers, the
//! IPC server, the CLI) never query repository-scoped data directly.
#![forbid(unsafe_code)]

pub mod account_deletion;
pub mod accountable;
pub mod accounts;
pub mod action_mirrors;
pub mod admin;
pub mod agent_waits;
pub mod agit;
pub mod apply;
pub mod attachments;
pub mod attention;
pub mod audit;
pub mod auto_merge;
pub mod avatars;
pub mod bgmigrations;
pub mod blobs;
pub mod blocks;
pub mod bot_control;
pub mod bot_workflows;
pub mod bots;
pub mod brief_schema;
pub mod change_briefs;
pub mod change_sources;
mod check_scope;
pub mod ci_actions;
mod ci_affected;
pub mod ci_again;
mod ci_approvals;
pub mod ci_artifacts;
pub mod ci_caches;
pub mod ci_changes;
pub mod ci_dispatch;
pub mod ci_failures;
pub mod ci_files;
pub mod ci_identities;
mod ci_job_groups;
pub mod ci_logs;
mod ci_mr_runs;
pub mod ci_open_runs;
pub(crate) mod ci_queue_runs;
mod ci_reports;
mod ci_retention;
pub mod ci_run_access;
pub mod ci_runs;
mod ci_schedules;
pub mod ci_settings;
pub mod ci_tasks;
pub mod ci_times;
mod ci_trust;
pub mod ci_values;
pub mod ci_vouches;
mod ci_without;
pub mod code_search;
mod conflicts;
pub mod content_reports;
pub mod context_records;
pub mod cross_refs;
pub mod deploy_keys;
pub mod email;
pub mod emails;
pub mod error;
mod fact_rules;
pub mod facts;
pub mod findings;
mod first_branch;
pub mod forks;
pub mod git_identities;
pub mod image_meta;
pub mod imports;
pub mod instructions;
pub mod inventory;
pub mod involvement;
pub mod issues;
pub mod iteration;
pub mod jobs;
pub mod keys;
pub mod labels;
pub mod landed;
pub mod lessons;
pub mod logos;
pub mod maintainer_edits;
pub mod maintenance;
pub mod merge;
pub mod merge_queue;
pub(crate) mod merge_queue_batches;
pub(crate) mod merge_queue_lanes;
mod merge_queue_steps;
pub mod merge_requests;
pub mod mfa;
pub mod mr_answers;
pub mod mr_branches;
pub mod mr_changes;
pub mod mr_groups;
pub mod mr_reviews;
pub mod mr_settings;
pub mod mr_threads;
pub mod net;
pub mod new_accounts;
pub mod notifications;
pub mod oidc;
pub mod one_maintainer;
pub mod orgs;
pub mod origins;
pub mod outcomes;
pub mod outside;
pub mod owner_checks;
pub mod owners;
pub mod partial_landing;
pub mod passkeys;
pub mod path_classes;
mod per_day;
pub mod plans;
pub mod projects;
pub mod protections;
pub mod push;
pub mod push_protection;
pub mod readiness;
pub mod reconcile;
pub mod recovery;
pub mod references;
pub mod registration;
pub mod releases;
mod report_notices;
pub mod reports;
pub mod repos;
pub mod revert;
pub mod review_after;
mod review_requirements;
pub mod runner_about;
pub mod runner_health;
pub mod runner_tests;
pub mod runners;
pub mod saved_views;
pub mod scope_tree;
pub mod search;
pub mod secrets;
pub mod sensitive_paths;
pub mod sessions;
pub mod settings;
pub mod sign_in_ways;
pub mod source_consent;
pub mod stars;
pub mod statuses;
pub mod suggestions;
pub mod tag_rules;
pub mod teams;
pub mod templates;
pub mod tiers;
pub mod tokens;
pub mod tools;
pub mod tree_last_changes;
pub mod update_branch;
pub mod updates;
pub mod waiting;
pub mod webhooks;
pub mod work_orders;
pub(crate) mod workflow_files;
pub mod workflows;
pub mod your_work;

use std::sync::Arc;

pub use error::{Conflict, ConflictCode, FieldError, Result, ServiceError};
use slath_auth::csrf::Csrf;
use slath_core::config::Config;
use slath_db::PgPool;

/// Shared state of the use cases. Cheap to clone.
#[derive(Clone)]
pub struct Services {
    pub pool: PgPool,
    pub config: Arc<Config>,
    pub csrf: Arc<Csrf>,
    /// Signs API pagination cursors (an HMAC like the CSRF tokens).
    pub cursors: Arc<Csrf>,
    pub runner: slath_git::Runner,
    /// Encrypts and decrypts secrets at rest.
    pub envelope: Arc<slath_auth::Envelope>,
    /// The machine that the server runs on, to recognize runners next to it.
    pub machine: Option<Arc<str>>,
    /// Background migrations of this release, in order.
    pub background_registry: Arc<Vec<Arc<dyn slath_db::bgmigrations::BackgroundMigration>>>,
    /// Read-only maintenance as last seen in the database.
    pub maintenance: Arc<maintenance::MaintenanceState>,
    /// The WebAuthn relying party (`None`: passkeys unavailable here).
    pub webauthn: Option<Arc<webauthn_rs::prelude::Webauthn>>,
    /// Attachments and avatars.
    pub blobs: blobs::LocalBlobStore,
    pub(crate) artifacts: blobs::LocalBlobStore,
    pub(crate) caches: blobs::LocalBlobStore,
    /// Signs unsubscribe links in notification emails.
    pub unsubscribe_keys: Arc<Csrf>,
    /// OpenID provider metadata.
    pub oidc_cache: Arc<oidc::OidcCache>,
    /// Requests for reference suggestions per user.
    pub reference_limiter: Arc<references::Limiter>,
    /// Pushes per bot (`[limits] bot_pushes_per_hour`).
    pub bot_push_limiter: Arc<bot_control::PushLimiter>,
    /// Image decodes running at once (`limits.image_max_concurrent`); each
    /// may allocate up to eight bytes per allowed pixel.
    pub image_decodes: Arc<tokio::sync::Semaphore>,
    /// Documents rendering at once: one per CPU core.
    renders: Arc<tokio::sync::Semaphore>,
    /// Push protection's rules (built-in plus the configuration's).
    pub scan_rules: Arc<slath_core::secret_scan::RuleSet>,
    /// The names of all bots, cached.
    pub bot_names: Arc<bots::BotNames>,
    pub avatar_index: Arc<avatars::AvatarIndex>,
    /// The icon sprite's URL, for the few controls rendered here (set
    /// once by the web layer; without it they show text only).
    pub icons_url: Arc<std::sync::OnceLock<String>>,
    /// The uploaded instance logos, cached.
    pub logo_cache: Arc<logos::LogoCache>,
    /// What Git says about recent diffs, for their facts.
    pub facts_cache: Arc<facts::FactsCache>,
    /// Wakes the CI runners that wait for a job.
    pub ci_news: Arc<ci_tasks::News>,
    /// The requests of agents that wait for a change.
    pub agent_waits: Arc<agent_waits::Waits>,
    pub owners_cache: Arc<owners::OwnersCache>,
    pub projects_cache: Arc<projects::ProjectsCache>,
    /// Templates of issues and merge requests by default-branch head.
    pub templates_cache: Arc<templates::TemplatesCache>,
    /// How long the jobs of runs that go on usually take.
    pub times_cache: Arc<ci_times::TimesCache>,
    pub changes_cache: Arc<ci_changes::ChangesCache>,
    code_searches: Arc<code_search::Turns>,
    /// The subjects of the commits in lists of runs.
    pub run_subjects: Arc<ci_open_runs::Subjects>,
}

/// One person's name as typed, pasted, or left by a picker: without
/// surrounding spaces, a leading `@`, or a trailing list separator ("@bob,"
/// is bob).
#[must_use]
pub fn one_name(s: &str) -> &str {
    s.trim()
        .trim_start_matches('@')
        .trim_end_matches(|c: char| c == ',' || c.is_whitespace())
}

impl Services {
    /// Runs an image decode on the blocking pool, at most
    /// `limits.image_max_concurrent` at once; the others wait their turn.
    pub(crate) async fn decode_image<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T> {
        let _permit = self
            .image_decodes
            .acquire()
            .await
            .map_err(ServiceError::internal)?;
        tokio::task::spawn_blocking(f)
            .await
            .map_err(ServiceError::internal)
    }

    /// Renders a document on the blocking pool, so that requests are served
    /// meanwhile, and at most one per CPU core at once; the others wait
    /// their turn. A document keeps its turn until it's done, also when
    /// nobody waits for it any more.
    pub async fn render_document<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T> {
        let turn = Arc::clone(&self.renders)
            .acquire_owned()
            .await
            .map_err(ServiceError::internal)?;
        tokio::task::spawn_blocking(move || {
            let out = f();
            drop(turn);
            out
        })
        .await
        .map_err(ServiceError::internal)
    }

    /// Like [`Self::render_document`], for work on borrowed data: it stays
    /// on this thread, whose other tasks move to another one.
    pub async fn render_in_place<T>(&self, f: impl FnOnce() -> T + Send) -> Result<T> {
        let _turn = self
            .renders
            .acquire()
            .await
            .map_err(ServiceError::internal)?;
        Ok(tokio::task::block_in_place(f))
    }

    /// Markdown rendered with reference markers, from the cache if it has
    /// it (see [`slath_markup::render_with_refs`]).
    pub(crate) async fn render_with_refs(
        &self,
        src: &str,
        ctx: Option<&slath_markup::refs::RefContext>,
    ) -> Result<Arc<str>> {
        let opts = self.markdown_options();
        if let Some(html) = slath_markup::rendered_with_refs(src, &opts, ctx) {
            return Ok(html);
        }
        let (src, ctx) = (src.to_owned(), ctx.cloned());
        self.render_document(move || slath_markup::render_with_refs(&src, opts, ctx.as_ref()))
            .await
    }

    /// How the configuration says documents are rendered, without diagrams.
    #[must_use]
    pub fn markdown_options(&self) -> slath_markup::MarkdownOptions {
        slath_markup::MarkdownOptions {
            external_images: self.config.ui.external_images,
            diagrams: None,
            typographic: false,
            limits: slath_markup::DocumentLimits {
                max_nesting: self.config.limits.markdown_max_nesting,
                max_html_bytes: self.config.limits.markdown_max_html_bytes.as_usize(),
            },
        }
    }

    #[must_use]
    pub fn new(
        pool: PgPool,
        config: Arc<Config>,
        master: &slath_auth::MasterKey,
        runner: slath_git::Runner,
    ) -> Self {
        let webauthn = passkeys::relying_party(&config.server.public_url).map(Arc::new);
        let repo_config: Arc<dyn slath_db::bgmigrations::BackgroundMigration> = Arc::new(
            bgmigrations::RepoConfigRefresh::new(config.storage.data_dir.clone(), runner.clone()),
        );
        let revision_dirs: Arc<dyn slath_db::bgmigrations::BackgroundMigration> = Arc::new(
            bgmigrations::RevisionDirs::new(config.storage.data_dir.clone(), runner.clone()),
        );
        let only_rebased: Arc<dyn slath_db::bgmigrations::BackgroundMigration> = Arc::new(
            bgmigrations::OnlyRebased::new(config.storage.data_dir.clone(), runner.clone()),
        );
        let blobs = blobs::LocalBlobStore::new(&config.storage.data_dir);
        let artifacts = blobs::LocalBlobStore::for_artifacts(&config.storage.data_dir);
        let caches = blobs::LocalBlobStore::for_caches(&config.storage.data_dir);
        // Loading the configuration already checked the operator's rules.
        let scan_rules = Arc::new(
            config
                .push_protection
                .rule_set()
                .unwrap_or_else(|_| slath_core::secret_scan::RuleSet::built_in()),
        );
        let image_decodes = Arc::new(tokio::sync::Semaphore::new(
            config.limits.image_max_concurrent.max(1),
        ));
        let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
        Self {
            image_decodes,
            renders: Arc::new(tokio::sync::Semaphore::new(cores)),
            facts_cache: Arc::default(),
            ci_news: Arc::default(),
            agent_waits: Arc::default(),
            owners_cache: Arc::default(),
            projects_cache: Arc::default(),
            templates_cache: Arc::default(),
            times_cache: Arc::default(),
            changes_cache: Arc::default(),
            code_searches: Arc::new(code_search::Turns::new(config.limits.code_searches)),
            run_subjects: Arc::default(),
            scan_rules,
            pool,
            config,
            csrf: Arc::new(Csrf::new(master.derive("csrf"))),
            cursors: Arc::new(Csrf::new(master.derive("api-cursor"))),
            unsubscribe_keys: Arc::new(Csrf::new(master.derive("unsubscribe"))),
            runner,
            envelope: Arc::new(slath_auth::Envelope::new(master, &[])),
            machine: None,
            background_registry: Arc::new(vec![repo_config, revision_dirs, only_rebased]),
            maintenance: Arc::default(),
            webauthn,
            blobs,
            artifacts,
            caches,
            reference_limiter: Arc::default(),
            bot_push_limiter: Arc::default(),
            oidc_cache: Arc::default(),
            bot_names: Arc::default(),
            avatar_index: Arc::default(),
            icons_url: Arc::default(),
            logo_cache: Arc::default(),
        }
    }

    /// Adds old master keys (`secrets.old_key_files`) for decrypting values
    /// that haven't been rotated yet.
    #[must_use]
    pub fn with_old_keys(
        mut self,
        master: &slath_auth::MasterKey,
        old: &[slath_auth::MasterKey],
    ) -> Self {
        self.envelope = Arc::new(slath_auth::Envelope::new(master, old));
        self
    }

    /// Says on which machine the server runs.
    #[must_use]
    pub fn on_machine(mut self, name: Option<String>) -> Self {
        self.machine = name.map(Into::into);
        self
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn one_name_drops_what_pickers_and_pastes_leave() {
        for s in ["bob", " bob ", "@bob", "bob,", "bob, ", " @bob ,"] {
            assert_eq!(super::one_name(s), "bob", "{s:?}");
        }
        assert_eq!(super::one_name("acme/team,"), "acme/team");
        assert_eq!(super::one_name(","), "");
    }
}
