use crate::{deliver, Profile};
use fs2::FileExt;
use notify_types::{now_ms, Event};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io,
    path::{Path, PathBuf},
    time::Duration,
};

const PENDING_LIMIT: i64 = 4096;
const HISTORY_MS: u64 = 86_400_000;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Job {
    pub event: Event,
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub skip_dedupe: bool,
    #[serde(default)]
    pub ready_at: u64,
}

impl Job {
    pub fn new(event: Event, force: bool, skip_dedupe: bool, delay_ms: u64) -> Self {
        let ready_at = if delay_ms == 0 {
            0
        } else {
            now_ms().saturating_add(delay_ms.min(86_400_000))
        };
        Self {
            event,
            force,
            skip_dedupe,
            ready_at,
        }
    }

    pub fn valid(&self) -> bool {
        valid_id(&self.event.event_id)
            && valid_id(&self.event.source)
            && self.event.session_id.len() <= 4096
            && self.ready_at <= now_ms().saturating_add(86_400_000)
    }
}

pub fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Admission {
    Accepted,
    Duplicate,
    Conflict,
    Full,
}

#[derive(Clone)]
pub struct Outbox {
    root: PathBuf,
}

impl Outbox {
    pub fn open(root: &Path) -> io::Result<Self> {
        crate::private::ensure(root)?;
        let outbox = Self {
            root: root.to_owned(),
        };
        let db = outbox.connection()?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
            CREATE TABLE IF NOT EXISTS job(
                id TEXT PRIMARY KEY, digest BLOB NOT NULL, body BLOB, ready INTEGER NOT NULL,
                finished INTEGER, result TEXT, attempts INTEGER NOT NULL DEFAULT 0);
            CREATE INDEX IF NOT EXISTS pending ON job(ready) WHERE finished IS NULL;
            CREATE INDEX IF NOT EXISTS finished ON job(finished) WHERE finished IS NOT NULL;",
        )
        .map_err(db_error)?;
        let attempts: i64 = db
            .query_row(
                "SELECT count(*) FROM pragma_table_info('job') WHERE name='attempts'",
                [],
                |row| row.get(0),
            )
            .map_err(db_error)?;
        if attempts == 0 {
            db.execute_batch("ALTER TABLE job ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0;")
                .map_err(db_error)?;
        }
        Ok(outbox)
    }

    pub fn connection(&self) -> io::Result<Connection> {
        let db = Connection::open(self.root.join("outbox.sqlite3")).map_err(db_error)?;
        db.busy_timeout(Duration::from_millis(220))
            .map_err(db_error)?;
        db.pragma_update(None, "synchronous", "FULL")
            .map_err(db_error)?;
        Ok(db)
    }

    pub fn enqueue(db: &mut Connection, job: &Job) -> io::Result<Admission> {
        Self::publish(db, job, PENDING_LIMIT)
    }

    pub fn preserve(db: &mut Connection, job: &Job) -> io::Result<Admission> {
        Self::publish(db, job, PENDING_LIMIT + 64)
    }

    fn publish(db: &mut Connection, job: &Job, limit: i64) -> io::Result<Admission> {
        if !job.valid() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid notification event",
            ));
        }
        let body = serde_json::to_vec(job).map_err(io::Error::other)?;
        if body.len() > notify_ipc::MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "notification event exceeds 1 MiB",
            ));
        }
        let digest = Sha256::digest(&body);
        let txn = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let previous: Option<Vec<u8>> = txn
            .query_row(
                "SELECT digest FROM job WHERE id=?1",
                [&job.event.event_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_error)?;
        if let Some(previous) = previous {
            return Ok(if previous == digest.as_slice() {
                Admission::Duplicate
            } else {
                Admission::Conflict
            });
        }
        let pending: i64 = txn
            .query_row(
                "SELECT count(*) FROM job WHERE finished IS NULL",
                [],
                |row| row.get(0),
            )
            .map_err(db_error)?;
        if pending >= limit {
            return Ok(Admission::Full);
        }
        txn.execute(
            "INSERT INTO job(id,digest,body,ready) VALUES(?1,?2,?3,?4)",
            params![
                job.event.event_id,
                digest.as_slice(),
                body,
                job.ready_at as i64
            ],
        )
        .map_err(db_error)?;
        txn.commit().map_err(db_error)?;
        Ok(Admission::Accepted)
    }

    pub fn due(db: &Connection) -> io::Result<Vec<String>> {
        let mut query = db.prepare_cached("SELECT id FROM job WHERE finished IS NULL AND ready<=?1 ORDER BY ready,rowid LIMIT 32").map_err(db_error)?;
        let result = query
            .query_map([now_ms() as i64], |row| row.get(0))
            .map_err(db_error)?
            .collect::<Result<_, _>>()
            .map_err(db_error);
        result
    }

    pub fn delay(db: &Connection) -> io::Result<Duration> {
        let ready: Option<i64> = db
            .query_row(
                "SELECT min(ready) FROM job WHERE finished IS NULL",
                [],
                |row| row.get(0),
            )
            .map_err(db_error)?;
        Ok(Duration::from_millis(ready.map_or(1000, |at| {
            at.saturating_sub(now_ms() as i64).clamp(25, 1000) as u64
        })))
    }

    pub fn process(
        &self,
        db: &Connection,
        id: &str,
        profile: &Profile,
        desktop_sink: Option<notify_channels::DesktopSink>,
    ) -> io::Result<Option<Value>> {
        let index = Sha256::digest(id.as_bytes())[0] % 64;
        let Some(_lock) = try_lock(&self.root.join(format!("delivery-{index}.lock")))? else {
            return Ok(None);
        };
        let row: Option<(Vec<u8>, i64)> = db
            .query_row(
                "SELECT body, attempts FROM job WHERE id=?1 AND finished IS NULL AND ready<=?2",
                params![id, now_ms() as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(db_error)?;
        let Some((body, attempts)) = row else {
            return Ok(None);
        };
        let result = match serde_json::from_slice::<Job>(&body) {
            Ok(job) => match deliver(profile, &job, desktop_sink) {
                Ok(report) => report,
                Err(error) => {
                    let delay = retry_delay_ms(attempts);
                    db.execute(
                        "UPDATE job SET attempts=attempts+1, ready=?2 WHERE id=?1",
                        params![id, now_ms().saturating_add(delay) as i64],
                    )
                    .map_err(db_error)?;
                    crate::log::event(
                        profile,
                        "warn",
                        "delivery_retry",
                        json!({
                            "event_id": id,
                            "attempts": attempts + 1,
                            "delay_ms": delay,
                            "error_kind": format!("{:?}", error.kind()),
                        }),
                    );
                    return Ok(None);
                }
            },
            Err(_) => {
                crate::log::event(
                    profile,
                    "error",
                    "invalid_stored_event",
                    json!({"event_id": id}),
                );
                json!({"error":"INVALID_STORED_EVENT"})
            }
        };
        let serialized = serde_json::to_string(&result).map_err(io::Error::other)?;
        db.execute(
            "UPDATE job SET finished=?2, body=NULL, result=?3 WHERE id=?1",
            params![id, now_ms() as i64, serialized],
        )
        .map_err(db_error)?;
        let channels = result["results"].as_array();
        crate::log::event(
            profile,
            "info",
            "delivery_complete",
            json!({
                "event_id": id,
                "skipped": result["skipped"].as_bool().unwrap_or(false),
                "ok": channels.map(|items| items.iter().filter(|item| item["ok"] == true).count()).unwrap_or(0),
                "failed": channels.map(|items| items.iter().filter(|item| item["ok"] != true).count()).unwrap_or(0),
            }),
        );
        Ok(Some(result))
    }

    pub fn status(db: &Connection, id: &str) -> io::Result<Value> {
        let result: Option<Option<String>> = db
            .query_row("SELECT result FROM job WHERE id=?1", [id], |row| row.get(0))
            .optional()
            .map_err(db_error)?;
        Ok(match result {
            Some(Some(result)) => {
                json!({"status":"processed","delivery":serde_json::from_str::<Value>(&result).map_err(io::Error::other)?})
            }
            Some(None) => json!({"status":"persisted"}),
            None => json!({"status":"unknown"}),
        })
    }

    pub fn pending(db: &Connection) -> io::Result<i64> {
        db.query_row(
            "SELECT count(*) FROM job WHERE finished IS NULL",
            [],
            |row| row.get(0),
        )
        .map_err(db_error)
    }

    pub fn prune(db: &Connection) -> io::Result<()> {
        db.execute(
            "DELETE FROM job WHERE finished<?1",
            [now_ms().saturating_sub(HISTORY_MS) as i64],
        )
        .map_err(db_error)?;
        Ok(())
    }
}

pub(crate) fn try_lock(path: &Path) -> io::Result<Option<File>> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    match FileExt::try_lock_exclusive(&file) {
        Ok(()) => Ok(Some(file)),
        Err(error) if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn db_error(error: rusqlite::Error) -> io::Error {
    let kind = match error.sqlite_error_code() {
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
            io::ErrorKind::WouldBlock
        }
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, "daemon outbox operation failed")
}

fn retry_delay_ms(attempts: i64) -> u64 {
    (1000_u64 << attempts.clamp(0, 5) as u32).min(60_000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Profile;
    use notify_config::{Environment, Paths};
    use notify_types::{now_ms, Event, EventKind, Origin, Task};

    fn profile(root: &Path) -> Profile {
        let env = Environment::default();
        let paths = Paths::resolve(
            root.to_path_buf(),
            root.join("ai-reminder"),
            root.to_path_buf(),
            &env,
            cfg!(target_os = "macos"),
        );
        Profile::new(
            Paths {
                data_dir: root.to_path_buf(),
                ..paths
            },
            env,
        )
    }

    #[test]
    fn retry_delay_grows_with_a_cap() {
        assert_eq!(retry_delay_ms(0), 1000);
        assert_eq!(retry_delay_ms(1), 2000);
        assert_eq!(retry_delay_ms(5), 32_000);
        assert_eq!(retry_delay_ms(50), 32_000);
    }

    #[test]
    fn opening_a_legacy_outbox_adds_the_attempts_column() {
        let root = tempfile::tempdir().unwrap();
        let daemon = root.path().join("daemon");
        crate::private::ensure(&daemon).unwrap();
        {
            let db = Connection::open(daemon.join("outbox.sqlite3")).unwrap();
            db.execute_batch(
                "CREATE TABLE job(id TEXT PRIMARY KEY, digest BLOB NOT NULL, body BLOB,
                    ready INTEGER NOT NULL, finished INTEGER, result TEXT);",
            )
            .unwrap();
        }
        let outbox = Outbox::open(&daemon).unwrap();
        let db = outbox.connection().unwrap();
        let columns: i64 = db
            .query_row(
                "SELECT count(*) FROM pragma_table_info('job') WHERE name='attempts'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(columns, 1);
    }

    #[test]
    fn failed_delivery_backs_off_and_logs_without_secrets() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("settings.json"),
            serde_json::to_vec(&json!({
                "version": 2,
                "sources": {"claude": {"enabled": true, "channels": {"webhook": true}}},
                "channels": {
                    "webhook": {"enabled": true, "urls": ["http://127.0.0.1:9/secret-token"]},
                    "desktop": {"enabled": false},
                    "sound": {"enabled": false}
                },
                "summary": {"enabled": false}
            }))
            .unwrap(),
        )
        .unwrap();
        let profile = profile(root.path());
        // Make the state ledger unreadable so delivery fails before any channel runs.
        std::fs::create_dir(root.path().join("state.json")).unwrap();
        let outbox = Outbox::open(&profile.root()).unwrap();
        let mut db = outbox.connection().unwrap();
        let mut event = Event::new(
            "claude",
            "outbox-test",
            Origin::Hook,
            EventKind::TaskCompleted(Task {
                title: "retry".into(),
                ..Task::default()
            }),
        );
        event.event_id = "retry-1".into();
        let job = Job::new(event, false, false, 0);
        assert_eq!(Outbox::enqueue(&mut db, &job).unwrap(), Admission::Accepted);
        assert!(outbox
            .process(&db, "retry-1", &profile, None)
            .unwrap()
            .is_none());
        let (attempts, ready): (i64, i64) = db
            .query_row(
                "SELECT attempts, ready FROM job WHERE id='retry-1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(attempts, 1);
        assert!(ready > now_ms() as i64);
        let log = std::fs::read_to_string(profile.root().join("daemon.log")).unwrap();
        assert!(!log.contains("secret-token"));
        let entry: Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
        assert_eq!(entry["event"], "delivery_retry");
        assert_eq!(entry["event_id"], "retry-1");
        assert_eq!(entry["attempts"], 1);
        assert_eq!(entry["delay_ms"], 1000);
    }
}
