use crate::adapters::{claude, codex, gemini};
use crate::{Event, SourceId};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

/// Stateful log normalization. The Watch engine owns file discovery, cursor and retention.
pub struct WatchSessions {
    claude: HashMap<String, claude::Turn>,
    codex: HashMap<String, codex::Session>,
    parent_turns: HashMap<String, HashSet<String>>,
    parent_order: VecDeque<String>,
    gemini: HashMap<PathBuf, gemini::GeminiSnapshot>,
    pub claude_only_interactive: bool,
    pub claude_quiet_ms: u64,
    pub gemini_quiet_ms: u64,
    pub codex_options: codex::WatchOptions,
}

impl Default for WatchSessions {
    fn default() -> Self {
        Self {
            claude: HashMap::new(),
            codex: HashMap::new(),
            parent_turns: HashMap::new(),
            parent_order: VecDeque::new(),
            gemini: HashMap::new(),
            claude_only_interactive: true,
            claude_quiet_ms: 60_000,
            gemini_quiet_ms: 3000,
            codex_options: codex::WatchOptions::default(),
        }
    }
}

impl WatchSessions {
    pub fn claude_note_origin(&mut self, session: &str, record: &Value) {
        self.claude
            .entry(session.to_owned())
            .or_default()
            .note_origin(record);
    }

    pub fn claude_record(&mut self, session: &str, record: &Value, now: u64, seed: bool) {
        self.claude.entry(session.to_owned()).or_default().ingest(
            record,
            now,
            self.claude_quiet_ms,
            seed,
        );
    }

    pub fn codex_record(
        &mut self,
        session: &str,
        record: &Value,
        now: u64,
        seed: bool,
    ) -> Vec<Event> {
        let mut state = self.codex.remove(session).unwrap_or_default();
        let parent_turns = state.parent().and_then(|id| {
            self.codex
                .get(id)
                .map(codex::Session::turns)
                .filter(|turns| !turns.is_empty())
                .or_else(|| self.parent_turns.get(id))
        });
        let events = state.ingest(session, record, parent_turns, now, seed, self.codex_options);
        self.codex.insert(session.to_owned(), state);
        events
    }

    /// Supply parent transcript turn IDs discovered before following a fork.
    pub fn codex_parent_history(&mut self, parent: &str, turns: impl IntoIterator<Item = String>) {
        if !self.parent_turns.contains_key(parent) {
            self.parent_order.push_back(parent.to_owned());
        }
        self.parent_turns
            .insert(parent.to_owned(), turns.into_iter().take(8192).collect());
        if self.parent_order.len() > 128 {
            if let Some(oldest) = self.parent_order.pop_front() {
                self.parent_turns.remove(&oldest);
            }
        }
    }

    pub fn detach(&mut self, source: SourceId, session: &str) {
        match source {
            SourceId::Claude => {
                self.claude.remove(session);
            }
            SourceId::Codex => {
                self.codex.remove(session);
            }
            SourceId::Gemini => {
                self.gemini.remove(Path::new(session));
            }
            _ => (),
        }
    }

    pub fn gemini_snapshot(&mut self, file: &Path, snapshot: &Value, now: u64) {
        let seed = !self.gemini.contains_key(file);
        self.gemini.entry(file.to_owned()).or_default().ingest(
            snapshot,
            now,
            self.gemini_quiet_ms,
            seed,
        );
    }

    pub fn flush(&mut self, now: u64) -> Vec<Event> {
        let mut events = Vec::new();
        events.extend(
            self.claude
                .iter_mut()
                .filter_map(|(id, turn)| turn.flush(id, now, self.claude_only_interactive)),
        );
        events.extend(
            self.codex
                .values_mut()
                .filter_map(|session| session.flush(now)),
        );
        events.extend(
            self.gemini
                .iter_mut()
                .filter_map(|(path, session)| session.flush(path, now)),
        );
        events
    }

    pub fn deadline(&self) -> Option<u64> {
        self.claude
            .values()
            .filter_map(|turn| turn.deadline(self.claude_only_interactive))
            .chain(self.codex.values().filter_map(codex::Session::deadline))
            .chain(
                self.gemini
                    .values()
                    .filter_map(gemini::GeminiSnapshot::deadline),
            )
            .min()
    }
}
