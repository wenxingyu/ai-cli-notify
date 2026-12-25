use notify_types::{now_ms, Notification};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    time::Duration,
};

const LIMIT: u64 = 32 * 1024 * 1024;
const LEGACY_LIMIT: usize = 200;
const BUSY_TIMEOUT: Duration = Duration::from_millis(1000);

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
        let owner = notify_storage::lock(&root.join(claim_lock_name(&fingerprint.key)))?;
        let now = clock();
        let window_ms = window_ms.max(1);
        let mut conn = self.connection()?;
        let txn = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        prune_dedupe(&txn, now, window_ms)?;
        let duplicate = txn
            .query_row(
                "SELECT 1 FROM dedupe WHERE fingerprint=?1",
                [&fingerprint.key],
                |_| Ok(()),
            )
            .optional()
            .map_err(db_error)?
            .is_some();
        txn.commit().map_err(db_error)?;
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
        let mut conn = self.connection()?;
        let txn = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        prune_dedupe(&txn, now, window_ms)?;
        txn.commit().map_err(db_error)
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
                    Err(error)
                        if error.kind() == io::ErrorKind::AlreadyExists
                            && notify_storage::read(&damaged_copy, LIMIT)?.as_deref()
                                == main.as_deref() => {}
                    Err(error) => return Err(error),
                }
            }
            if let Some(bytes) = previous {
                notify_storage::write(&backup, &bytes)?;
            }
            let output = serde_json::to_vec_pretty(&state).map_err(invalid)?;
            notify_storage::write(&self.path, &output)?;
        }
        Ok(result)
    }

    fn connection(&self) -> io::Result<Connection> {
        let database = self.path.with_extension("sqlite3");
        if let Some(parent) = database.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut conn = Connection::open(database).map_err(db_error)?;
        conn.busy_timeout(BUSY_TIMEOUT).map_err(db_error)?;
        conn.execute_batch("PRAGMA journal_mode=WAL;")
            .map_err(db_error)?;
        conn.pragma_update(None, "synchronous", "FULL")
            .map_err(db_error)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS dedupe(
                fingerprint TEXT PRIMARY KEY, structured INTEGER NOT NULL, timestamp INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )
        .map_err(db_error)?;
        self.import_legacy(&mut conn)?;
        Ok(conn)
    }

    fn import_legacy(&self, conn: &mut Connection) -> io::Result<()> {
        let migrated = conn
            .query_row("SELECT 1 FROM meta WHERE key='legacy_imported'", [], |_| {
                Ok(())
            })
            .optional()
            .map_err(db_error)?
            .is_some();
        if migrated {
            return Ok(());
        }
        let legacy = match load_legacy_state(&self.path) {
            Ok(state) => state,
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let txn = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let migrated = txn
            .query_row("SELECT 1 FROM meta WHERE key='legacy_imported'", [], |_| {
                Ok(())
            })
            .optional()
            .map_err(db_error)?
            .is_some();
        if !migrated {
            if let Some(state) = legacy {
                for recent in &state.recent_notifications {
                    txn.execute(
                        "INSERT OR REPLACE INTO dedupe(fingerprint,structured,timestamp) VALUES(?1,?2,?3)",
                        params![
                            recent.fingerprint,
                            recent.structured as i64,
                            to_i64(recent.timestamp)
                        ],
                    )
                    .map_err(db_error)?;
                }
            }
            txn.execute(
                "INSERT INTO meta(key,value) VALUES('legacy_imported',?1)",
                params![now_ms().to_string()],
            )
            .map_err(db_error)?;
        }
        txn.commit().map_err(db_error)
    }
}

fn load_legacy_state(path: &Path) -> io::Result<Option<DiskState>> {
    let backup = notify_storage::sibling(path, ".bak")?;
    let main = notify_storage::read(path, LIMIT)?;
    match main {
        Some(bytes) => match decode(&bytes) {
            Ok(state) => Ok(Some(state)),
            Err(error) => {
                let recovered = notify_storage::read(&backup, LIMIT)?.ok_or(error)?;
                let state = decode(&recovered)?;
                let damaged_copy =
                    notify_storage::sibling(path, &format!(".corrupt-{}", now_ms()))?;
                match notify_storage::create(&damaged_copy, &bytes) {
                    Ok(()) => (),
                    Err(error)
                        if error.kind() == io::ErrorKind::AlreadyExists
                            && notify_storage::read(&damaged_copy, LIMIT)?.as_deref()
                                == Some(bytes.as_slice()) => {}
                    Err(error) => return Err(error),
                }
                Ok(Some(state))
            }
        },
        None => notify_storage::read(&backup, LIMIT)?
            .map(|bytes| decode(&bytes))
            .transpose(),
    }
}

fn decode(raw: &[u8]) -> io::Result<DiskState> {
    serde_json::from_slice(raw.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(raw)).map_err(invalid)
}

pub fn task_key(source: &str, cwd: &Path) -> String {
    format!("{source}::{}", cwd.display())
}

fn prune_dedupe(conn: &Connection, now: u64, window_ms: u64) -> io::Result<()> {
    if let Some(threshold) = now.checked_sub(window_ms) {
        conn.execute(
            "DELETE FROM dedupe WHERE timestamp <= ?1",
            params![to_i64(threshold)],
        )
        .map_err(db_error)?;
    }
    conn.execute(
        "DELETE FROM dedupe WHERE structured=0 AND rowid NOT IN (
            SELECT rowid FROM dedupe WHERE structured=0 ORDER BY rowid DESC LIMIT ?1)",
        params![LEGACY_LIMIT as i64],
    )
    .map_err(db_error)?;
    Ok(())
}

fn to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn invalid(error: impl std::fmt::Display) -> io::Error {
    notify_storage::invalid(error.to_string())
}

fn db_error(error: rusqlite::Error) -> io::Error {
    let kind = match error.sqlite_error_code() {
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
            io::ErrorKind::WouldBlock
        }
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, "notification state operation failed")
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
        let structured = explicit.map(str::trim).is_some_and(|key| !key.is_empty());
        Some(Self {
            key: notify_types::fingerprint_key(source, cwd, text, explicit)?,
            structured,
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

pub enum ClaimResult {
    Duplicate,
    Held(Claim),
}
/// Holds a fingerprint-shard OS lock across delivery. Shards bound the number of
/// persistent lock files; collisions only serialize unrelated deliveries. Drop
/// releases on error and process death.
pub struct Claim {
    _owner: File,
    store: Store,
    fingerprint: Fingerprint,
    window_ms: u64,
}
impl Claim {
    pub fn commit(self, now: u64) -> io::Result<()> {
        let Claim {
            _owner,
            store,
            fingerprint,
            window_ms,
        } = self;
        let mut conn = store.connection()?;
        let txn = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        prune_dedupe(&txn, now, window_ms)?;
        txn.execute(
            "INSERT OR REPLACE INTO dedupe(fingerprint,structured,timestamp) VALUES(?1,?2,?3)",
            params![fingerprint.key, fingerprint.structured as i64, to_i64(now)],
        )
        .map_err(db_error)?;
        prune_dedupe(&txn, now, window_ms)?;
        txn.commit().map_err(db_error)?;
        drop(_owner);
        Ok(())
    }
    pub fn release(self) {
        drop(self);
    }
}

fn claim_lock_name(key: &str) -> String {
    let hash = format!("{:x}", Sha256::digest(key.as_bytes()));
    // Stable lock files are retained so waiters always lock the same inode.
    format!("{}.lock", &hash[..3])
}

#[cfg(test)]
mod tests {
    use super::claim_lock_name;
    use std::collections::HashSet;

    #[test]
    fn claim_lock_files_are_bounded_shards_and_stable() {
        let names: HashSet<_> = (0..20_000)
            .map(|index| claim_lock_name(&format!("fingerprint-{index}")))
            .collect();
        assert!(names.len() <= 4096);
        assert_eq!(claim_lock_name("same"), claim_lock_name("same"));
        assert!(names
            .iter()
            .all(|name| name.len() == 8 && name.ends_with(".lock")));
    }
}
