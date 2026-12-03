use notify_core::Phase;
use notify_state::{ClaimResult, Fingerprint, Store};
use notify_types::{now_ms, Event, EventKind, Origin, Task};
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
fn persisted_event_model_can_resume_and_produces_duration() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join("state.json");
    let mut start = Event::new(
        "codex",
        "durable",
        Origin::Hook,
        EventKind::TaskStarted(Task::default()),
    );
    start.timestamp = 100;
    start.turn_id = Some("t".into());
    assert!(Store::new(path.clone())
        .apply_event(&start)
        .unwrap()
        .is_none());
    let mut end = Event::new(
        "codex",
        "durable",
        Origin::Watch,
        EventKind::TaskCompleted(Task::default()),
    );
    end.turn_id = Some("t".into());
    end.timestamp = 150;
    assert_eq!(
        Store::new(path.clone())
            .apply_event(&end)
            .unwrap()
            .unwrap()
            .task
            .duration_ms,
        Some(50)
    );
    assert!(Store::new(path.clone())
        .apply_event(&end)
        .unwrap()
        .is_none());
    let file: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let session: notify_core::Session =
        serde_json::from_value(file["coreSessions"]["sessions"]["codex"]["durable"].clone())
            .unwrap();
    assert_eq!(session.phase, Phase::Completed);
}
