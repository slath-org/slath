// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `slath serve`.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use slath_git::{Runner, RunnerConfig};
use slath_http::{AppState, StateParts, ipc};
use tracing_subscriber::EnvFilter;

use slath_core::config::LogFormat;

use crate::config::Loaded as Config;

pub fn run(config_path: &Path) -> ExitCode {
    let cfg = match crate::config::load(config_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("slath: {e}");
            return ExitCode::from(2);
        }
    };
    init_logging(&cfg);
    for w in &cfg.warnings {
        tracing::warn!(warning = %w, "deprecated configuration");
    }
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("slath: cannot start runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    match rt.block_on(serve(config_path, cfg)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "serve failed");
            eprintln!("slath: {e}");
            ExitCode::FAILURE
        }
    }
}

fn init_logging(cfg: &Config) {
    // Each migration makes PostgreSQL say that its table exists already, which
    // would hide the few lines about an update.
    let filter = EnvFilter::try_from_env("SLATH_LOG").unwrap_or_else(|_| {
        EnvFilter::new(format!("{},sqlx::postgres::notice=warn", cfg.log.level))
    });
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(std::io::stderr().is_terminal())
        .with_writer(std::io::stderr);
    let _ = match cfg.log.format {
        LogFormat::Json => builder.json().try_init(),
        LogFormat::Pretty => builder.try_init(),
    };
}

/// Prepares `<data_dir>` and the managed hooks directory. The hooks are
/// symlinks to this binary; `main` dispatches on their names.
pub(crate) fn prepare_dirs(cfg: &Config) -> Result<PathBuf, String> {
    let data = &cfg.storage.data_dir;
    for dir in [
        data.join("git-home"),
        data.join("repos"),
        data.join("hooks"),
    ] {
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    let exe = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|e| format!("cannot locate the slath binary: {e}"))?;
    let hooks = data.join("hooks");
    for name in ["pre-receive", "proc-receive", "post-receive"] {
        let link = hooks.join(name);
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&exe, &link)
            .map_err(|e| format!("cannot install hook {}: {e}", link.display()))?;
    }
    Ok(hooks)
}

async fn serve(config_path: &Path, cfg: Config) -> Result<(), String> {
    let hooks_dir = prepare_dirs(&cfg)?;
    let socket_gid = crate::config::socket_gid(&cfg)?;
    let mut pc = slath_db::PoolConfig::new(crate::config::database_url(&cfg)?);
    pc.max_connections = cfg.database.max_connections;
    // Startup work (preflight, migrations, checks) may wait longer for a
    // connection than requests, which should fail fast; it gets its own pool.
    let mut boot_pc = slath_db::PoolConfig::new(crate::config::database_url(&cfg)?);
    boot_pc.max_connections = 4;
    boot_pc.acquire_timeout = std::time::Duration::from_secs(30);
    let boot = connect_patiently(&boot_pc).await?;
    crate::upgrade::upgrade_on_start(config_path, &cfg, &boot).await?;
    slath_db::check_schema(&boot)
        .await
        .map_err(|e| e.to_string())?;
    let mut rc = RunnerConfig::new(
        cfg.git.binary.clone(),
        cfg.storage.data_dir.join("git-home"),
    );
    rc.hooks_dir = Some(hooks_dir);
    let cpus = std::thread::available_parallelism().map_or(1, usize::from);
    rc.max_concurrent = cfg.limits.git_max_concurrent(cpus);
    rc.read_timeout = cfg.limits.git_read_timeout.get();
    rc.max_text_bytes = cfg.limits.commit_subject_max_bytes.as_usize();
    let runner = Runner::new(rc).map_err(|e| e.to_string())?;
    let version = runner.check_version().await.map_err(|e| e.to_string())?;
    tracing::info!(%version, "git version ok");

    let (master, old_keys) = crate::config::load_keys(&cfg)?;
    slath_db::secrets::register_key(&boot, master.id())
        .await
        .map_err(|e| format!("recording the master key: {e}"))?;
    boot.close().await;
    let pool = connect_patiently(&pc).await?;
    let cfg = Arc::new(cfg.cfg);
    let services =
        slath_service::Services::new(pool.clone(), Arc::clone(&cfg), &master, runner.clone())
            .with_old_keys(&master, &old_keys)
            .on_machine(machine());
    let metrics: Arc<slath_http::metrics::Metrics> = Arc::default();
    let hooks: Arc<ipc::HookRegistry> = Arc::default();
    let socket = cfg.storage.run_dir.join("slath.sock");
    let ctx = Arc::new(ipc::IpcContext::new(
        Arc::clone(&hooks),
        services.clone(),
        runner.clone(),
        socket.clone(),
        Arc::clone(&metrics),
    ));
    let listener = ipc::bind(&socket, socket_gid).map_err(|e| {
        let hint = match &cfg.storage.socket_group {
            Some(g) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                format!(" (the server's user must be a member of group {g})")
            }
            _ => String::new(),
        };
        format!("cannot bind {}: {e}{hint}", socket.display())
    })?;
    tokio::spawn(ipc::serve(listener, ctx));

    let state = AppState::new(
        StateParts {
            config: cfg,
            services,
            pool: pool.clone(),
            runner,
            hooks,
            ipc_socket: socket,
        },
        metrics,
    )?;
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let workers = {
        let mut wc = slath_db::worker::WorkerPoolConfig::new("default");
        wc.concurrency = state.config.limits.job_workers;
        let pool_task = state
            .services
            .register_jobs(slath_db::worker::WorkerPool::new(pool.clone(), wc));
        let liveness = Arc::clone(&state.liveness);
        tokio::spawn(async move {
            let _alive = slath_http::health::workers_running(&liveness);
            pool_task.run(stop_rx).await;
        })
    };
    {
        // Periodic maintenance: purge repositories whose trash time is up
        // audit events, CI runs, and context records past their retention, and
        // idempotency results past their 24 hours;
        // schedule repository maintenance;
        // delete attachment and avatar files unused for the grace period.
        let svc = state.services.clone();
        let metrics = Arc::clone(&state.metrics);
        let mut stop = stop_tx.subscribe();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(3600));
            loop {
                tokio::select! {
                    _ = tick.tick() => {
                        if let Err(e) = svc.purge_deleted_repos().await {
                            tracing::warn!(error = %e, "purging deleted repositories failed");
                        }
                        if let Err(e) = svc.purge_audit().await {
                            tracing::warn!(error = %e, "purging old audit events failed");
                        }
                        match svc.purge_ci_runs().await {
                            Ok(n) if n > 0 => tracing::info!(runs = n, "removed old CI runs"),
                            Ok(_) => {}
                            Err(e) => tracing::warn!(error = %e, "removing old CI runs failed"),
                        }
                        match svc.purge_ci_artifacts().await {
                            Ok(n) if n > 0 => tracing::info!(artifacts = n, "removed old CI artifacts"),
                            Ok(_) => {}
                            Err(e) => tracing::warn!(error = %e, "removing old CI artifacts failed"),
                        }
                        match svc.purge_ci_caches().await {
                            Ok(n) if n > 0 => tracing::info!(caches = n, "removed unused CI caches"),
                            Ok(_) => {}
                            Err(e) => tracing::warn!(error = %e, "removing unused CI caches failed"),
                        }
                        if let Err(e) = svc.schedule_maintenance().await {
                            tracing::warn!(error = %e, "scheduling repository maintenance failed");
                        }
                        match svc.maintenance_gauges().await {
                            Ok((results, maxima)) => {
                                // The results are a fixed set; one missing
                                // now reads 0.
                                for r in ["ran", "deep", "not_needed", "busy", "failed"] {
                                    let n = results.iter().find(|(x, _)| x == r).map_or(0, |(_, n)| *n);
                                    metrics.set_gauge("slath_repo_maintenance_last", &format!("result=\"{r}\""), n);
                                }
                                for (signal, v) in &maxima {
                                    if matches!(signal.as_str(), "packs" | "loose_objects" | "cruft_bytes" | "refs" | "duration_ms") {
                                        metrics.set_gauge("slath_repo_health", &format!("signal=\"{signal}\""), *v);
                                    }
                                }
                            }
                            Err(e) => tracing::warn!(error = %e, "reading repository health failed"),
                        }
                        if let Err(e) = svc.purge_oidc().await {
                            tracing::warn!(error = %e, "purging expired sign-in states failed");
                        }
                        if let Err(e) = svc.purge_secret_scan().await {
                            tracing::warn!(error = %e, "purging expired push protection allowances failed");
                        }
                        if let Err(e) = svc.purge_idempotency_keys().await {
                            tracing::warn!(error = %e, "purging expired idempotency keys failed");
                        }
                        if let Err(e) = svc.purge_webhook_deliveries().await {
                            tracing::warn!(error = %e, "purging old webhook deliveries failed");
                        }
                        if let Err(e) = svc.sweep_content_reports().await {
                            tracing::warn!(error = %e, "tidying up reported content failed");
                        }
                        match svc.purge_expired_context().await {
                            Ok(n) if n > 0 => tracing::info!(records = n, "deleted expired context records"),
                            Ok(_) => {}
                            Err(e) => tracing::warn!(error = %e, "deleting expired context records failed"),
                        }
                        if let Err(e) = svc.prune_tree_last_changes().await {
                            tracing::warn!(error = %e, "pruning cached last changes failed");
                        }
                        match svc.collect_blobs().await {
                            Ok(c) if c.blobs + c.orphans > 0 => {
                                tracing::info!(blobs = c.blobs, orphans = c.orphans, "deleted unused files");
                            }
                            Ok(_) => {}
                            Err(e) => tracing::warn!(error = %e, "deleting unused files failed"),
                        }
                    }
                    _ = stop.changed() => return,
                }
            }
        });
    }
    if let Some(at) = state.config.backup.schedule {
        // Scheduled backups (daily, UTC) into <data_dir>/backups; the
        // newest `keep` scheduled backups stay.
        let svc = state.services.clone();
        let config_path = config_path.to_path_buf();
        let dir = state.config.storage.data_dir.join("backups");
        let keep = state.config.backup.keep.max(1);
        // Tests shorten the day to a few seconds.
        let test_interval = std::env::var("SLATH_TEST_BACKUP_INTERVAL")
            .ok()
            .and_then(|s| s.parse::<u64>().ok());
        let mut stop = stop_tx.subscribe();
        tokio::spawn(async move {
            loop {
                let wait = test_interval.unwrap_or_else(|| {
                    let now = time::OffsetDateTime::now_utc().unix_timestamp();
                    u64::try_from(at.seconds_until_next(now)).unwrap_or(86_400)
                });
                tokio::select! {
                    () = tokio::time::sleep(std::time::Duration::from_secs(wait)) => {}
                    _ = stop.changed() => return,
                }
                let started = time::OffsetDateTime::now_utc();
                let name = format!(
                    "scheduled-{:04}{:02}{:02}T{:02}{:02}{:02}Z",
                    started.year(),
                    u8::from(started.month()),
                    started.day(),
                    started.hour(),
                    started.minute(),
                    started.second()
                );
                let target = dir.join(&name);
                let result = crate::backup::create_with(&config_path, &target, false, false).await;
                let outcome = slath_service::admin::ScheduledBackup {
                    at: time::OffsetDateTime::now_utc().unix_timestamp(),
                    result: match &result {
                        Ok(_) => Ok(target.display().to_string()),
                        Err(e) => Err(e.clone()),
                    },
                };
                match result {
                    Ok(_) => {
                        tracing::info!(path = %target.display(), "scheduled backup written");
                        crate::upgrade::prune_backups_named(&target, keep, "scheduled-");
                    }
                    Err(e) => {
                        tracing::error!(error = %e, "the scheduled backup failed");
                        // Leave no half-written backup behind.
                        let _ = std::fs::remove_dir_all(&target);
                    }
                }
                if let Err(e) = svc.record_scheduled_backup(&outcome).await {
                    tracing::warn!(error = %e, "recording the scheduled backup failed");
                }
            }
        });
    }
    if state.config.upgrade.check_for_updates {
        // The opt-in update check: at start, then once a day. Off by
        // default; then no request leaves the server.
        let svc = state.services.clone();
        let mut stop = stop_tx.subscribe();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(24 * 3600));
            loop {
                tokio::select! {
                    _ = tick.tick() => {
                        match svc.check_for_updates().await {
                            Ok(Some(c)) if c.available.is_some() => {
                                if let Some(r) = &c.available {
                                    tracing::info!(version = %r.version, "a newer Slath release is available");
                                }
                            }
                            Ok(Some(c)) => {
                                if let Some(e) = &c.error {
                                    tracing::warn!(error = %e, "the update check failed");
                                }
                            }
                            Ok(None) => {}
                            Err(e) => tracing::warn!(error = %e, "the update check failed"),
                        }
                    }
                    _ = stop.changed() => return,
                }
            }
        });
    }
    if let Err(e) = state.services.on_server_start().await {
        // Not fatal: the maintenance poller picks the flag up shortly.
        tracing::warn!(error = %e, "recording the server start failed");
    }
    {
        // Maintenance mode (set by `slath upgrade` in the database).
        let svc = state.services.clone();
        let mut stop = stop_tx.subscribe();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(2));
            loop {
                tokio::select! {
                    _ = tick.tick() => {
                        if let Err(e) = svc.refresh_maintenance().await {
                            tracing::warn!(error = %e, "reading the maintenance flag failed");
                        }
                    }
                    _ = stop.changed() => return,
                }
            }
        });
    }
    {
        // Merge queues: entries whose time is up, and events that got lost.
        let svc = state.services.clone();
        let mut stop = stop_tx.subscribe();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
            loop {
                tokio::select! {
                    _ = tick.tick() => if let Err(e) = svc.sweep_merge_queues().await {
                        tracing::warn!(error = %e, "looking after the merge queues failed");
                    },
                    _ = stop.changed() => return,
                }
            }
        });
    }
    {
        // Work orders: end those past their time, or whose bot is no longer
        // active or lost write access, every minute.
        let svc = state.services.clone();
        let mut stop = stop_tx.subscribe();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
            loop {
                tokio::select! {
                    _ = tick.tick() => match svc.sweep_work_orders().await {
                        Ok(n) if n > 0 => tracing::info!(orders = n, "ended work orders"),
                        Ok(_) => {}
                        Err(e) => tracing::warn!(error = %e, "ending work orders failed"),
                    },
                    _ = stop.changed() => return,
                }
            }
        });
    }
    if state.config.ci.enabled {
        // CI workflows on a schedule. Finding none costs one look into an
        // index, so they start within seconds of their time.
        let svc = state.services.clone();
        let mut stop = stop_tx.subscribe();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(5));
            let mut sweep = tokio::time::interval(std::time::Duration::from_secs(600));
            let mut silent = tokio::time::interval(std::time::Duration::from_secs(5));
            // Runners can't report while the server is away or read-only.
            let mut reachable_since = tokio::time::Instant::now();
            loop {
                tokio::select! {
                    _ = tick.tick() => {
                        if let Err(e) = svc.start_due_schedules().await {
                            tracing::warn!(error = %e, "starting scheduled workflows failed");
                        }
                    }
                    _ = silent.tick() => {
                        if svc.maintenance().is_on() {
                            reachable_since = tokio::time::Instant::now();
                            continue;
                        }
                        if let Err(e) = svc.stop_over_budget().await {
                            tracing::warn!(error = %e, "stopping CI of work orders failed");
                        }
                        if reachable_since.elapsed() > svc.config.ci.task_idle_timeout.get()
                            && let Err(e) = svc.lose_silent_runners().await
                        {
                            tracing::warn!(error = %e, "looking for silent CI runners failed");
                        }
                    }
                    _ = sweep.tick() => match svc.wake_stuck_runs().await {
                        Ok(n) if n > 0 => tracing::warn!(runs = n, "woke CI runs that were stuck"),
                        Ok(_) => {}
                        Err(e) => tracing::warn!(error = %e, "waking stuck CI runs failed"),
                    },
                    _ = stop.changed() => return,
                }
            }
        });
    }
    {
        // Review reminders: every maintenance.review_reminder_interval (an
        // hour), for whatever has waited past one of its repository's ages.
        let svc = state.services.clone();
        let every = state
            .config
            .maintenance
            .review_reminder_interval
            .get()
            .max(std::time::Duration::from_secs(1));
        let mut stop = stop_tx.subscribe();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(every);
            loop {
                tokio::select! {
                    _ = tick.tick() => match svc.sweep_review_reminders().await {
                        Ok(n) if n > 0 => tracing::info!(reminded = n, "sent review reminders"),
                        Ok(_) => {}
                        Err(e) => tracing::warn!(error = %e, "sending review reminders failed"),
                    },
                    _ = stop.changed() => return,
                }
            }
        });
    }
    {
        // Background migrations: registered at startup, then worked through
        // batch by batch; checked again every minute (resume, retry).
        let svc = state.services.clone();
        let stop = stop_tx.subscribe();
        tokio::spawn(async move {
            match svc.register_background_migrations().await {
                Ok(new) if !new.is_empty() => {
                    tracing::info!(migrations = ?new, "background migrations registered");
                }
                Ok(_) => {}
                Err(e) => tracing::warn!(error = %e, "registering background migrations failed"),
            }
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
            let mut changed = stop.clone();
            loop {
                tokio::select! {
                    _ = tick.tick() => {
                        let stop = stop.clone();
                        let stopped = move || *stop.borrow();
                        if let Err(e) = svc.run_background_migrations(&stopped).await {
                            tracing::warn!(error = %e, "background migrations failed");
                        }
                    }
                    _ = changed.changed() => return,
                }
            }
        });
    }
    {
        // The reconciler: at startup for recently pushed repositories, then
        // every maintenance.reconcile_interval for all of them.
        let svc = state.services.clone();
        let metrics = Arc::clone(&state.metrics);
        let interval = state
            .config
            .maintenance
            .reconcile_interval
            .get()
            .max(std::time::Duration::from_secs(1));
        let mut stop = stop_tx.subscribe();
        tokio::spawn(async move {
            let day_ago = time::OffsetDateTime::now_utc() - time::Duration::days(1);
            let mut since = Some(day_ago);
            let mut tick = tokio::time::interval(interval);
            loop {
                tokio::select! {
                    _ = tick.tick() => {
                        match svc.reconcile_recent(since.take()).await {
                            Ok(n) => {
                                for _ in 0..n {
                                    metrics.inc("slath_reconcile_repairs_total", "");
                                }
                            }
                            Err(e) => tracing::warn!(error = %e, "reconciler run failed"),
                        }
                    }
                    _ = stop.changed() => return,
                }
            }
        });
    }
    let metrics_addr = state.config.server.metrics_listen.trim().to_owned();
    if !metrics_addr.is_empty() {
        let l = tokio::net::TcpListener::bind(&metrics_addr)
            .await
            .map_err(|e| format!("cannot listen on {metrics_addr} (metrics): {e}"))?;
        let app = slath_http::metrics::router(Arc::clone(&state.metrics));
        tokio::spawn(async move { axum::serve(l, app).await });
        if state.config.ci.enabled {
            let (services, metrics) = (state.services.clone(), Arc::clone(&state.metrics));
            tokio::spawn(count_ci_jobs(services, metrics, stop_tx.subscribe()));
        }
    }
    let listen = state.config.server.listen;
    let tcp = tokio::net::TcpListener::bind(listen)
        .await
        .map_err(|e| format!("cannot listen on {listen}: {e}"))?;
    let addr = tcp.local_addr().map_err(|e| e.to_string())?;
    // Every page, error pages too, shows the instance logo from here on.
    state.services.instance_logos().await;
    tracing::info!(%addr, "listening");
    if let Some(why) = crate::tzdb::stale(Path::new("/usr/share/zoneinfo")) {
        tracing::warn!("{why}");
    }
    // Machine-readable line for scripts and the test launcher.
    println!("slath: listening on http://{addr}");
    let news = Arc::clone(&state.services.ci_news);
    let waits = Arc::clone(&state.services.agent_waits);
    let stopping = async move {
        shutdown_signal().await;
        // Or the server would wait for runners that wait for a job, and for
        // agents that wait for a change.
        news.close();
        waits.close();
    };
    let app =
        slath_http::router(state).into_make_service_with_connect_info::<std::net::SocketAddr>();
    let result = axum::serve(tcp, app)
        .with_graceful_shutdown(stopping)
        .await
        .map_err(|e| e.to_string());
    let _ = stop_tx.send(true);
    let _ = workers.await;
    result
}

/// The machine's name, to recognize runners on it. Tests have everything on one
/// machine, so they can say that the server is on another.
fn machine() -> Option<String> {
    match std::env::var("SLATH_TEST_MACHINE") {
        Ok(name) if !name.is_empty() => {
            tracing::warn!("SLATH_TEST_MACHINE is set: runners on this machine aren't recognized");
            Some(name)
        }
        _ => slath_runner_protocol::this_machine(),
    }
}

/// Connects to the database, retrying for up to a minute: at startup the
/// database may still be starting (containers) or busy.
async fn connect_patiently(pc: &slath_db::PoolConfig) -> Result<slath_db::PgPool, String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let mut wait = std::time::Duration::from_millis(250);
    loop {
        match slath_db::connect(pc).await {
            Ok(pool) => return Ok(pool),
            Err(e) if std::time::Instant::now() < deadline => {
                tracing::warn!(error = %e, "database not reachable yet; retrying");
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(std::time::Duration::from_secs(5));
            }
            Err(e) => return Err(format!("connecting to the database: {e}")),
        }
    }
}

/// Keeps the metrics about waiting CI jobs up to date.
async fn count_ci_jobs(
    services: slath_service::Services,
    metrics: Arc<slath_http::metrics::Metrics>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(15));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = stop.changed() => return,
        }
        match services.unfinished_jobs().await {
            Ok(jobs) => {
                metrics.set_gauge("slath_ci_jobs", "state=\"queued\"", jobs.queued);
                metrics.set_gauge("slath_ci_jobs", "state=\"running\"", jobs.running);
                metrics.set_gauge("slath_ci_longest_wait_seconds", "", jobs.longest_wait);
            }
            Err(e) => tracing::warn!(error = %e, "counting the waiting CI jobs failed"),
        }
    }
}

async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let Ok(mut term) = signal(SignalKind::terminate()) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = term.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
    tracing::info!("shutting down");
}
