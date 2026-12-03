use notify_core::Session;
use notify_types::{now_ms, EventKind};
use notify_watch::{Backend, Changes, Engine, Options};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const SAMPLES: usize = 30;
const BURST_TURNS: usize = 10;
const LARGE_BYTES: usize = 32 * 1024 * 1024;

fn turn(id: usize) -> String {
    format!(
        "{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"task_started\",\"turn_id\":\"{id}\"}}}}\n\
         {{\"type\":\"event_msg\",\"payload\":{{\"type\":\"task_complete\",\"turn_id\":\"{id}\",\"last_agent_message\":\"done\"}}}}\n"
    )
}

fn append(path: &Path, bytes: &[u8]) {
    OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(bytes)
        .unwrap();
}

fn stats(mut numbers: Vec<u128>) -> Value {
    numbers.sort_unstable();
    let count = numbers.len();
    json!({
        "n":count,"min":numbers[0],"p50":numbers[(50 * count).div_ceil(100) - 1],
        "p95":numbers[(95 * count).div_ceil(100) - 1],
        "p99":numbers[(99 * count).div_ceil(100) - 1],"max":numbers[count - 1]
    })
}

fn scenario(count: usize) -> Value {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("sessions");
    fs::create_dir(&root).unwrap();
    let paths: Vec<PathBuf> = (0..count)
        .map(|i| root.join(format!("{i}.jsonl")))
        .collect();
    for (id, path) in paths.iter().enumerate() {
        let mut file = BufWriter::new(File::create(path).unwrap());
        writeln!(
            file,
            "{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"session-{id}\"}}}}"
        )
        .unwrap();
        if id == 0 {
            let padding = format!(
                "{{\"type\":\"sample\",\"padding\":\"{}\"}}\n",
                "a".repeat(4096)
            );
            for _ in 0..(LARGE_BYTES / padding.len()) {
                file.write_all(padding.as_bytes()).unwrap();
            }
        }
        file.flush().unwrap();
    }
    let mut options = Options::new(temp.path().to_owned());
    options.codex_home = Some(temp.path().to_owned());
    options.codex_top_n = count;
    let mut engine = Engine::new(options);
    let mut backend = Backend::default();
    backend.sync(&engine.roots(), false).unwrap();
    let start = Instant::now();
    let mut seed = engine.update(Changes::default(), now_ms());
    while seed.more {
        seed = engine.update(Changes::default(), now_ms());
    }
    let seed_ns = start.elapsed().as_nanos();
    let mut callback_ns = Vec::new();
    let mut read_ns = Vec::new();
    let mut parse_ns = Vec::new();
    let mut source_ns = Vec::new();
    let mut core_ns = Vec::new();
    let mut callback_to_normalized_ns = Vec::new();
    let mut end_to_end_ns = Vec::new();
    for n in 0..SAMPLES {
        let path = &paths[n % count];
        let payload = turn(n);
        let start = Instant::now();
        append(path, payload.as_bytes());
        loop {
            let changes = backend.wait(Duration::from_millis(250));
            let callback = changes.first_received;
            let result = engine.update(changes, now_ms());
            let core_start = Instant::now();
            let mut completed = 0;
            for event in result.events {
                if Session::default().apply(&event).is_some() {
                    completed += 1;
                }
            }
            let core_time = core_start.elapsed();
            if completed > 0 {
                assert_eq!(completed, 1);
                end_to_end_ns.push(start.elapsed().as_nanos());
                callback_ns.push(
                    callback
                        .unwrap()
                        .saturating_duration_since(start)
                        .as_nanos(),
                );
                callback_to_normalized_ns.push(
                    core_start
                        .saturating_duration_since(callback.unwrap())
                        .as_nanos(),
                );
                read_ns.push(result.read_time.as_nanos());
                parse_ns.push(result.parse_time.as_nanos());
                source_ns.push(result.normalize_time.as_nanos());
                core_ns.push(core_time.as_nanos());
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "native append callback timed out"
            );
        }
    }
    let start = Instant::now();
    std::thread::scope(|threads| {
        for path in &paths {
            threads.spawn(move || {
                let bytes = (SAMPLES..SAMPLES + BURST_TURNS)
                    .map(turn)
                    .collect::<String>();
                append(path, bytes.as_bytes());
            });
        }
    });
    let mut completed = HashSet::new();
    let mut more = false;
    let mut recovered = false;
    while completed.len() < count * BURST_TURNS || more {
        let changes = if start.elapsed() >= Duration::from_secs(2) && !recovered {
            recovered = true;
            Changes {
                reconcile: true,
                ..Changes::default()
            }
        } else {
            backend.wait(if more {
                Duration::ZERO
            } else {
                Duration::from_millis(50)
            })
        };
        let result = engine.update(changes, now_ms());
        more = result.more;
        for event in result.events {
            if matches!(event.kind, EventKind::TaskCompleted(_)) {
                let turn = event
                    .turn_id
                    .expect("Codex completion has a turn identifier");
                assert!(
                    completed.insert((event.session_id, turn)),
                    "repeated completion"
                );
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "burst timed out with {} completions",
            completed.len()
        );
    }
    let burst_ns = start.elapsed().as_nanos();
    let expected = (0..count)
        .flat_map(|id| {
            (SAMPLES..SAMPLES + BURST_TURNS)
                .map(move |turn| (format!("session-{id}"), turn.to_string()))
        })
        .collect::<HashSet<_>>();
    assert_eq!(completed, expected);
    let mut replay = engine.update(
        Changes {
            reconcile: true,
            ..Changes::default()
        },
        now_ms(),
    );
    loop {
        assert!(!replay
            .events
            .iter()
            .any(|event| matches!(event.kind, EventKind::TaskCompleted(_))));
        if !replay.more {
            break;
        }
        replay = engine.update(Changes::default(), now_ms());
    }
    json!({
        "sessions":count,"large_file_bytes":paths[0].metadata().unwrap().len(),
        "initial_attach_ns":seed_ns,"write_to_callback_ns":stats(callback_ns),
        "incremental_read_ns":stats(read_ns),"jsonl_parse_ns":stats(parse_ns),
        "normalize_ns":stats(source_ns),"core_apply_ns":stats(core_ns),
        "callback_to_normalized_ns":stats(callback_to_normalized_ns),
        "write_to_core_ns":stats(end_to_end_ns),"burst_turns":completed.len(),
        "burst_ns":burst_ns,"burst_used_reconcile":recovered
    })
}

fn main() {
    let scenarios = [1, 10, 100].map(scenario);
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "os":std::env::consts::OS,"architecture":std::env::consts::ARCH,
            "unit":"ns","scenarios":scenarios,
        }))
        .unwrap()
    );
}
