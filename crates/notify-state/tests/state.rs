use notify_state::{task_key, ClaimResult, Fingerprint, Store};
use notify_types::now_ms;
use serde_json::{json, Value};
use std::fs;

#[test]
fn damaged_primary_recovers_legacy_backup_and_archives_corruption() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join("state.json");
    let legacy = json!({
        "tasks": {
            task_key("claude", data.path()): {
                "source": "claude",
                "cwd": data.path(),
                "task": "legacy task",
                "startedAt": 1000,
                "custom": true
            }
        }
    });
    fs::write(&path, b"{damaged").unwrap();
    fs::write(
        data.path().join("state.json.bak"),
        serde_json::to_vec(&legacy).unwrap(),
    )
    .unwrap();
    let store = Store::new(path.clone());
    let task = store.consume("claude", data.path()).unwrap().unwrap();
    assert_eq!(task.task, "legacy task");
    assert_eq!(task.started_at, 1000);
    assert_eq!(task.extensions["custom"], true);
    assert!(fs::read_dir(data.path()).unwrap().flatten().any(|entry| {
        entry
            .file_name()
            .to_string_lossy()
            .starts_with("state.json.corrupt-")
            && fs::read(entry.path()).unwrap() == b"{damaged"
    }));
}

#[test]
fn failed_claim_releases_and_success_expires() {
    let data = tempfile::tempdir().unwrap();
    let store = Store::new(data.path().join("state.json"));
    let fp = Fingerprint::new("gemini", None, "", "gemini-complete:session:result".into()).unwrap();
    let ClaimResult::Held(candidate) = store.claim(fp.clone(), 20_000).unwrap() else {
        panic!("first claim")
    };
    candidate.release();
    let ClaimResult::Held(candidate) = store.claim(fp.clone(), 20_000).unwrap() else {
        panic!("failed claim must release")
    };
    let now = now_ms();
    candidate.commit(now).unwrap();
    assert!(matches!(
        Store::new(data.path().join("state.json"))
            .claim(fp.clone(), 20_000)
            .unwrap(),
        ClaimResult::Duplicate
    ));
    store.cleanup(now + 20_000, 20_000).unwrap();
    assert!(matches!(
        store.claim(fp, 20_000).unwrap(),
        ClaimResult::Held(_)
    ));
}

#[test]
fn legacy_state_migrates_once_and_preserves_original_file() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join("state.json");
    let now = now_ms();
    let legacy = json!({
        "tasks": {
            task_key("claude", data.path()): {
                "source": "claude",
                "cwd": data.path(),
                "task": "legacy task",
                "startedAt": 1000
            }
        },
        "recentNotifications": [{
            "fingerprint": "claude::::legacy result",
            "timestamp": now,
            "structured": true
        }],
        "coreSessions": {"sessions": {"codex": {"durable": {"phase": "completed"}}}},
        "unknownTopLevel": {"keep": true}
    });
    let original = serde_json::to_vec(&legacy).unwrap();
    fs::write(&path, &original).unwrap();
    let store = Store::new(path.clone());
    assert!(matches!(
        store
            .claim(
                Fingerprint::new("claude", None, "legacy result", None).unwrap(),
                60_000
            )
            .unwrap(),
        ClaimResult::Duplicate
    ));
    let task = store.consume("claude", data.path()).unwrap().unwrap();
    assert_eq!(task.task, "legacy task");
    let file: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(file["tasks"], json!({}));
    assert_eq!(
        file["coreSessions"]["sessions"]["codex"]["durable"]["phase"],
        "completed"
    );
    assert_eq!(file["unknownTopLevel"]["keep"], true);
    assert!(data.path().join("state.sqlite3").is_file());
}

#[test]
fn legacy_unstructured_ledger_keeps_only_the_newest_200_entries() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join("state.json");
    let now = now_ms();
    let entries: Vec<_> = (0..205)
        .map(|index| {
            json!({
                "fingerprint": format!("claude::::entry {index}"),
                "timestamp": now
            })
        })
        .collect();
    fs::write(
        &path,
        serde_json::to_vec(&json!({"recentNotifications": entries})).unwrap(),
    )
    .unwrap();
    let store = Store::new(path);
    store.cleanup(now, 60_000).unwrap();
    assert!(matches!(
        store
            .claim(
                Fingerprint::new("claude", None, "entry 0", None).unwrap(),
                60_000
            )
            .unwrap(),
        ClaimResult::Held(_)
    ));
    assert!(matches!(
        store
            .claim(
                Fingerprint::new("claude", None, "entry 204", None).unwrap(),
                60_000
            )
            .unwrap(),
        ClaimResult::Duplicate
    ));
}
