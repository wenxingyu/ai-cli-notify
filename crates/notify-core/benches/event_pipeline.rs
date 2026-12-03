use notify_core::Session;
use notify_types::{Event, EventKind, Origin, Task};
use std::hint::black_box;
use std::time::Instant;

fn main() {
    let count = 25_000;
    let mut start = Event::new(
        "codex",
        "bench",
        Origin::Watch,
        EventKind::TaskStarted(Task::default()),
    );
    start.timestamp = 1000;
    start.turn_id = Some("bench-turn".to_owned());
    let mut end = Event::new(
        "codex",
        "bench",
        Origin::Watch,
        EventKind::TaskCompleted(Task::default()),
    );
    end.timestamp = 1500;
    end.turn_id.clone_from(&start.turn_id);
    let mut samples = Vec::with_capacity(count);
    for index in 0..(count + 2500) {
        let mut session = Session::default();
        let t = Instant::now();
        black_box(session.apply(black_box(&start)));
        let result = black_box(session.apply(black_box(&end)));
        let elapsed = t.elapsed().as_nanos();
        assert_eq!(result.expect("completion").task.duration_ms, Some(500));
        if index >= 2500 {
            samples.push(elapsed);
        }
    }
    samples.sort_unstable();
    let pct = |p: usize| samples[(p * count).div_ceil(100) - 1];
    println!("{{\"case\":\"start_and_complete\",\"samples\":{count},\"unit\":\"ns\",\"min\":{},\"p50\":{},\"p95\":{},\"p99\":{},\"max\":{}}}",
        samples[0],pct(50),pct(95),pct(99),samples[count-1]);
}
