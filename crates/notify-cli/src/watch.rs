use crate::{
    args::{flag, WatchArgs},
    runtime::Runtime,
};
use chrono::Local;
use notify_core::Session;
use notify_types::{now_ms, Notification, NotificationKind};
use notify_watch::{Backend, Changes, CodexBackend, Engine, Options};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::Write,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn run(runtime: &Runtime, args: WatchArgs) -> Result<()> {
    let selected: HashSet<_> = args
        .sources
        .split(',')
        .map(|raw| raw.trim().to_ascii_lowercase())
        .collect();
    let enabled = |id: &str| selected.contains("all") || selected.contains(id);
    let read_ms = |key: &str, default: u64| {
        runtime
            .env
            .nonempty(key)
            .and_then(|value| value.parse().ok())
            .unwrap_or(default)
    };
    let mut options = Options::new(runtime.paths.cwd.clone());
    let home = &runtime.paths.home;
    if enabled("claude") {
        options.claude_root = Some(home.join(".claude/projects"));
    }
    if enabled("gemini") {
        options.gemini_root = Some(home.join(".gemini/tmp"));
    }
    if enabled("codex") {
        let codex = runtime
            .env
            .nonempty("CODEX_HOME")
            .map_or_else(|| home.join(".codex"), |path| runtime.paths.cwd.join(path));
        options.codex_tui = Some(runtime.env.nonempty("CODEX_TUI_LOG_PATH").map_or_else(
            || codex.join("log/codex-tui.log"),
            |path| runtime.paths.cwd.join(path),
        ));
        options.codex_home = Some(codex);
    }
    let gemini_quiet = if args.gemini_quiet_ms == 0 {
        3000
    } else {
        args.gemini_quiet_ms
    };
    options.gemini_quiet_ms = gemini_quiet;
    options.claude_quiet_ms = args
        .claude_quiet_ms
        .filter(|ms| *ms != 0)
        .unwrap_or(gemini_quiet);
    options.claude_only_interactive = runtime.settings.source("claude")["onlyInteractive"] != false;
    options.codex_options.token_grace_ms = read_ms("CODEX_TOKEN_GRACE_MS", 1500);
    options.codex_options.final_answer_quiet_ms = read_ms("CODEX_FINAL_ANSWER_QUIET_MS", 800);
    options.codex_options.empty_phase_quiet_ms = read_ms("CODEX_EMPTY_PHASE_QUIET_MS", 15000);
    options.codex_options.strict_final_answer =
        runtime.env.nonempty("CODEX_STRICT_FINAL_ANSWER") != Some("0");
    options.codex_top_n = read_ms("CODEX_FOLLOW_TOP_N", 5).clamp(1, 1024) as usize;
    options.codex_seed_catchup_ms = read_ms("CODEX_SEED_CATCHUP_MS", 30_000);
    options.codex_sqlite_tail_bytes = read_ms("CODEX_SQLITE_TAIL_BYTES", 4 * 1024 * 1024);
    options.codex_sqlite_max_seen = read_ms("CODEX_SQLITE_MAX_SEEN", 4000).min(32_768) as usize;
    options.codex_backend = match runtime
        .env
        .nonempty("CODEX_WATCH_BACKEND")
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("sessions") => CodexBackend::Sessions,
        Some("sqlite") => CodexBackend::Sqlite,
        _ => CodexBackend::Auto,
    };

    let interval = if args.interval_ms == 0 {
        1000
    } else {
        args.interval_ms.max(500)
    };
    let reconcile_every = Duration::from_millis(
        read_ms(
            "AI_CLI_COMPLETE_NOTIFY_WATCH_RECONCILE_MS",
            interval.max(30_000),
        )
        .clamp(1000, 86_400_000),
    );
    let logger = Logger {
        runtime,
        quiet: flag(&args.quiet),
    };
    logger.prune();
    logger.line(&format!(
        "watching sources={} intervalMs={} geminiQuietMs={} claudeQuietMs={} reconcileMs={}",
        args.sources,
        interval,
        gemini_quiet,
        args.claude_quiet_ms
            .map_or_else(|| "default".into(), |n| n.to_string()),
        reconcile_every.as_millis(),
    ));

    let mut engine = Engine::new(options);
    let roots = engine.roots();
    let mut backend = Backend::default();
    let stop = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&stop);
    let wake = backend.waker();
    ctrlc::set_handler(move || {
        signal.store(true, Ordering::Release);
        wake();
    })?;
    std::thread::scope(|threads| {
        let (send, receive) = mpsc::sync_channel(256);
        threads.spawn(|| {
            for note in receive {
                deliver(runtime, &logger, note);
            }
        });
        let mut retry_delay = Duration::from_secs(1);
        let mut retry_at = Instant::now();
        let mut reconcile_at = Instant::now();
        let mut changes = Changes::default();
        while !stop.load(Ordering::Acquire) {
            let clock = Instant::now();
            let periodic = clock >= reconcile_at;
            let refresh_root = changes.structural
                && changes
                    .paths
                    .iter()
                    .any(|path| roots.iter().any(|root| root.path.starts_with(path)));
            let recovery_due = !backend.online() && clock >= retry_at;
            if periodic || changes.reconcile || refresh_root || recovery_due {
                if backend.online() || clock >= retry_at {
                    if let Err(error) =
                        backend.sync(&roots, changes.reconcile || refresh_root || periodic)
                    {
                        logger.line(&format!("[watch] native watcher unavailable: {error}"));
                        retry_at = clock + retry_delay;
                        retry_delay = (retry_delay * 2).min(Duration::from_secs(30));
                    } else {
                        retry_delay = Duration::from_secs(1);
                    }
                }
                changes.reconcile = true;
                if periodic {
                    reconcile_at = clock + reconcile_every;
                }
            }
            let now = now_ms();
            let report = engine.update(changes, now);
            for message in report.diagnostics {
                logger.line(&message);
            }
            for event in report.events {
                // The Source owns the entire lifecycle. The Core applies the explicit
                // normalized evidence, with durable delivery claims shared with Hook.
                if let Some(note) = Session::default().apply(&event) {
                    if note.kind == NotificationKind::Confirm
                        && runtime.settings.value()["ui"]["confirmAlert"]["enabled"] != true
                    {
                        continue;
                    }
                    if send.send(note).is_err() {
                        return;
                    }
                }
            }
            let clock = Instant::now();
            let mut wait = reconcile_at.saturating_duration_since(clock);
            if !backend.online() {
                wait = wait.min(retry_at.saturating_duration_since(clock));
            }
            if let Some(deadline) = engine.deadline() {
                wait = wait.min(Duration::from_millis(deadline.saturating_sub(now_ms())));
            }
            changes = backend.wait(if report.more { Duration::ZERO } else { wait });
        }
    });
    Ok(())
}

fn deliver(runtime: &Runtime, logger: &Logger, note: Notification) {
    let report = runtime.deliver(&note, note.kind != NotificationKind::Complete, false, true);
    match report {
        Ok(report) => {
            let message = if let Some(reason) = report.reason {
                format!("skipped: {reason}")
            } else {
                let mut status = format!(
                    "sent: {}/{}",
                    report.results.iter().filter(|result| result.ok).count(),
                    report.results.len()
                );
                for result in report.results.iter().filter(|result| !result.ok) {
                    if let Some(error) = &result.error {
                        status.push_str(&format!(" {}: {error}", result.channel));
                    }
                }
                status
            };
            logger.line(&format!("[watch][{}] {message}", note.source));
        }
        Err(error) => logger.line(&format!("[watch][{}] delivery error: {error}", note.source)),
    }
}

struct Logger<'a> {
    runtime: &'a Runtime,
    quiet: bool,
}
impl Logger<'_> {
    fn line(&self, line: &str) {
        if !self.quiet {
            eprintln!("{line}");
        }
        let file = self.runtime.paths.active_log();
        let Ok(()) = fs::create_dir_all(self.runtime.paths.watch_logs()) else {
            return;
        };
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(file) {
            let timestamp = Local::now().format("%Y-%m-%d %H:%M:%S");
            let stamped = line
                .lines()
                .filter(|line| !line.is_empty())
                .map(|line| format!("[{timestamp}] {line}\n"))
                .collect::<String>();
            let _ = file.write_all(stamped.as_bytes());
        }
    }
    fn prune(&self) {
        let days = self.runtime.settings.value()["ui"]["watchLogRetentionDays"]
            .as_u64()
            .unwrap_or(7)
            .max(1);
        if let Ok(entries) = fs::read_dir(self.runtime.paths.watch_logs()) {
            for entry in entries.filter_map(std::result::Result::ok) {
                if notify_config::is_watch_log(&entry.file_name().to_string_lossy())
                    && entry.file_type().is_ok_and(|kind| kind.is_file())
                    && entry
                        .metadata()
                        .and_then(|meta| meta.modified())
                        .is_ok_and(|time| {
                            time.elapsed()
                                .is_ok_and(|age| age.as_secs() > days.saturating_mul(86400))
                        })
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }
}
