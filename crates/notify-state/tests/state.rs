use notify_state::{ClaimResult, Fingerprint, Store};
use notify_types::now_ms;
use serde_json::Value;
use std::fs;

#[test]
fn atomic_primary_recovers_previous_state_and_archives_corruption() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join("state.json");
    let store = Store::new(path.clone());
    store.start("claude", data.path(), "first", 1000).unwrap();
    store.start("codex", data.path(), "second", 2000).unwrap();
    fs::write(&path, b"{damaged").unwrap();
    let result = store.consume("claude", data.path()).unwrap().unwrap();
    assert_eq!(result.started_at, 1000);
    assert!(store.consume("codex", data.path()).unwrap().is_none());
    let bytes = fs::read(&path).unwrap();
    assert!(serde_json::from_slice::<Value>(&bytes).is_ok());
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
        store.claim(fp.clone(), 20_000).unwrap(),
        ClaimResult::Duplicate
    ));
    store.cleanup(now + 20_000, 20_000).unwrap();
    assert!(matches!(
        store.claim(fp, 20_000).unwrap(),
        ClaimResult::Held(_)
    ));
}
#[test]
fn legacy_core_session_fields_survive_state_rewrites() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join("state.json");
    let legacy = serde_json::json!({
        "coreSessions": {"sessions": {"codex": {"durable": {"phase": "completed"}}}}
    });
    fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    let store = Store::new(path.clone());
    store.start("claude", data.path(), "task", 1000).unwrap();
    let file: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        file["coreSessions"]["sessions"]["codex"]["durable"]["phase"],
        "completed"
    );
    assert_eq!(file["tasks"].as_object().unwrap().len(), 1);
}
