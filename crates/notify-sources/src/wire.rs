use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum SourceId {
    Claude,
    Codex,
    Gemini,
    Opencode,
    Zcode,
    Deepseek,
    Grok,
    Antigravity,
    Herdr,
}

impl SourceId {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Gemini => "gemini",
            Self::Opencode => "opencode",
            Self::Zcode => "zcode",
            Self::Deepseek => "deepseek",
            Self::Grok => "grok",
            Self::Antigravity => "antigravity",
            Self::Herdr => "herdr",
        }
    }
}

impl fmt::Display for SourceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for SourceId {
    type Err = crate::Error;

    fn from_str(value: &str) -> crate::Result<Self> {
        crate::adapters()
            .find(|adapter| adapter.source_id().as_str() == value)
            .map(|adapter| adapter.source_id())
            .ok_or_else(|| crate::Error::Invalid(format!("unknown Source {value}")))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Hook,
    Watch,
    Plugin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Started,
    Completed,
    NeedsInput,
    InputAcknowledged,
    InputResolved,
    Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub source: SourceId,
    pub origin: Origin,
    pub kind: EventKind,
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session_title: String,
    pub parent_session_id: Option<String>,
    pub turn_id: Option<String>,
    pub cwd: Option<PathBuf>,
    pub observed_at: u64,
    pub duration_ms: Option<u64>,
    pub output: String,
    pub user_text: String,
    pub task: Option<String>,
    pub dedupe_key: Option<String>,
    pub skip_summary: bool,
    pub delay_ms: u64,
}

impl Event {
    pub(crate) fn new(source: SourceId, origin: Origin, kind: EventKind, now: u64) -> Self {
        Self {
            source,
            origin,
            kind,
            observed_at: now,
            session_id: None,
            session_title: String::new(),
            parent_session_id: None,
            turn_id: None,
            cwd: None,
            duration_ms: None,
            output: String::new(),
            user_text: String::new(),
            task: None,
            dedupe_key: None,
            skip_summary: false,
            delay_ms: 0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Clock(pub u64);

impl Clock {
    pub fn now() -> Self {
        Self(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
        )
    }
}

#[derive(Clone, Debug)]
pub struct HookCall {
    pub json: Value,
    pub antigravity_event: Option<String>,
    pub now: Clock,
    pub claude_only_interactive: bool,
}

impl HookCall {
    pub fn new(json: Value, now: Clock) -> Self {
        Self {
            json,
            now,
            antigravity_event: None,
            claude_only_interactive: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct HookEvent {
    pub source: SourceId,
    pub name: String,
    pub call: HookCall,
}
