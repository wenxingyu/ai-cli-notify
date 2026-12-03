use crate::{backend::overlaps, index::Index, Changes, Options, Update};
use notify_parser::{open_regular, LineCursor};
use notify_types::{Event, EventKind, Origin, Task};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::Instant,
};

const MARKER: &[u8] = b"SSE event: ";

#[derive(Default)]
struct Context {
    cwd: Option<PathBuf>,
    session: String,
    turn: Option<String>,
    started: Option<u64>,
    user: String,
}

pub(crate) struct CodexLogs {
    tui: Option<PathBuf>,
    tui_cursor: Option<LineCursor>,
    tui_more: bool,
    cwd: PathBuf,
    context: Context,
    db_index: Option<Index>,
    sqlite: Sqlite,
    tail_bytes: u64,
}

impl CodexLogs {
    pub fn new(options: &Options) -> Self {
        Self {
            tui: options.codex_tui.clone(),
            tui_cursor: None,
            tui_more: false,
            cwd: options.cwd.clone(),
            context: Context::default(),
            db_index: options
                .codex_home
                .clone()
                .map(|path| Index::new(path, database, false)),
            sqlite: Sqlite::new(options.codex_sqlite_max_seen.clamp(1000, 32_768)),
            tail_bytes: options
                .codex_sqlite_tail_bytes
                .clamp(512 * 1024, 32 * 1024 * 1024),
        }
    }
    pub fn discover(&mut self, changes: &Changes, now: u64, starting: bool) {
        if let Some(index) = &mut self.db_index {
            index.changed(changes, now, starting);
        }
    }
    pub fn has_sqlite(&self) -> bool {
        self.db_index.as_ref().and_then(latest_main).is_some()
    }
    pub fn reset_sqlite(&mut self) {
        self.sqlite = Sqlite::new(self.sqlite.max_seen);
    }
    pub fn observe(&mut self, events: &[Event]) {
        for event in events.iter().filter(|event| event.source == "codex") {
            if let EventKind::TaskStarted(task) | EventKind::TaskCompleted(task) = &event.kind {
                if matches!(event.kind, EventKind::TaskStarted(_)) {
                    self.context.started = Some(event.timestamp);
                    self.context.user.clear();
                }
                self.context.session.clone_from(&event.session_id);
                self.context.turn.clone_from(&event.turn_id);
                if event.cwd.is_some() {
                    self.context.cwd.clone_from(&event.cwd);
                }
                if !task.user_text.is_empty() {
                    self.context.user.clone_from(&task.user_text);
                }
            }
        }
    }
    pub fn tui(&mut self, changes: &Changes, now: u64, update: &mut Update) {
        let Some(path) = self.tui.as_deref() else {
            return;
        };
        if !self.tui_more && !changes.reconcile && !changes.paths.iter().any(|p| overlaps(p, path))
        {
            return;
        }
        self.tui_more = false;
        let Ok(mut file) = open_regular(path) else {
            self.tui_cursor = None;
            return;
        };
        let Some(cursor) = &mut self.tui_cursor else {
            self.tui_cursor = LineCursor::attach(&mut file, Some(0)).ok();
            update.diagnostics.push(format!(
                "[watch][codex] following tui log {}",
                path.display()
            ));
            return;
        };
        let mut summaries = Vec::new();
        let Ok(batch) = cursor.read(&mut file, |line, historical| {
            if !historical {
                if let Some(summary) = failure_line(&String::from_utf8_lossy(line)) {
                    summaries.push(summary);
                }
            }
        }) else {
            return;
        };
        update.read_time += batch.read_time;
        if batch.reset {
            self.tui_cursor = LineCursor::attach(&mut file, Some(0)).ok();
            return;
        }
        self.tui_more = batch.more;
        update.more |= batch.more;
        for summary in summaries {
            let user: String = self.context.user.chars().take(240).collect();
            let output = if user.is_empty() {
                summary.clone()
            } else {
                format!("{summary}\n\nPrompt: {user}")
            };
            let mut event = Event::new(
                "codex",
                &self.context.session,
                Origin::Watch,
                EventKind::TaskFailed(Task {
                    title: format!("Codex 失败: {summary}"),
                    output,
                    user_text: user,
                    duration_ms: self.context.started.and_then(|at| now.checked_sub(at)),
                    skip_summary: true,
                    ..Task::default()
                }),
            );
            event.timestamp = now;
            event.cwd = Some(self.context.cwd.clone().unwrap_or_else(|| self.cwd.clone()));
            event.turn_id.clone_from(&self.context.turn);
            update.events.push(event);
        }
    }
    pub fn sqlite(&mut self, now: u64, update: &mut Update) {
        let Some(index) = &mut self.db_index else {
            return;
        };
        let Some(base) = latest_main(index).map(Path::to_owned) else {
            return;
        };
        let wal = base.with_extension("sqlite-wal");
        let new = self.sqlite.base.as_ref() != Some(&base);
        let changed = index.dirty.contains(&base) || index.dirty.contains(&wal);
        index.dirty.clear();
        if !new && !changed {
            return;
        }
        if new {
            update
                .diagnostics
                .push(format!("[watch][codex] following {}", base.display()));
            self.sqlite.base = Some(base.clone());
        }
        let mut retained = VecDeque::new();
        for path in [&base, &wal] {
            let start = Instant::now();
            let Ok(bytes) = tail(path, self.tail_bytes) else {
                continue;
            };
            update.read_time += start.elapsed();
            let start = Instant::now();
            for row in sse_events(&bytes) {
                if retained.len() == self.sqlite.max_seen {
                    retained.pop_front();
                }
                retained.push_back(row);
            }
            update.parse_time += start.elapsed();
        }
        let start = Instant::now();
        for (key, value) in retained {
            if self.sqlite.remember(key) {
                if let Some(event) = self.sqlite.ingest(&value, now, &self.cwd) {
                    update.events.push(event);
                }
            }
        }
        if let Some(response) = self.sqlite.responses.get(&self.sqlite.current) {
            self.context.started = response.started;
            self.context.user.clone_from(&response.user);
        }
        self.sqlite.seeded = true;
        update.normalize_time += start.elapsed();
    }
}

fn database(path: &Path) -> bool {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    name.starts_with("logs") && (name.ends_with(".sqlite") || name.ends_with(".sqlite-wal"))
}

fn latest_main(index: &Index) -> Option<&Path> {
    index.latest_where(|path| {
        path.extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("sqlite"))
    })
}

fn tail(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let mut file = open_regular(path)?;
    let size = file.metadata()?.len();
    file.seek(SeekFrom::Start(size.saturating_sub(max)))?;
    let mut bytes = Vec::new();
    file.take(max).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn sse_events(mut bytes: &[u8]) -> impl Iterator<Item = (String, Value)> + '_ {
    std::iter::from_fn(move || {
        while let Some(at) = bytes.windows(MARKER.len()).position(|part| part == MARKER) {
            bytes = &bytes[at + MARKER.len()..];
            let end = bytes
                .windows(MARKER.len())
                .position(|part| part == MARKER)
                .unwrap_or(bytes.len());
            let part = &bytes[..end];
            bytes = &bytes[end..];
            let Some(brace) = part.iter().position(|byte| *byte == b'{') else {
                continue;
            };
            let part = &part[brace..];
            let parse = |part: &[u8]| {
                serde_json::Deserializer::from_slice(part)
                    .into_iter::<Value>()
                    .next()
                    .and_then(Result::ok)
            };
            let value = parse(part).or_else(|| {
                part.starts_with(br#"{\""#)
                    .then(|| {
                        let unescaped = String::from_utf8_lossy(part).replace(r#"\""#, "\"");
                        parse(unescaped.as_bytes())
                    })
                    .flatten()
            });
            if let Some(value) = value {
                if let Some(key) = sqlite_key(&value) {
                    return Some((key, value));
                }
            }
        }
        None
    })
}

fn sqlite_key(value: &Value) -> Option<String> {
    let kind = value["type"].as_str()?;
    let sequence = &value["sequence_number"];
    let key = match kind {
        "thread_goal_updated" => format!(
            "{}:{}:{}",
            value["thread_id"],
            value["turn_id"],
            goal(value)
        ),
        "response.created" | "response.completed" => value["response"]["id"].as_str()?.to_owned(),
        "response.output_item.done" => format!("{}:{sequence}", value["item"]["id"].as_str()?),
        "response.output_text.done" => format!("{}:{sequence}", value["item_id"].as_str()?),
        _ => return None,
    };
    Some(format!("{kind}:{key}"))
}

fn goal(value: &Value) -> &str {
    value["goal"]["status"]
        .as_str()
        .or_else(|| value["status"].as_str())
        .unwrap_or_default()
}

#[derive(Default)]
struct Response {
    started: Option<u64>,
    user: String,
    output: String,
    final_text: String,
    blocked: bool,
    done: bool,
}

struct Sqlite {
    base: Option<PathBuf>,
    seeded: bool,
    max_seen: usize,
    keys: HashSet<String>,
    order: VecDeque<String>,
    responses: HashMap<String, Response>,
    current: String,
    goal: String,
}

impl Sqlite {
    fn new(max_seen: usize) -> Self {
        Self {
            base: None,
            seeded: false,
            max_seen,
            keys: HashSet::new(),
            order: VecDeque::new(),
            responses: HashMap::new(),
            current: String::new(),
            goal: String::new(),
        }
    }
    fn remember(&mut self, key: String) -> bool {
        if !self.keys.insert(key.clone()) {
            return false;
        }
        self.order.push_back(key);
        if self.order.len() > self.max_seen {
            if let Some(old) = self.order.pop_front() {
                self.keys.remove(&old);
            }
        }
        true
    }
    fn ingest(&mut self, raw: &Value, now: u64, cwd: &Path) -> Option<Event> {
        let kind = raw["type"].as_str()?;
        if kind == "thread_goal_updated" {
            self.goal = goal(raw).to_owned();
            return None;
        }
        let id = raw["response"]["id"]
            .as_str()
            .or_else(|| raw["response_id"].as_str())
            .unwrap_or(&self.current)
            .to_owned();
        if self.responses.len() >= 256 && !self.responses.contains_key(&id) {
            if let Some(oldest) = self
                .responses
                .iter()
                .min_by_key(|(_, response)| (!response.done, response.started))
                .map(|(id, _)| id.clone())
            {
                self.responses.remove(&oldest);
            }
        }
        let response = self.responses.entry(id.clone()).or_default();
        let mut completed_at = now;
        let final_answer = match kind {
            "response.created" => {
                self.current.clone_from(&id);
                response.started = seconds(&raw["response"]["created_at"]).or(Some(now));
                false
            }
            "response.output_item.done" => response.observe_item(&raw["item"]),
            "response.output_text.done" => {
                if let Some(text) = raw["text"].as_str().filter(|text| !text.is_empty()) {
                    response.output = text.to_owned();
                    if response.final_text.is_empty() {
                        response.final_text = text.to_owned();
                    }
                }
                false
            }
            "response.completed" => {
                completed_at = seconds(&raw["response"]["completed_at"]).unwrap_or(now);
                true
            }
            _ => false,
        };
        let blocked = response.blocked || matches!(self.goal.as_str(), "active" | "paused");
        let notify = self.seeded && final_answer && !blocked && !response.done;
        if kind == "response.completed" {
            response.done = true;
            if self.goal != "active" {
                self.goal.clear();
            }
        }
        if !notify {
            return None;
        }
        response.done = true;
        let text = if response.final_text.is_empty() {
            response.output.clone()
        } else {
            response.final_text.clone()
        };
        let mut event = Event::new(
            "codex",
            "codex-sqlite",
            Origin::Watch,
            EventKind::TaskCompleted(Task {
                title: "Codex 完成".into(),
                output: text,
                user_text: response.user.clone(),
                duration_ms: response
                    .started
                    .and_then(|start| completed_at.checked_sub(start)),
                ..Task::default()
            }),
        );
        event.timestamp = completed_at;
        event.cwd = Some(cwd.to_owned());
        event.turn_id = Some(id);
        Some(event)
    }
}

impl Response {
    fn observe_item(&mut self, item: &Value) -> bool {
        let name = item["name"]
            .as_str()
            .or_else(|| item["function_name"].as_str())
            .or_else(|| item["function"]["name"].as_str())
            .unwrap_or_default();
        if matches!(name, "request_user_input" | "request_user_input_async") {
            self.blocked = true;
        }
        let text = content(&item["content"]);
        if text.is_empty() {
            return false;
        }
        match item["role"].as_str() {
            Some("user") => self.user = text,
            Some("assistant") => {
                self.output = text;
                let phase = item["phase"].as_str().unwrap_or_default();
                if phase.is_empty() || phase == "final_answer" {
                    self.final_text.clone_from(&self.output);
                }
                return phase == "final_answer";
            }
            _ => (),
        }
        false
    }
}

fn content(value: &Value) -> String {
    if let Some(text) = value.as_str() {
        return text.trim().to_owned();
    }
    value
        .as_array()
        .map(|parts| {
            parts
                .iter()
                .filter_map(|part| part["text"].as_str().or_else(|| part.as_str()))
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

fn seconds(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse().ok())?
        .checked_mul(1000)
}

fn failure_line(line: &str) -> Option<String> {
    let mut cleaned = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        } else if c != '\0' {
            cleaned.push(c);
        }
    }
    let lower = cleaned.to_ascii_lowercase();
    if lower.contains("stream disconnected") && lower.contains("retrying sampling request") {
        return None;
    }
    let warnings = [
        "codex_core::plugins::startup_sync",
        "startup remote plugin sync failed",
        "remote plugin sync request",
        "codex_tui::chatwidget",
        "failed to load full apps list",
        "failed to refresh apps list",
        "failed to load apps:",
        "failed to load discoverable tool suggestions",
    ];
    if lower.contains("warn") && warnings.iter().any(|marker| lower.contains(marker)) {
        return None;
    }
    for marker in [
        "turn error:",
        "stream disconnected before completion",
        "api error:",
        "error sending request for url",
        "please run /login",
        "authentication failed",
        "request failed",
        "connection failed",
        "network error",
        "timeout waiting for child process to exit",
    ] {
        if let Some(at) = lower.match_indices(marker).find_map(|(at, _)| {
            (at == 0 || !lower.as_bytes()[at - 1].is_ascii_alphanumeric()).then_some(at)
        }) {
            let start = if marker == "turn error:" {
                at + marker.len()
            } else {
                at
            };
            let summary: String = cleaned[start..].trim().chars().take(120).collect();
            if !summary.is_empty() {
                return Some(summary);
            }
        }
    }
    None
}
