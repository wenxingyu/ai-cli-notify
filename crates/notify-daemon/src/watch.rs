//! Shared watcher lifecycle for standalone Watch and a daemon profile.
use crate::Profile;
use chrono::Local;
use notify_types::{now_ms, Event};
use notify_watch::{Backend, Changes, CodexBackend, Engine, Options, Root};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, OpenOptions},
    io::Write,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct Spec {
    pub sources: BTreeSet<String>,
    pub interval_ms: u64,
    pub gemini_quiet_ms: u64,
    pub claude_quiet_ms: Option<u64>,
}

impl Default for Spec {
    fn default() -> Self {
        Self {
            sources: BTreeSet::new(),
            interval_ms: 1000,
            gemini_quiet_ms: 3000,
            claude_quiet_ms: None,
        }
    }
}

impl Spec {
    pub fn sources(raw: &str) -> BTreeSet<String> {
        let selected: BTreeSet<_> = raw
            .split(',')
            .map(|id| id.trim().to_ascii_lowercase())
            .collect();
        ["claude", "codex", "gemini"]
            .into_iter()
            .filter(|id| selected.contains("all") || selected.contains(*id))
            .map(str::to_owned)
            .collect()
    }
}

pub struct Driver {
    engine: Engine,
    roots: Vec<Root>,
    backend: Backend,
    retry_delay: Duration,
    retry_at: Instant,
    reconcile_at: Instant,
    reconcile_every: Duration,
    changes: Changes,
    wait: Duration,
}

pub(crate) fn configuration(profile: &Profile, spec: &Spec) -> (Options, Duration) {
    let enabled = |id: &str| spec.sources.contains(id);
    let read_ms = |key: &str, default: u64| {
        profile
            .env
            .nonempty(key)
            .and_then(|value| value.parse().ok())
            .unwrap_or(default)
    };
    let mut options = Options::new(profile.paths.cwd.clone());
    let home = &profile.paths.home;
    if enabled("claude") {
        options.claude_root = Some(home.join(".claude/projects"));
    }
    if enabled("gemini") {
        options.gemini_root = Some(home.join(".gemini/tmp"));
    }
    if enabled("codex") {
        let codex = profile
            .env
            .nonempty("CODEX_HOME")
            .map_or_else(|| home.join(".codex"), |path| profile.paths.cwd.join(path));
        options.codex_tui = Some(profile.env.nonempty("CODEX_TUI_LOG_PATH").map_or_else(
            || codex.join("log/codex-tui.log"),
            |path| profile.paths.cwd.join(path),
        ));
        options.codex_home = Some(codex);
    }
    let gemini_quiet = if spec.gemini_quiet_ms == 0 {
        3000
    } else {
        spec.gemini_quiet_ms
    };
    options.gemini_quiet_ms = gemini_quiet;
    options.claude_quiet_ms = spec
        .claude_quiet_ms
        .filter(|ms| *ms != 0)
        .unwrap_or(gemini_quiet);
    options.claude_only_interactive = profile.settings.source("claude")["onlyInteractive"] != false;
    options.codex_options.token_grace_ms = read_ms("CODEX_TOKEN_GRACE_MS", 1500);
    options.codex_options.final_answer_quiet_ms = read_ms("CODEX_FINAL_ANSWER_QUIET_MS", 800);
    options.codex_options.empty_phase_quiet_ms = read_ms("CODEX_EMPTY_PHASE_QUIET_MS", 15000);
    options.codex_options.strict_final_answer =
        profile.env.nonempty("CODEX_STRICT_FINAL_ANSWER") != Some("0");
    options.codex_top_n = read_ms("CODEX_FOLLOW_TOP_N", 5).clamp(1, 1024) as usize;
    options.codex_seed_catchup_ms = read_ms("CODEX_SEED_CATCHUP_MS", 30_000);
    options.codex_sqlite_tail_bytes = read_ms("CODEX_SQLITE_TAIL_BYTES", 4 * 1024 * 1024);
    options.codex_sqlite_max_seen = read_ms("CODEX_SQLITE_MAX_SEEN", 4000).min(32_768) as usize;
    options.codex_backend = match profile
        .env
        .nonempty("CODEX_WATCH_BACKEND")
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("sessions") => CodexBackend::Sessions,
        Some("sqlite") => CodexBackend::Sqlite,
        _ => CodexBackend::Auto,
    };

    let interval = if spec.interval_ms == 0 {
        1000
    } else {
        spec.interval_ms.max(500)
    };
    let reconcile_every = Duration::from_millis(
        read_ms(
            "AI_CLI_COMPLETE_NOTIFY_WATCH_RECONCILE_MS",
            interval.max(30_000),
        )
        .clamp(1000, 86_400_000),
    );

    (options, reconcile_every)
}

impl Driver {
    pub fn new(profile: &Profile, spec: &Spec) -> Self {
        let (options, interval) = configuration(profile, spec);
        Self::from_config(options, interval)
    }

    pub(crate) fn from_config(options: Options, reconcile_every: Duration) -> Self {
        let engine = Engine::new(options);
        let roots = engine.roots();
        Self {
            engine,
            roots,
            backend: Backend::default(),
            retry_delay: Duration::from_secs(1),
            retry_at: Instant::now(),
            reconcile_at: Instant::now(),
            reconcile_every,
            changes: Changes::default(),
            wait: Duration::ZERO,
        }
    }

    pub fn waker(&self) -> impl Fn() + Send + Sync + 'static {
        self.backend.waker()
    }
    pub fn online(&self) -> bool {
        self.backend.online()
    }
    pub fn roots(&self) -> usize {
        self.roots.len()
    }

    pub fn step(&mut self, max_wait: Duration, mut log: impl FnMut(&str)) -> Vec<Event> {
        self.changes = self.backend.wait(self.wait.min(max_wait));
        let clock = Instant::now();
        let periodic = clock >= self.reconcile_at;
        let refresh_root = self.changes.structural
            && self
                .changes
                .paths
                .iter()
                .any(|path| self.roots.iter().any(|root| root.path.starts_with(path)));
        let recovery_due = !self.backend.online() && clock >= self.retry_at;
        if periodic || self.changes.reconcile || refresh_root || recovery_due {
            if self.backend.online() || clock >= self.retry_at {
                if let Err(error) = self.backend.sync(
                    &self.roots,
                    self.changes.reconcile || refresh_root || periodic,
                ) {
                    log(&format!("[watch] native watcher unavailable: {error}"));
                    self.retry_at = clock + self.retry_delay;
                    self.retry_delay = (self.retry_delay * 2).min(Duration::from_secs(30));
                } else {
                    self.retry_delay = Duration::from_secs(1);
                }
            }
            self.changes.reconcile = true;
            if periodic {
                self.reconcile_at = clock + self.reconcile_every;
            }
        }
        let report = self
            .engine
            .update(std::mem::take(&mut self.changes), now_ms());
        for message in report.diagnostics {
            log(&message);
        }
        let clock = Instant::now();
        let mut wait = self.reconcile_at.saturating_duration_since(clock);
        if !self.backend.online() {
            wait = wait.min(self.retry_at.saturating_duration_since(clock));
        }
        if let Some(deadline) = self.engine.deadline() {
            wait = wait.min(Duration::from_millis(deadline.saturating_sub(now_ms())));
        }
        self.wait = if report.more { Duration::ZERO } else { wait };
        report.events
    }
}

pub struct Logger<'a> {
    pub profile: &'a Profile,
    pub quiet: bool,
}
impl Logger<'_> {
    pub fn line(&self, line: &str) {
        if !self.quiet {
            eprintln!("{line}");
        }
        let file = self.profile.paths.active_log();
        let Ok(()) = fs::create_dir_all(self.profile.paths.watch_logs()) else {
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
    pub fn prune(&self) {
        let days = self.profile.settings.value()["ui"]["watchLogRetentionDays"]
            .as_u64()
            .unwrap_or(7)
            .max(1);
        if let Ok(entries) = fs::read_dir(self.profile.paths.watch_logs()) {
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
