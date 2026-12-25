use notify_types::EventKind;
use notify_watch::{Backend, Changes, CodexBackend, Engine, Options};
use serde_json::{json, Value};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

fn append(path: &Path, data: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap()
        .write_all(data)
        .unwrap();
}

fn rows(path: &Path, records: &[Value]) {
    let bytes = records
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    append(path, bytes.as_bytes());
}

fn delta(paths: &[&Path]) -> Changes {
    Changes {
        paths: paths.iter().map(|path| path.to_path_buf()).collect(),
        ..Changes::default()
    }
}

fn scan() -> Changes {
    Changes {
        reconcile: true,
        ..Changes::default()
    }
}

fn meta(session: &str) -> Value {
    json!({"type":"session_meta","payload":{"id":session}})
}

fn turn(kind: &str, id: &str, message: &str) -> Value {
    json!({"type":"event_msg","payload":{"type":kind,"turn_id":id,"message":message}})
}

fn output(events: &[notify_types::Event]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::TaskCompleted(task) => Some(task.output.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn native_backend_wakes_for_append_and_rearms_after_root_rotation() {
    let temp = tempfile::tempdir().unwrap();
    let log_root = temp.path().join("sessions");
    fs::create_dir(&log_root).unwrap();
    let path = log_root.join("session.jsonl");
    fs::write(&path, b"{}").unwrap();
    let mut backend = Backend::default();
    let roots = [notify_watch::Root {
        path: log_root.clone(),
        recursive: true,
    }];
    backend.sync(&roots, false).unwrap();
    for rotate in [false, true] {
        if rotate {
            fs::rename(&log_root, temp.path().join("old")).unwrap();
            fs::create_dir(&log_root).unwrap();
            backend.sync(&roots, true).unwrap();
        }
        let start = Instant::now();
        append(&path, b"\n{\"native\":true}\n");
        loop {
            let events = backend.wait(Duration::from_millis(500));
            if events.paths.iter().any(|event| event == &path) {
                assert!(events.first_received.is_some());
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "native file callback missing"
            );
        }
    }
}

#[test]
fn lost_events_reconcile_and_promote_a_growing_old_session_with_frozen_mtime() {
    let temp = tempfile::tempdir().unwrap();
    let mut options = Options::new(temp.path().to_owned());
    options.codex_home = Some(temp.path().to_owned());
    options.codex_top_n = 1;
    let aged = temp.path().join("sessions/2024/old.jsonl");
    let recent = temp.path().join("sessions/new.jsonl");
    rows(&aged, &[meta("aged"), turn("task_started", "old-turn", "")]);
    let frozen = std::time::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    fs::File::options()
        .write(true)
        .open(&aged)
        .unwrap()
        .set_modified(frozen)
        .unwrap();
    rows(
        &recent,
        &[meta("recent"), turn("task_started", "new-turn", "")],
    );
    let mut engine = Engine::new(options);
    assert!(output(&engine.update(scan(), 2000).events).is_empty());
    rows(
        &aged,
        &[turn("task_complete", "old-turn", "completed in old file")],
    );
    fs::File::options()
        .write(true)
        .open(&aged)
        .unwrap()
        .set_modified(frozen)
        .unwrap();
    assert!(output(&engine.update(Changes::default(), 2100).events).is_empty());
    let recovered = engine.update(scan(), 2200);
    assert_eq!(output(&recovered.events), ["completed in old file"]);
    assert_eq!(recovered.events.last().unwrap().session_id, "aged");
    assert!(output(&engine.update(scan(), 2300).events).is_empty());
}

#[test]
fn new_and_rotated_codex_jsonl_follow_identity_even_if_paths_are_reused() {
    let temp = tempfile::tempdir().unwrap();
    let mut options = Options::new(temp.path().to_owned());
    options.codex_home = Some(temp.path().to_owned());
    let path = temp.path().join("sessions/live.jsonl");
    let rolled = path.with_file_name("renamed.jsonl");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, b"").unwrap();
    let mut engine = Engine::new(options);
    engine.update(scan(), 2000);
    rows(
        &path,
        &[
            meta("original"),
            turn("task_started", "a", ""),
            turn("task_complete", "a", "original done"),
        ],
    );
    let first = engine.update(delta(&[&path]), 2100);
    assert_eq!(output(&first.events), ["original done"]);
    assert_eq!(first.events.last().unwrap().session_id, "original");
    fs::rename(&path, &rolled).unwrap();
    let mut renamed = delta(&[&path, &rolled]);
    renamed.structural = true;
    assert!(output(&engine.update(renamed, 2200).events).is_empty());
    rows(
        &path,
        &[
            meta("replaced"),
            turn("task_started", "b", ""),
            turn("task_complete", "b", "replaced done"),
        ],
    );
    let result = engine.update(delta(&[&path]), 2300);
    assert_eq!(output(&result.events), ["replaced done"]);
    assert_eq!(result.events.last().unwrap().session_id, "replaced");
    fs::remove_file(path).unwrap();
    assert!(output(&engine.update(scan(), 2400).events).is_empty());
}

#[test]
fn claude_quiet_requires_final_assistant_turn_and_sdk_seed_survives_large_file() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("claude/project");
    let mut options = Options::new(temp.path().to_owned());
    options.claude_root = Some(root.clone());
    options.claude_quiet_ms = 500;
    let mut engine = Engine::new(options);
    let path = root.join("claude.jsonl");
    let fixture = include_str!("../../../tests/fixtures/claude/tool-cycle.jsonl");
    let steps: Vec<_> = fixture.lines().collect();
    engine.update(scan(), 2000);
    append(&path, format!("{}\n", steps[..3].join("\n")).as_bytes());
    assert!(output(&engine.update(delta(&[&path]), 2001).events).is_empty());
    assert!(engine.deadline().is_none());
    assert!(output(&engine.update(Changes::default(), 2800).events).is_empty());
    append(&path, format!("{}\n", steps[3]).as_bytes());
    assert!(output(&engine.update(delta(&[&path]), 2900).events).is_empty());
    assert_eq!(engine.deadline(), Some(3400));
    assert_eq!(
        output(&engine.update(Changes::default(), 3400).events),
        ["检查完成。"]
    );

    let sdk = root.join("sdk.jsonl");
    rows(
        &sdk,
        &[json!({"type":"user","entrypoint":"sdk-cli","message":{"content":"prompt"}})],
    );
    append(&sdk, &vec![b'\n'; 300 * 1024]);
    let mut options = Options::new(temp.path().to_owned());
    options.claude_root = Some(root);
    let mut engine = Engine::new(options);
    engine.update(scan(), 3500);
    append(&sdk, format!("{}\n", steps[3]).as_bytes());
    engine.update(delta(&[&sdk]), 3501);
    assert!(engine.deadline().is_none());
    assert!(output(&engine.update(Changes::default(), 99_000).events).is_empty());
}

#[test]
fn claude_vscode_session_is_not_filtered_as_sdk() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("claude/project");
    let mut options = Options::new(temp.path().to_owned());
    options.claude_root = Some(root.clone());
    options.claude_quiet_ms = 500;
    let mut engine = Engine::new(options);
    engine.update(scan(), 2000).events.is_empty();
    let path = root.join("vscode.jsonl");
    rows(
        &path,
        &[
            json!({
                "type": "user",
                "entrypoint": "claude-vscode",
                "promptSource": "sdk",
                "message": {"content": [{"type": "text", "text": "检查工程"}]}
            }),
            json!({
                "type": "assistant",
                "entrypoint": "claude-vscode",
                "message": {"content": [{"type": "text", "text": "检查完成。"}]}
            }),
        ],
    );
    let update = engine.update(delta(&[&path]), 2100);
    assert!(output(&update.events).is_empty());
    assert_eq!(engine.deadline(), Some(2600));
    assert_eq!(
        output(&engine.update(Changes::default(), 2600).events),
        ["检查完成。"]
    );
}

#[test]
fn gemini_atomic_save_preserves_scope_and_turn_switch_discards_old_output() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("gemini");
    let path = root.join("project/chats/session-a.json");
    let save = |replace: bool, values: &[Value]| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let target = if replace {
            path.with_extension("tmp")
        } else {
            path.clone()
        };
        fs::write(
            &target,
            json!({"sessionId":"logical","messages":values}).to_string(),
        )
        .unwrap();
        if replace {
            fs::rename(target, &path).unwrap();
        }
    };
    let user = |text| json!({"type":"user","timestamp":"2024-01-01T00:00:00Z","content":text});
    let answer = |text| json!({"type":"gemini","timestamp":"2024-01-01T00:00:01Z","content":text});
    let mut options = Options::new(temp.path().to_owned());
    options.gemini_root = Some(root);
    options.gemini_quiet_ms = 500;
    let mut engine = Engine::new(options);
    save(false, &[user("one")]);
    engine.update(scan(), 2000);
    save(true, &[user("one"), answer("stale")]);
    engine.update(delta(&[&path]), 2200);
    save(true, &[user("one"), answer("stale"), user("next")]);
    engine.update(delta(&[&path]), 2300);
    assert!(output(&engine.update(Changes::default(), 2800).events).is_empty());
    save(
        true,
        &[user("one"), answer("stale"), user("next"), answer("fresh")],
    );
    engine.update(delta(&[&path]), 2900);
    assert_eq!(
        output(&engine.update(Changes::default(), 3400).events),
        ["fresh"]
    );
    save(
        true,
        &[
            user("one"),
            answer("stale"),
            user("next"),
            answer("fresh"),
            user("last in A"),
            answer("pending for old file"),
        ],
    );
    engine.update(delta(&[&path]), 3500);
    let replacement = path.with_file_name("session-b.json");
    let write_new = |values: &[Value]| {
        fs::write(
            &replacement,
            json!({"sessionId":"other","messages":values}).to_string(),
        )
        .unwrap();
        fs::File::options()
            .write(true)
            .open(&replacement)
            .unwrap()
            .set_modified(std::time::SystemTime::now() + Duration::from_secs(2))
            .unwrap();
    };
    write_new(&[user("first in B")]);
    engine.update(delta(&[&replacement]), 3600);
    assert!(output(&engine.update(Changes::default(), 4100).events).is_empty());
    write_new(&[user("first in B"), answer("new file response")]);
    engine.update(delta(&[&replacement]), 4200);
    assert_eq!(
        output(&engine.update(Changes::default(), 4700).events),
        ["new file response"]
    );
}

#[test]
fn sqlite_wal_seed_dedup_and_tui_recoverable_warnings() {
    let temp = tempfile::tempdir().unwrap();
    let mut options = Options::new(temp.path().to_owned());
    options.codex_home = Some(temp.path().to_owned());
    options.codex_backend = CodexBackend::Sqlite;
    let tui = temp.path().join("log/codex-tui.log");
    options.codex_tui = Some(tui.clone());
    let base = temp.path().join("logs_2.sqlite");
    let wal = base.with_extension("sqlite-wal");
    let write_event = |path: &Path, event: Value| {
        append(path, format!("\0SSE event: {event}\n").as_bytes());
    };
    let completed = |id| json!({"type":"response.completed","response":{"id":id}});
    let assistant = |id, text| json!({"type":"response.output_item.done","item":{"id":id,"role":"assistant","content":[{"text":text}]}});
    write_event(&base, assistant("cached", "old answer"));
    write_event(&base, completed("old"));
    append(&tui, b"Network error: old\n");
    let mut engine = Engine::new(options);
    assert!(engine.update(scan(), 2000).events.is_empty());

    write_event(
        &wal,
        json!({"type":"response.created","response":{"id":"fresh","created_at":2}}),
    );
    write_event(&wal, assistant("new", "from WAL"));
    write_event(&wal, completed("fresh"));
    append(&tui,b"WARN startup remote plugin sync failed: API Error: 403\n\x1b[31mTurn error:\x1b[0m Authentication failed\n");
    let live = engine.update(delta(&[&wal, &tui]), 2400);
    assert_eq!(output(&live.events), ["from WAL"]);
    let failures: Vec<_> = live
        .events
        .iter()
        .filter(|event| matches!(event.kind, EventKind::TaskFailed(_)))
        .collect();
    assert_eq!(failures.len(), 1);
    assert!(engine.update(scan(), 2500).events.is_empty());
}

#[test]
fn one_ten_and_hundred_concurrent_codex_sessions_process_independently() {
    for count in [1, 10, 100] {
        let temp = tempfile::tempdir().unwrap();
        let mut options = Options::new(temp.path().to_owned());
        options.codex_home = Some(temp.path().to_owned());
        let paths: Vec<PathBuf> = (0..count)
            .map(|n| temp.path().join(format!("sessions/{n}.jsonl")))
            .collect();
        for (id, path) in paths.iter().enumerate() {
            rows(path, &[meta(&format!("session-{id}"))]);
        }
        let mut engine = Engine::new(options);
        engine.update(scan(), 2000);
        std::thread::scope(|scope| {
            for path in &paths {
                scope.spawn(move || {
                    rows(
                        path,
                        &[
                            turn("task_started", "same", ""),
                            turn("task_complete", "same", "same output"),
                        ],
                    )
                });
            }
        });
        let refs: Vec<_> = paths.iter().map(PathBuf::as_path).collect();
        let mut result = engine.update(delta(&refs), 2100);
        let mut events = std::mem::take(&mut result.events);
        while result.more {
            result = engine.update(Changes::default(), 2200);
            events.append(&mut result.events);
        }
        assert_eq!(output(&events).len(), count);
        let ids: std::collections::HashSet<_> = events
            .iter()
            .filter(|event| matches!(event.kind, EventKind::TaskCompleted(_)))
            .map(|event| (&event.session_id, &event.turn_id))
            .collect();
        assert_eq!(ids.len(), count);
    }
}

#[test]
fn native_backend_delivers_each_source_once_across_distinct_roots() {
    let temp = tempfile::tempdir().unwrap();
    let mut options = Options::new(temp.path().to_owned());
    let claude = temp.path().join("claude/project/claude.jsonl");
    let codex = temp.path().join("codex/sessions/2026/codex.jsonl");
    let gemini = temp.path().join("gemini/project/chats/session-a.json");
    options.claude_root = Some(temp.path().join("claude"));
    options.codex_home = Some(temp.path().join("codex"));
    options.gemini_root = Some(temp.path().join("gemini"));
    options.claude_quiet_ms = 500;
    options.gemini_quiet_ms = 500;
    options.codex_backend = CodexBackend::Sessions;
    let mut engine = Engine::new(options);
    let sample: Vec<_> = include_str!("../../../tests/fixtures/claude/tool-cycle.jsonl")
        .lines()
        .collect();
    append(&claude, format!("{}\n", sample[..3].join("\n")).as_bytes());
    rows(
        &codex,
        &[meta("codex-root"), turn("task_started", "one", "")],
    );
    let user = json!({"type":"user","timestamp":"2026-12-03T00:00:00Z","content":"hello"});
    let snapshot = |messages| json!({"sessionId":"gemini-root","messages":messages}).to_string();
    append(&gemini, snapshot(vec![user.clone()]).as_bytes());

    let mut backend = Backend::default();
    backend.sync(&engine.roots(), false).unwrap();
    assert!(output(&engine.update(scan(), 2000).events).is_empty());
    assert!(output(&engine.update(Changes::default(), 2600).events).is_empty());
    std::thread::scope(|scope| {
        scope.spawn(|| append(&claude, format!("{}\n", sample[3]).as_bytes()));
        scope.spawn(|| rows(&codex, &[turn("task_complete", "one", "codex done")]));
        scope.spawn(|| {
            let answer =
                json!({"type":"gemini","timestamp":"2026-12-03T00:00:01Z","content":"gemini done"});
            fs::write(&gemini, snapshot(vec![user, answer])).unwrap();
        });
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut seen = std::collections::HashSet::new();
    let mut events = Vec::new();
    let paths = [&claude, &codex, &gemini];
    while seen.len() < paths.len() {
        let changes = backend.wait(Duration::from_millis(100));
        for path in paths {
            if changes.paths.contains(path) {
                seen.insert(path);
            }
        }
        events.extend(engine.update(changes, 2800).events);
        assert!(
            Instant::now() < deadline,
            "missing native events for some roots"
        );
    }
    assert_eq!(output(&events), ["codex done"]);
    assert!(output(&engine.update(Changes::default(), 3299).events).is_empty());
    events.extend(engine.update(Changes::default(), 3300).events);
    let mut completions = output(&events);
    completions.sort_unstable();
    assert_eq!(completions, ["codex done", "gemini done", "检查完成。"]);
    assert!(output(&engine.update(scan(), 5000).events).is_empty());
}

#[test]
fn codex_async_ack_remains_pending_across_sync_answers_and_releases_on_source_resume() {
    let resumes = [
        json!({"type":"response_item","payload":{"type":"message","role":"user","content":"continue"}}),
        turn("user_message", "", "continue"),
        json!({"type":"turn_context","payload":{"turn_id":"answered"}}),
        turn("task_started", "answered", ""),
    ];
    let item = |kind, tool, call| {
        json!({"type":"response_item","payload":{
            "type":kind,"name":tool,"call_id":call,"arguments":{"question":"Continue?"}
        }})
    };
    for resume in resumes {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("sessions/input.jsonl");
        let mut options = Options::new(temp.path().to_owned());
        options.codex_home = Some(temp.path().to_owned());
        let mut engine = Engine::new(options);
        engine.update(scan(), 1000);
        rows(
            &path,
            &[
                meta("input"),
                turn("task_started", "question", ""),
                item("function_call", "request_user_input_async", "async"),
                item("function_call_output", "", "async"),
                item("function_call", "request_user_input", "sync"),
                item("function_call_output", "", "sync"),
                turn("task_complete", "question", "must stay pending"),
            ],
        );
        let pending = engine.update(delta(&[&path]), 1100);
        assert!(output(&pending.events).is_empty());
        assert_eq!(
            pending
                .events
                .iter()
                .filter(|event| matches!(event.kind, EventKind::UserInputRequired(_)))
                .count(),
            2
        );
        rows(
            &path,
            &[
                resume,
                item("function_call", "request_user_input", "later"),
                item("function_call_output", "", "later"),
                turn("task_complete", "answered", "answered and complete"),
            ],
        );
        assert_eq!(
            output(&engine.update(delta(&[&path]), 1200).events),
            ["answered and complete"]
        );
    }
}

#[test]
fn codex_fork_history_and_first_head_metadata_survive_discovery_and_tail_seed() {
    let temp = tempfile::tempdir().unwrap();
    let mut options = Options::new(temp.path().to_owned());
    options.codex_home = Some(temp.path().to_owned());
    options.codex_top_n = 1;
    let parent = temp.path().join("sessions/rollout-parent-id.jsonl");
    let fork = parent.with_file_name("fork.jsonl");
    let child = parent.with_file_name("child.jsonl");
    let guardian = parent.with_file_name("guardian.jsonl");
    rows(
        &parent,
        &[
            meta("parent-id"),
            turn("task_started", "copied", ""),
            turn("task_complete", "copied", "parent old"),
        ],
    );
    let mut subagent = meta("child");
    subagent["payload"]["source"] =
        json!({"subagent":{"thread_spawn":{"parent_thread_id":"parent-id"}}});
    rows(&child, &[subagent]);
    append(&child, &vec![b'\n'; 400 * 1024]);
    let mut guardian_meta = meta("guardian");
    guardian_meta["payload"]["agent_role"] = json!("guardian");
    rows(&guardian, &[guardian_meta]);
    let mut fork_meta = meta("fork");
    fork_meta["payload"]["forked_from_id"] = json!("parent-id");
    rows(&fork, &[fork_meta]);
    let mut engine = Engine::new(options);
    assert!(output(&engine.update(scan(), 1000).events).is_empty());
    rows(
        &fork,
        &[
            turn("task_started", "copied", ""),
            turn("task_complete", "copied", "copied"),
        ],
    );
    rows(
        &child,
        &[
            turn("task_started", "background", ""),
            turn("task_complete", "background", "not visible"),
        ],
    );
    rows(
        &guardian,
        &[
            turn("task_started", "review", ""),
            turn("task_complete", "review", "guardian background"),
        ],
    );
    assert!(output(
        &engine
            .update(delta(&[&fork, &child, &guardian]), 1100)
            .events
    )
    .is_empty());
    rows(
        &fork,
        &[
            turn("task_started", "own", ""),
            turn("task_complete", "own", "fork own turn"),
        ],
    );
    let fresh = engine.update(delta(&[&fork]), 1200);
    assert_eq!(output(&fresh.events), ["fork own turn"]);
    assert_eq!(
        fresh.events.last().unwrap().parent_session_id.as_deref(),
        Some("parent-id")
    );
}

#[test]
fn codex_active_goal_only_blocks_its_session_and_explicit_completion_supplies_content() {
    let temp = tempfile::tempdir().unwrap();
    let mut options = Options::new(temp.path().to_owned());
    options.codex_home = Some(temp.path().to_owned());
    let a = temp.path().join("sessions/goal.jsonl");
    let b = a.with_file_name("independent.jsonl");
    let mut engine = Engine::new(options);
    engine.update(scan(), 1000);
    let goal = |status| json!({"type":"event_msg","payload":{"type":"thread_goal_updated","turn_id":"same","goal":{"status":status}}});
    rows(
        &a,
        &[
            meta("goal"),
            turn("task_started", "same", ""),
            goal("active"),
            turn("task_complete", "same", "goal not finished"),
        ],
    );
    let completion = json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":"same",
        "content":[{"type":"text","text":"independent completion"}]}});
    rows(
        &b,
        &[
            meta("independent"),
            turn("task_started", "same", ""),
            completion,
        ],
    );
    assert_eq!(
        output(&engine.update(delta(&[&a, &b]), 1100).events),
        ["independent completion"]
    );
    rows(
        &a,
        &[
            goal("complete"),
            turn("task_complete", "same", "goal complete"),
        ],
    );
    assert_eq!(
        output(&engine.update(delta(&[&a]), 1200).events),
        ["goal complete"]
    );
}
