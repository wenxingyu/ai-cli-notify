use notify_core::Engine;
use notify_types::{now_ms, Event, Notification};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io,
    path::{Path, PathBuf},
};

const LIMIT: u64 = 32 * 1024 * 1024;
const LEGACY_LIMIT: usize = 200;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskStart {
    pub source: String,
    pub cwd: PathBuf,
    pub task: String,
    pub started_at: u64,
    #[serde(flatten)]
    pub extensions: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Recent {
    fingerprint: String,
    timestamp: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    structured: bool,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct DiskState {
    tasks: BTreeMap<String, TaskStart>,
    recent_notifications: Vec<Recent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    core_sessions: Option<Engine>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Clone, Debug)]
pub struct Store {
    path: PathBuf,
}

impl Store {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
    pub fn start(&self, source: &str, cwd: &Path, task: &str, at: u64) -> io::Result<TaskStart> {
        let record = TaskStart {
            source: source.into(),
            cwd: cwd.into(),
            task: task.into(),
            started_at: at,
            extensions: BTreeMap::new(),
        };
        self.change(|state| {
            state.tasks.insert(task_key(source, cwd), record.clone());
            Ok((record, true))
        })
    }
    pub fn consume(&self, source: &str, cwd: &Path) -> io::Result<Option<TaskStart>> {
        self.change(|state| {
            let result = state.tasks.remove(&task_key(source, cwd));
            let changed = result.is_some();
            Ok((result, changed))
        })
    }
    pub fn apply_event(&self, event: &Event) -> io::Result<Option<Notification>> {
        self.change(|state| {
            Ok((
                state
                    .core_sessions
                    .get_or_insert_with(Engine::default)
                    .apply(event),
                true,
            ))
        })
    }
    pub fn claim(&self, fingerprint: Fingerprint, window_ms: u64) -> io::Result<ClaimResult> {
        self.claim_with_clock(fingerprint, window_ms, now_ms)
    }
    fn claim_with_clock(
        &self,
        fingerprint: Fingerprint,
        window_ms: u64,
        clock: impl Fn() -> u64,
    ) -> io::Result<ClaimResult> {
        let root = notify_storage::sibling(&self.path, ".claims")?;
        let hash = format!("{:x}", Sha256::digest(fingerprint.key.as_bytes()));
        // Stable lock files are retained so a waiter always locks the same inode.
        let owner = notify_storage::lock(&root.join(format!("{hash}.lock")))?;
        let now = clock();
        let window_ms = window_ms.max(1);
        let duplicate = self.change(|state| {
            let old_count = state.recent_notifications.len();
            prune(&mut state.recent_notifications, now, window_ms);
            let duplicate = state
                .recent_notifications
                .iter()
                .any(|entry| entry.fingerprint == fingerprint.key);
            Ok((duplicate, old_count != state.recent_notifications.len()))
        })?;
        Ok(if duplicate {
            ClaimResult::Duplicate
        } else {
            ClaimResult::Held(Claim {
                _owner: owner,
                store: self.clone(),
                fingerprint,
                window_ms,
            })
        })
    }
    pub fn cleanup(&self, now: u64, window_ms: u64) -> io::Result<()> {
        self.change(|state| {
            let previous = state.recent_notifications.len();
            prune(&mut state.recent_notifications, now, window_ms);
            Ok(((), previous != state.recent_notifications.len()))
        })
    }

    fn change<T>(
        &self,
        apply: impl FnOnce(&mut DiskState) -> io::Result<(T, bool)>,
    ) -> io::Result<T> {
        let _lock = notify_storage::lock(&notify_storage::sibling(&self.path, ".lock")?)?;
        let backup = notify_storage::sibling(&self.path, ".bak")?;
        let main = notify_storage::read(&self.path, LIMIT)?;
        let (mut state, previous, damaged) = match &main {
            Some(bytes) => match decode(bytes) {
                Ok(state) => (state, Some(bytes.clone()), false),
                Err(error) => {
                    let recovered = notify_storage::read(&backup, LIMIT)?.ok_or(error)?;
                    (decode(&recovered)?, Some(recovered), true)
                }
            },
            None => match notify_storage::read(&backup, LIMIT)? {
                Some(recovered) => (decode(&recovered)?, Some(recovered), false),
                None => (DiskState::default(), None, false),
            },
        };
        let (result, changed) = apply(&mut state)?;
        if changed || damaged {
            if damaged {
                let damaged_copy =
                    notify_storage::sibling(&self.path, &format!(".corrupt-{}", now_ms()))?;
                match notify_storage::create(&damaged_copy, main.as_deref().expect("damaged bytes"))
                {
                    Ok(()) => (),
                    Err(e)
                        if e.kind() == io::ErrorKind::AlreadyExists
                            && notify_storage::read(&damaged_copy, LIMIT)?.as_deref()
                                == main.as_deref() => {}
                    Err(e) => return Err(e),
                }
            }
            if let Some(bytes) = previous {
                notify_storage::write(&backup, &bytes)?;
            }
            let output = serde_json::to_vec_pretty(&state)
                .map_err(|e| notify_storage::invalid(e.to_string()))?;
            notify_storage::write(&self.path, &output)?;
        }
        Ok(result)
    }
}

fn decode(raw: &[u8]) -> io::Result<DiskState> {
    serde_json::from_slice(raw.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(raw))
        .map_err(|error| notify_storage::invalid(error.to_string()))
}
pub fn task_key(source: &str, cwd: &Path) -> String {
    format!("{source}::{}", cwd.display())
}
fn prune(recent: &mut Vec<Recent>, now: u64, window_ms: u64) {
    recent.retain(|entry| now.saturating_sub(entry.timestamp) < window_ms);
    let mut remaining = recent
        .iter()
        .filter(|entry| !entry.structured)
        .count()
        .saturating_sub(LEGACY_LIMIT);
    recent.retain(|entry| {
        if !entry.structured && remaining != 0 {
            remaining -= 1;
            false
        } else {
            true
        }
    });
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fingerprint {
    key: String,
    structured: bool,
}
impl Fingerprint {
    pub fn new(
        source: &str,
        cwd: Option<&Path>,
        text: &str,
        explicit: Option<&str>,
    ) -> Option<Self> {
        let explicit = explicit.map(str::trim).filter(|key| !key.is_empty());
        if source == "codex" {
            if let Some(key) = explicit.filter(|key| key.starts_with("codex-complete:")) {
                return Some(Self {
                    key: key.into(),
                    structured: true,
                });
            }
        }
        let normalized = normalize(explicit.unwrap_or(text));
        if normalized.is_empty() {
            return None;
        }
        let text =
            String::from_utf16_lossy(&normalized.encode_utf16().take(240).collect::<Vec<_>>());
        let cwd = if explicit.is_some() {
            String::new()
        } else {
            cwd.map(|cwd| normalize(&cwd.to_string_lossy()))
                .unwrap_or_default()
        };
        Some(Self {
            key: format!("{}::{cwd}::{text}", normalize(source)),
            structured: explicit.is_some(),
        })
    }

    pub fn for_notification(notification: &Notification) -> Option<Self> {
        let task = &notification.task;
        Self::new(
            &notification.source,
            notification.cwd.as_deref(),
            if task.output.trim().is_empty() {
                &task.title
            } else {
                &task.output
            },
            task.dedupe_key.as_deref(),
        )
    }
    pub fn as_str(&self) -> &str {
        &self.key
    }
}
fn normalize(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub enum ClaimResult {
    Duplicate,
    Held(Claim),
}
/// Holds a per-fingerprint OS lock across delivery. Drop releases on error and process death.
pub struct Claim {
    _owner: File,
    store: Store,
    fingerprint: Fingerprint,
    window_ms: u64,
}
impl Claim {
    pub fn commit(self, now: u64) -> io::Result<()> {
        self.store.change(|state| {
            prune(&mut state.recent_notifications, now, self.window_ms);
            state.recent_notifications.push(Recent {
                fingerprint: self.fingerprint.key,
                structured: self.fingerprint.structured,
                timestamp: now,
                extra: BTreeMap::new(),
            });
            prune(&mut state.recent_notifications, now, self.window_ms);
            Ok(((), true))
        })
    }
    pub fn release(self) {
        drop(self);
    }
}
