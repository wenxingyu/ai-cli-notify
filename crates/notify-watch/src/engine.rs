use crate::{codex_logs::CodexLogs, core_event, index::Index, Changes, Root};
use notify_parser::{open_regular, FileId, LineCursor};
use notify_sources::{CodexWatchOptions, SourceId, WatchSessions};
use notify_types::Event;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const SEED_BYTES: u64 = 256 * 1024;
const SNAPSHOT_LIMIT: u64 = 32 * 1024 * 1024;
const MAX_SESSIONS: usize = 1024;
const SESSION_TTL_MS: u64 = 10 * 60 * 1000;
const FILE_BATCHES: usize = 64;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CodexBackend {
    #[default]
    Auto,
    Sessions,
    Sqlite,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Options {
    pub claude_root: Option<PathBuf>,
    pub codex_home: Option<PathBuf>,
    pub codex_tui: Option<PathBuf>,
    pub gemini_root: Option<PathBuf>,
    pub cwd: PathBuf,
    pub claude_quiet_ms: u64,
    pub gemini_quiet_ms: u64,
    pub claude_only_interactive: bool,
    pub codex_options: CodexWatchOptions,
    pub codex_backend: CodexBackend,
    pub codex_top_n: usize,
    pub codex_seed_catchup_ms: u64,
    pub codex_sqlite_tail_bytes: u64,
    pub codex_sqlite_max_seen: usize,
}

impl Options {
    pub fn new(cwd: PathBuf) -> Self {
        Self {
            claude_root: None,
            codex_home: None,
            codex_tui: None,
            gemini_root: None,
            cwd,
            claude_quiet_ms: 60_000,
            gemini_quiet_ms: 3000,
            claude_only_interactive: true,
            codex_options: CodexWatchOptions::default(),
            codex_backend: CodexBackend::Auto,
            codex_top_n: 5,
            codex_seed_catchup_ms: 30_000,
            codex_sqlite_tail_bytes: 4 * 1024 * 1024,
            codex_sqlite_max_seen: 4000,
        }
    }
}

#[derive(Default)]
pub struct Update {
    pub events: Vec<Event>,
    pub diagnostics: Vec<String>,
    pub read_time: Duration,
    pub parse_time: Duration,
    pub normalize_time: Duration,
    pub more: bool,
}

pub struct Engine {
    options: Options,
    sessions: WatchSessions,
    claude: Option<Followers>,
    codex: Option<Followers>,
    gemini: Option<Index>,
    gemini_current: Option<(PathBuf, Option<String>)>,
    codex_logs: CodexLogs,
    backend: Option<CodexBackend>,
    started: bool,
}

impl Engine {
    pub fn new(options: Options) -> Self {
        let claude = options
            .claude_root
            .clone()
            .map(|root| Followers::new(root, SourceId::Claude));
        let codex = options
            .codex_home
            .as_ref()
            .map(|root| Followers::new(root.join("sessions"), SourceId::Codex));
        let gemini = options
            .gemini_root
            .clone()
            .map(|root| Index::new(root, gemini_file, true));
        let mut sessions = WatchSessions::default();
        sessions.claude_quiet_ms = options.claude_quiet_ms.max(500);
        sessions.gemini_quiet_ms = options.gemini_quiet_ms.max(500);
        sessions.claude_only_interactive = options.claude_only_interactive;
        sessions.codex_options = options.codex_options;
        let codex_logs = CodexLogs::new(&options);
        Self {
            options,
            sessions,
            claude,
            codex,
            gemini,
            gemini_current: None,
            codex_logs,
            backend: None,
            started: false,
        }
    }

    pub fn roots(&self) -> Vec<Root> {
        let mut roots = Vec::new();
        for root in self
            .options
            .claude_root
            .iter()
            .chain(&self.options.gemini_root)
        {
            roots.push(Root {
                path: root.clone(),
                recursive: true,
            });
        }
        if let Some(home) = &self.options.codex_home {
            roots.push(Root {
                path: home.clone(),
                recursive: false,
            });
            roots.push(Root {
                path: home.join("sessions"),
                recursive: true,
            });
        }
        if let Some(root) = self.options.codex_tui.as_deref().and_then(Path::parent) {
            roots.push(Root {
                path: root.to_owned(),
                recursive: false,
            });
        }
        roots
    }

    pub fn deadline(&self) -> Option<u64> {
        self.sessions.deadline()
    }

    pub fn update(&mut self, mut changes: Changes, now: u64) -> Update {
        let mut update = Update::default();
        let starting = !self.started;
        changes.reconcile |= starting;
        if let Some(claude) = &mut self.claude {
            let refresh = claude.index.changed(&changes, now, starting);
            claude.follow(&mut self.sessions, 1, 0, now, refresh, &mut update);
        }
        if let Some(codex) = &mut self.codex {
            let refresh = codex.index.changed(&changes, now, starting);
            self.codex_logs.discover(&changes, now, starting);
            let backend = match self.options.codex_backend {
                CodexBackend::Auto
                    if codex.index.latest().is_none() && self.codex_logs.has_sqlite() =>
                {
                    CodexBackend::Sqlite
                }
                CodexBackend::Auto => CodexBackend::Sessions,
                forced => forced,
            };
            if self.backend != Some(backend) {
                let name = if backend == CodexBackend::Sqlite {
                    "sqlite"
                } else {
                    "sessions"
                };
                update
                    .diagnostics
                    .push(format!("[watch][codex] backend={name}"));
                if let Some(previous) = self.backend {
                    if previous == CodexBackend::Sessions {
                        codex.clear(&mut self.sessions);
                    } else {
                        self.codex_logs.reset_sqlite();
                    }
                }
                self.backend = Some(backend);
            }
            if backend == CodexBackend::Sessions {
                codex.follow(
                    &mut self.sessions,
                    self.options.codex_top_n.clamp(1, MAX_SESSIONS),
                    self.options.codex_seed_catchup_ms,
                    now,
                    refresh,
                    &mut update,
                );
                self.codex_logs.observe(&update.events);
            } else {
                self.codex_logs.sqlite(now, &mut update);
            }
            self.codex_logs.tui(&changes, now, &mut update);
        }
        if let Some(index) = &mut self.gemini {
            index.changed(&changes, now, starting);
            gemini(
                index,
                &mut self.gemini_current,
                &mut self.sessions,
                now,
                &mut update,
            );
        }
        let start = Instant::now();
        update
            .events
            .extend(self.sessions.flush(now).into_iter().map(core_event));
        update.normalize_time += start.elapsed();
        self.started = true;
        update
    }
}

struct Followers {
    source: SourceId,
    index: Index,
    files: HashMap<PathBuf, SessionFile>,
    selected: HashSet<PathBuf>,
    finishing_seeds: HashSet<PathBuf>,
}

struct SessionFile {
    cursor: LineCursor,
    session: String,
    saw_meta: bool,
    touched: u64,
}

impl Followers {
    fn new(root: PathBuf, source: SourceId) -> Self {
        Self {
            source,
            index: Index::new(root, jsonl, true),
            files: HashMap::new(),
            selected: HashSet::new(),
            finishing_seeds: HashSet::new(),
        }
    }

    fn clear(&mut self, sessions: &mut WatchSessions) {
        for (_, file) in self.files.drain() {
            sessions.detach(self.source, &file.session);
        }
        self.selected.clear();
        self.finishing_seeds.clear();
    }

    fn follow(
        &mut self,
        sessions: &mut WatchSessions,
        top_n: usize,
        catch_up: u64,
        now: u64,
        refresh: bool,
        result: &mut Update,
    ) {
        if !refresh && self.index.dirty.is_empty() {
            return;
        }
        let codex = self.source == SourceId::Codex;
        let candidates = if codex {
            self.index.candidates(top_n, now, MAX_SESSIONS)
        } else {
            self.index
                .latest()
                .map(Path::to_owned)
                .into_iter()
                .collect()
        };
        let selected: HashSet<_> = candidates.iter().cloned().collect();
        let mut jobs: Vec<_> = candidates
            .iter()
            .filter(|p| self.index.dirty.contains(*p) || !self.selected.contains(*p))
            .cloned()
            .collect();
        // Put chunked files behind fresh jobs so one large append cannot starve other sessions.
        jobs.sort_by_key(|path| self.finishing_seeds.contains(path));
        self.index.dirty.retain(|path| selected.contains(path));
        for path in &jobs[FILE_BATCHES.min(jobs.len())..] {
            self.index.dirty.insert(path.clone());
        }
        for path in jobs.into_iter().take(FILE_BATCHES) {
            self.index.dirty.remove(&path);
            self.finishing_seeds.remove(&path);
            if let Err(error) = self.read(&path, sessions, catch_up, now, result) {
                if error.kind() != io::ErrorKind::NotFound {
                    result
                        .diagnostics
                        .push(format!("[watch][{}] read failed: {error}", self.source));
                }
            }
        }
        self.selected = selected;
        self.prune(sessions, now);
        result.more |= !self.index.dirty.is_empty();
    }

    fn read(
        &mut self,
        path: &Path,
        sessions: &mut WatchSessions,
        catch_up: u64,
        now: u64,
        result: &mut Update,
    ) -> io::Result<()> {
        let mut file = open_regular(path)?;
        if !self.files.contains_key(path) {
            let id = FileId::read(&file)?;
            if let Some(previous) = self.files.iter().find_map(|(old, state)| {
                (id == state.cursor.identity() && !self.index.contains(old)).then(|| old.clone())
            }) {
                if let Some(state) = self.files.remove(&previous) {
                    self.files.insert(path.to_owned(), state);
                }
            } else {
                let cursor =
                    LineCursor::attach_history(&mut file, SEED_BYTES, self.index.seed_end(path))?;
                self.files.insert(
                    path.to_owned(),
                    SessionFile {
                        cursor,
                        session: path.to_string_lossy().into_owned(),
                        saw_meta: false,
                        touched: now,
                    },
                );
                result.diagnostics.push(format!(
                    "[watch][{}] following {}",
                    self.source,
                    path.display()
                ));
            }
        }
        let state = self.files.get_mut(path).expect("installed follower");
        let batch = state.cursor.jsonl(&mut file)?;
        result.read_time += batch.read_time;
        result.parse_time += batch.parse_time;
        if batch.invalid != 0 {
            result.diagnostics.push(format!(
                "[watch][{}] ignored {} invalid or oversized log lines",
                self.source, batch.invalid
            ));
        }
        state.touched = now;
        if batch.reset {
            sessions.detach(self.source, &state.session);
            state.session = path.to_string_lossy().into_owned();
            state.saw_meta = false;
        }
        let start = Instant::now();
        let codex = self.source == SourceId::Codex;
        if !codex && !state.saw_meta {
            if let Ok(file) = open_regular(path) {
                for line in BufReader::new(file.take(64 * 1024))
                    .split(b'\n')
                    .map_while(Result::ok)
                {
                    if let Ok(row) = serde_json::from_slice(&line) {
                        sessions.claude_note_origin(&state.session, &row);
                    }
                }
            }
            state.saw_meta = true;
        }
        if codex && !state.saw_meta {
            if let Some(meta) = head_meta(path) {
                state.metadata(&meta, sessions, &self.index);
                sessions.codex_record(&state.session, &meta, now, true);
            }
        }
        for record in batch.records {
            if codex {
                state.metadata(&record.value, sessions, &self.index);
                let historical = record.historical
                    && (catch_up == 0
                        || timestamp(&record.value["timestamp"])
                            .is_none_or(|at| now.saturating_sub(at) > catch_up));
                result.events.extend(
                    sessions
                        .codex_record(&state.session, &record.value, now, historical)
                        .into_iter()
                        .map(core_event),
                );
            } else {
                sessions.claude_record(&state.session, &record.value, now, record.historical);
            }
        }
        result.normalize_time += start.elapsed();
        if batch.more {
            self.index.dirty.insert(path.to_owned());
            self.finishing_seeds.insert(path.to_owned());
        }
        Ok(())
    }

    fn prune(&mut self, sessions: &mut WatchSessions, now: u64) {
        let mut inactive: Vec<_> = self
            .files
            .iter()
            .filter(|(path, _)| !self.selected.contains(*path))
            .map(|(path, state)| (path.clone(), state.touched))
            .collect();
        inactive.sort_unstable_by_key(|(_, last)| *last);
        for (path, last) in inactive {
            if self.source == SourceId::Claude
                || self.files.len() > MAX_SESSIONS
                || now.saturating_sub(last) >= SESSION_TTL_MS
            {
                if let Some(state) = self.files.remove(&path) {
                    sessions.detach(self.source, &state.session);
                }
                self.finishing_seeds.remove(&path);
            }
        }
    }
}

impl SessionFile {
    fn metadata(&mut self, row: &Value, sessions: &mut WatchSessions, index: &Index) {
        if self.saw_meta || row["type"] != "session_meta" {
            return;
        }
        self.saw_meta = true;
        let payload = &row["payload"];
        if let Some(id) = payload["id"]
            .as_str()
            .filter(|id| !id.is_empty() && *id != self.session)
        {
            sessions.detach(SourceId::Codex, &self.session);
            self.session = id.to_owned();
        }
        if let Some(parent) = payload["forked_from_id"]
            .as_str()
            .or_else(|| payload["forkedFromId"].as_str())
        {
            if let Some(path) = index.paths().find(|p| {
                p.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.contains(parent))
            }) {
                sessions.codex_parent_history(parent, parent_turns(path));
            }
        }
    }
}

fn head_meta(path: &Path) -> Option<Value> {
    let file = open_regular(path).ok()?;
    BufReader::new(file.take(512 * 1024))
        .split(b'\n')
        .map_while(Result::ok)
        .filter_map(|line| {
            serde_json::from_slice::<Value>(line.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&line))
                .ok()
        })
        .find(|record| record["type"] == "session_meta")
}

fn parent_turns(path: &Path) -> HashSet<String> {
    let mut result = HashSet::new();
    let Ok(mut file) = open_regular(path) else {
        return result;
    };
    let Ok(mut cursor) = LineCursor::attach(&mut file, Some(SNAPSHOT_LIMIT)) else {
        return result;
    };
    for _ in 0..16 {
        let Ok(batch) = cursor.jsonl(&mut file) else {
            break;
        };
        for record in batch.records {
            let value = &record.value;
            if let Some(turn) = value["turn_id"]
                .as_str()
                .or_else(|| value["payload"]["turn_id"].as_str())
                .or_else(|| value["payload"]["turnId"].as_str())
            {
                result.insert(turn.to_owned());
            }
            if result.len() >= 8192 {
                return result;
            }
        }
        if !batch.more {
            break;
        }
    }
    result
}

fn gemini(
    index: &mut Index,
    current: &mut Option<(PathBuf, Option<String>)>,
    sessions: &mut WatchSessions,
    now: u64,
    update: &mut Update,
) {
    let latest = index.latest().map(Path::to_owned);
    let Some(path) = latest else {
        if let Some((old, _)) = current.take() {
            sessions.detach(SourceId::Gemini, &old.to_string_lossy());
        }
        return;
    };
    let dirty = index.dirty.remove(&path);
    index.dirty.clear();
    if !dirty && current.as_ref().is_some_and(|(old, _)| old == &path) {
        return;
    }
    let read_start = Instant::now();
    let Ok(file) = open_regular(&path) else {
        return;
    };
    let Ok(bytes) = bounded_read(file, SNAPSHOT_LIMIT) else {
        return;
    };
    update.read_time += read_start.elapsed();
    let start = Instant::now();
    let Ok(snapshot) =
        serde_json::from_slice::<Value>(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes))
    else {
        return;
    };
    update.parse_time += start.elapsed();
    let session = snapshot["sessionId"]
        .as_str()
        .or_else(|| snapshot["session_id"].as_str())
        .map(str::to_owned);
    // Gemini can replace a snapshot atomically on every update. The filename and
    // logical session identify the snapshot stream, even when the inode changes.
    if current.as_ref() != Some(&(path.clone(), session.clone())) {
        if let Some((old, _)) = current.replace((path.clone(), session)) {
            sessions.detach(SourceId::Gemini, &old.to_string_lossy());
        }
        update
            .diagnostics
            .push(format!("[watch][gemini] following {}", path.display()));
    }
    sessions.gemini_snapshot(&path, &snapshot, now);
}

fn bounded_read(file: File, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "snapshot exceeds size limit",
        ));
    }
    Ok(bytes)
}

fn jsonl(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
}

fn gemini_file(path: &Path) -> bool {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    name.starts_with("session-")
        && name.ends_with(".json")
        && path
            .components()
            .any(|part| part.as_os_str().eq_ignore_ascii_case("chats"))
}

pub(crate) fn timestamp(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| {
        u64::try_from(
            chrono::DateTime::parse_from_rfc3339(value.as_str()?)
                .ok()?
                .timestamp_millis(),
        )
        .ok()
    })
}
