// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Background migrations: the registry, the runner that works through them
//! while the server is up, and operator controls (CLI and admin UI).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use slath_core::authz::Subject;
use slath_core::ids::MergeRequestId;
use slath_db::bgmigrations::{self as bg, BackgroundMigration, Control, Status, Step};

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::mr_changes::placed;
use crate::mr_reviews::{History, counting};

/// Fails with [`ServiceError::Computing`] until the background migration
/// `name` has finished. Features that depend on a backfill call this first
/// and show a "computing" state instead of incomplete data.
#[macro_export]
macro_rules! requires_bgmigration {
    ($svc:expr, $name:expr) => {
        if !$svc.background_migration_done($name).await? {
            return Err($crate::ServiceError::Computing($name));
        }
    };
}

/// Re-applies the per-repository Git config (`slath_git::storage::REPO_CONFIG`)
/// to every repository after it changed. Its name carries the config
/// version, so bumping the version registers a new run. Writing the config
/// is idempotent, which a repeated batch relies on.
pub struct RepoConfigRefresh {
    name: &'static str,
    data_dir: std::path::PathBuf,
    runner: slath_git::Runner,
}

impl RepoConfigRefresh {
    #[must_use]
    pub fn new(data_dir: std::path::PathBuf, runner: slath_git::Runner) -> Self {
        // One name per version; leaked once per process (a handful of bytes).
        let name: &'static str = Box::leak(
            format!("repo_config_v{}", slath_git::storage::REPO_CONFIG_VERSION).into_boxed_str(),
        );
        Self {
            name,
            data_dir,
            runner,
        }
    }
}

impl BackgroundMigration for RepoConfigRefresh {
    fn name(&self) -> &'static str {
        self.name
    }

    fn introduced_in(&self) -> &'static str {
        "0.2.0"
    }

    fn estimate<'a>(&'a self, pool: &'a sqlx::PgPool) -> bg::EstimateFuture<'a> {
        Box::pin(async move {
            sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM repositories"#)
                .fetch_one(pool)
                .await
                .map(Some)
                .map_err(|e| e.to_string())
        })
    }

    fn run_batch<'a>(
        &'a self,
        tx: &'a mut sqlx::PgConnection,
        cursor: Option<&'a serde_json::Value>,
        limit: i64,
    ) -> bg::BatchFuture<'a> {
        Box::pin(async move {
            let after = cursor
                .and_then(serde_json::Value::as_str)
                .and_then(|s| s.parse::<uuid::Uuid>().ok());
            let ids = sqlx::query_scalar!(
                "SELECT id FROM repositories WHERE ($1::uuid IS NULL OR id > $1) ORDER BY id LIMIT $2",
                after,
                limit
            )
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
            for id in &ids {
                let rid = slath_core::ids::RepoId::from_uuid(*id);
                let live = slath_git::storage::repo_path(&self.data_dir, rid);
                let trash = self.data_dir.join("trash").join(format!("{rid}.git"));
                for path in [live, trash] {
                    if path.is_dir() {
                        slath_git::storage::apply_config(&self.runner, &path)
                            .await
                            .map_err(|e| format!("repository {rid}: {e}"))?;
                    }
                }
            }
            let processed = i64::try_from(ids.len()).unwrap_or(i64::MAX);
            Ok(bg::Batch {
                cursor: (processed == limit)
                    .then(|| ids.last().map(|id| serde_json::Value::from(id.to_string())))
                    .flatten(),
                processed,
            })
        })
    }
}

/// Records the folders each revision's whole diff changes for revisions
/// made before revisions recorded them, so project filters see them. A
/// revision Git can't diff anymore gets an empty list and touches no
/// project. Writing the same list again is harmless.
pub struct RevisionDirs {
    data_dir: std::path::PathBuf,
    runner: slath_git::Runner,
}

/// The name project filters wait for.
pub const REVISION_DIRS: &str = "mr_revision_dirs";

impl RevisionDirs {
    #[must_use]
    pub fn new(data_dir: std::path::PathBuf, runner: slath_git::Runner) -> Self {
        Self { data_dir, runner }
    }
}

impl BackgroundMigration for RevisionDirs {
    fn name(&self) -> &'static str {
        REVISION_DIRS
    }

    fn introduced_in(&self) -> &'static str {
        "0.4.0"
    }

    fn estimate<'a>(&'a self, pool: &'a sqlx::PgPool) -> bg::EstimateFuture<'a> {
        Box::pin(async move {
            sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM mr_revisions WHERE dirs IS NULL"#)
                .fetch_one(pool)
                .await
                .map(Some)
                .map_err(|e| e.to_string())
        })
    }

    fn run_batch<'a>(
        &'a self,
        tx: &'a mut sqlx::PgConnection,
        cursor: Option<&'a serde_json::Value>,
        limit: i64,
    ) -> bg::BatchFuture<'a> {
        Box::pin(async move {
            let after = cursor
                .and_then(serde_json::Value::as_str)
                .and_then(|s| s.parse::<uuid::Uuid>().ok());
            let rows = sqlx::query!(
                "SELECT v.id, m.repo_id, v.merge_base_oid, v.head_oid
                   FROM mr_revisions v JOIN merge_requests m ON m.id = v.mr_id
                  WHERE v.dirs IS NULL AND ($1::uuid IS NULL OR v.id > $1)
                  ORDER BY v.id LIMIT $2",
                after,
                limit
            )
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
            for r in &rows {
                let dir = slath_git::storage::repo_path(
                    &self.data_dir,
                    slath_core::ids::RepoId::from_uuid(r.repo_id),
                );
                let base = r
                    .merge_base_oid
                    .as_deref()
                    .and_then(|o| slath_git::ObjectId::parse(o.as_bytes()).ok());
                let dirs = match slath_git::ObjectId::parse(r.head_oid.as_bytes()) {
                    Ok(head) => {
                        slath_git::browse::changed_paths(&self.runner, &dir, base.as_ref(), &head)
                            .await
                            .map(|paths| {
                                let paths: Vec<String> = paths
                                    .iter()
                                    .map(|p| String::from_utf8_lossy(p).into_owned())
                                    .collect();
                                slath_core::projects::dirs(paths.iter().map(String::as_str))
                            })
                            .unwrap_or_default()
                    }
                    Err(_) => Vec::new(),
                };
                sqlx::query!(
                    "UPDATE mr_revisions SET dirs = $2 WHERE id = $1",
                    r.id,
                    &dirs
                )
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
            }
            let processed = i64::try_from(rows.len()).unwrap_or(i64::MAX);
            Ok(bg::Batch {
                cursor: (processed == limit)
                    .then(|| {
                        rows.last()
                            .map(|r| serde_json::Value::from(r.id.to_string()))
                    })
                    .flatten(),
                processed,
            })
        })
    }
}

/// Looks again at the versions recorded before 0.4.1, which compared patch
/// IDs alone and so took a change of whitespace, or the same lines in
/// another place, for a rebase. Open merge requests come first; an
/// approval that carried over such a version is stale, and the timeline
/// says so. Only versions nobody looked at are touched, so repeating a
/// batch adds nothing.
pub struct OnlyRebased {
    data_dir: std::path::PathBuf,
    runner: slath_git::Runner,
}

impl OnlyRebased {
    #[must_use]
    pub fn new(data_dir: std::path::PathBuf, runner: slath_git::Runner) -> Self {
        Self { data_dir, runner }
    }

    async fn look(&self, tx: &mut sqlx::PgConnection, mr: MergeRequestId) -> Result<()> {
        let Some(m) = slath_db::merge_requests::get_by_id(&mut *tx, mr).await? else {
            return Ok(());
        };
        let mut versions = slath_db::mr_changes::versions(&mut *tx, mr).await?;
        // The version each one follows: the change's in the revision with
        // changes before.
        let mut seqs: Vec<i32> = versions.iter().map(|v| v.revision_seq).collect();
        seqs.dedup();
        let follows = |v: &slath_db::mr_changes::Version| {
            let before = seqs.iter().copied().filter(|s| *s < v.revision_seq).max()?;
            versions.iter().find(|o| {
                o.revision_seq == before && v.change_id.is_some() && o.change_id == v.change_id
            })
        };
        let (at, pairs): (Vec<uuid::Uuid>, Vec<_>) = versions
            .iter()
            .filter_map(|v| Some((v.id, (placed(follows(v)?)?, placed(v)?))))
            .unzip();
        // The old rule, to see which approvals it kept.
        let same_patch: HashSet<uuid::Uuid> = versions
            .iter()
            .filter(|v| {
                v.patch_id.is_some() && follows(v).is_some_and(|o| o.patch_id == v.patch_id)
            })
            .map(|v| v.id)
            .collect();
        let dir = slath_git::storage::repo_path(&self.data_dir, m.repo_id);
        let only: HashSet<uuid::Uuid> = match slath_git::changes::only_rebased(
            &self.runner,
            &dir,
            &pairs,
        )
        .await
        {
            Ok(same) => at
                .into_iter()
                .zip(same)
                .filter_map(|(id, same)| same.then_some(id))
                .collect(),
            Err(e) => {
                tracing::warn!(error = %e, mr = %mr, "comparing versions of changes failed; they count as changed");
                HashSet::new()
            }
        };
        let (mut ids, mut values) = (Vec::new(), Vec::new());
        for v in versions.iter_mut().filter(|v| v.only_rebased.is_none()) {
            let same = only.contains(&v.id);
            v.only_rebased = Some(same);
            ids.push(v.id);
            values.push(same);
        }
        slath_db::mr_changes::set_only_rebased(&mut *tx, &ids, &values).await?;

        let same = slath_db::mr_reviews::same_patches(&mut *tx, mr).await?;
        let rules = slath_db::protections::list(&mut *tx, m.repo_id).await?;
        let eff = crate::protections::effective(&rules, m.target_branch.as_bytes());
        let old = History::new(
            m.revisions,
            &versions,
            |v| same_patch.contains(&v.id),
            &same,
            &eff,
        );
        let new = History::new(
            m.revisions,
            &versions,
            |v| v.only_rebased == Some(true),
            &same,
            &eff,
        );
        for (seq, _) in same.iter().filter(|(_, s)| *s == Some(true)) {
            if new.same_patches.get(seq) != Some(&true) {
                slath_db::mr_reviews::set_same_patches(&mut *tx, mr, *seq, false).await?;
            }
        }
        if m.state != "open" {
            return Ok(());
        }
        let reviews = slath_db::mr_reviews::list(&mut *tx, mr).await?;
        // Per revision: whether approvals of the whole went stale, and the
        // changes whose approvals did.
        let mut stale: BTreeMap<i32, (bool, BTreeSet<String>)> = BTreeMap::new();
        for (was, now) in counting(&reviews, &old)
            .iter()
            .zip(counting(&reviews, &new))
        {
            let r = &now.review;
            if r.verdict != "approve" || !was.counts || now.counts {
                continue;
            }
            let Some(seq) = new.changed_in(r.revision_seq, r.change_id) else {
                continue;
            };
            let e = stale.entry(seq).or_default();
            match &r.change {
                Some(c) => {
                    e.1.insert(c.chars().take(8).collect());
                }
                None => e.0 = true,
            }
            slath_db::mr_ledger::append(
                &mut *tx,
                mr,
                &slath_db::mr_ledger::NewEntry {
                    revision_seq: Some(seq),
                    kind: "approval_stale",
                    change_id: r.change.as_deref(),
                    reason: Some("patch-changed"),
                    detail: serde_json::json!({
                        "reviewer": r.reviewer,
                        "approved_revision": r.revision_seq,
                    }),
                    ..Default::default()
                },
            )
            .await?;
        }
        for (seq, (whole, changes)) in stale {
            let mut events = Vec::new();
            if whole {
                events.push(serde_json::json!({"revision": seq, "recheck": true}));
            }
            if !changes.is_empty() {
                events.push(
                    serde_json::json!({"revision": seq, "changes": changes, "recheck": true}),
                );
            }
            for data in events {
                slath_db::issues::insert_event(
                    &mut *tx,
                    m.repo_id,
                    "merge_request",
                    *mr.as_uuid(),
                    None,
                    "approvals_stale",
                    &data,
                )
                .await?;
            }
        }
        Ok(())
    }
}

impl BackgroundMigration for OnlyRebased {
    fn name(&self) -> &'static str {
        "mr_only_rebased"
    }

    fn introduced_in(&self) -> &'static str {
        "0.4.1"
    }

    fn estimate<'a>(&'a self, pool: &'a sqlx::PgPool) -> bg::EstimateFuture<'a> {
        Box::pin(async move {
            sqlx::query_scalar!(
                r#"SELECT count(DISTINCT r.mr_id) AS "n!"
                     FROM mr_change_versions v JOIN mr_revisions r ON r.id = v.revision_id
                    WHERE v.only_rebased IS NULL"#
            )
            .fetch_one(pool)
            .await
            .map(Some)
            .map_err(|e| e.to_string())
        })
    }

    // The cursor is the last merge request of the open ones, then null and
    // the last of all that are left, whatever their state is by then.
    fn run_batch<'a>(
        &'a self,
        tx: &'a mut sqlx::PgConnection,
        cursor: Option<&'a serde_json::Value>,
        limit: i64,
    ) -> bg::BatchFuture<'a> {
        Box::pin(async move {
            let open_only = cursor.is_none_or(|c| c["open"] == true);
            let after = cursor
                .and_then(|c| c["after"].as_str())
                .and_then(|s| s.parse::<uuid::Uuid>().ok());
            let ids = sqlx::query_scalar!(
                "SELECT m.id FROM merge_requests m
                  WHERE (NOT $1 OR m.state = 'open') AND ($2::uuid IS NULL OR m.id > $2)
                    AND EXISTS (SELECT 1 FROM mr_change_versions v
                                  JOIN mr_revisions r ON r.id = v.revision_id
                                 WHERE r.mr_id = m.id AND v.only_rebased IS NULL)
                  ORDER BY m.id LIMIT $3",
                open_only,
                after,
                limit
            )
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
            for id in &ids {
                self.look(&mut *tx, MergeRequestId::from_uuid(*id))
                    .await
                    .map_err(|e| format!("merge request {id}: {e}"))?;
            }
            let processed = i64::try_from(ids.len()).unwrap_or(i64::MAX);
            let cursor = match (processed == limit, open_only) {
                (true, _) => {
                    let last = ids.last().map(ToString::to_string);
                    Some(serde_json::json!({"open": open_only, "after": last}))
                }
                (false, true) => Some(serde_json::json!({"open": false, "after": null})),
                (false, false) => None,
            };
            Ok(bg::Batch { cursor, processed })
        })
    }
}

fn admin_or_system(svc: &Services, subject: &Subject) -> Result<()> {
    match subject {
        Subject::System => Ok(()),
        _ => svc.require_site_admin(subject),
    }
}

impl Services {
    /// Adds a migration to the registry (tests, and migrations defined
    /// outside this crate).
    #[must_use]
    pub fn with_background_migration(mut self, m: Arc<dyn BackgroundMigration>) -> Self {
        let mut all = self.background_registry.as_ref().clone();
        all.push(m);
        self.background_registry = Arc::new(all);
        self
    }

    /// Every background migration of this release, oldest first.
    #[must_use]
    pub fn background_migrations(&self) -> Vec<Arc<dyn BackgroundMigration>> {
        self.background_registry.as_ref().clone()
    }

    /// Records every known migration as pending (idempotent). Run by
    /// `migrate`, `upgrade`, and `serve` at startup. Returns the names of
    /// newly registered ones.
    pub async fn register_background_migrations(&self) -> Result<Vec<&'static str>> {
        let mut new = Vec::new();
        for m in self.background_migrations() {
            if bg::register(&self.pool, m.as_ref()).await? {
                new.push(m.name());
            }
        }
        Ok(new)
    }

    /// True once `name` has finished.
    pub async fn background_migration_done(&self, name: &str) -> Result<bool> {
        Ok(bg::is_done(&self.pool, name).await?)
    }

    /// Works through pending migrations one batch at a time until none is
    /// left or `stop` is set. Several servers may run this at once; a
    /// row lock lets only one of them run a given batch.
    pub async fn run_background_migrations(
        &self,
        stop: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<()> {
        let limits = &self.config.limits;
        for m in self.background_migrations() {
            match bg::run_to_end(
                &self.pool,
                m.as_ref(),
                i64::from(limits.background_migration_batch),
                limits.background_migration_interval.get(),
                stop,
            )
            .await?
            {
                Step::Failed(e) => {
                    tracing::error!(migration = m.name(), error = %e, "background migration failed");
                }
                Step::Progress { done: true, .. } => {
                    tracing::info!(migration = m.name(), "background migration finished");
                }
                _ => {}
            }
            if stop() {
                break;
            }
        }
        Ok(())
    }

    /// Status of every migration (site administrators and the system).
    pub async fn background_migration_status(&self, subject: &Subject) -> Result<Vec<Status>> {
        admin_or_system(self, subject)?;
        Ok(bg::list(&self.pool).await?)
    }

    /// The most recent upgrades (site administrators).
    pub async fn upgrade_history(
        &self,
        subject: &Subject,
    ) -> Result<Vec<slath_db::bgmigrations::UpgradeRecord>> {
        admin_or_system(self, subject)?;
        Ok(bg::upgrade_history(&self.pool, 50).await?)
    }

    /// Pauses, resumes, or retries a migration; audited.
    pub async fn control_background_migration(
        &self,
        subject: &Subject,
        name: &str,
        c: Control,
    ) -> Result<()> {
        admin_or_system(self, subject)?;
        if !bg::control(&self.pool, name, c).await? {
            return Err(match bg::get(&self.pool, name).await? {
                None => ServiceError::NotFound,
                Some(s) => ServiceError::conflict(format!(
                    "{name} is {}; that isn't possible now",
                    s.state.as_str()
                )),
            });
        }
        let action = match c {
            Control::Pause => "background_migration.pause",
            Control::Resume => "background_migration.resume",
            Control::Retry => "background_migration.retry",
        };
        self.audit(
            subject,
            action,
            crate::audit::Target::new("background_migration", None),
            serde_json::json!({"name": name}),
        )
        .await;
        Ok(())
    }
}
