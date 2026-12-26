use notify_sources::EventKind as SourceKind;
use notify_types::{Event, EventKind, Input, Origin, SessionUpdate, Task};

pub fn core_event(source: notify_sources::Event) -> Event {
    let task = Task {
        title: source.task.unwrap_or_else(|| "任务已完成".into()),
        output: source.output,
        user_text: source.user_text,
        duration_ms: source.duration_ms,
        dedupe_key: source.dedupe_key,
        skip_summary: source.skip_summary,
        ..Task::default()
    };
    let kind = match source.kind {
        SourceKind::Started => EventKind::TaskStarted(task),
        SourceKind::Completed => EventKind::TaskCompleted(task),
        SourceKind::Failed => EventKind::TaskFailed(task),
        SourceKind::NeedsInput => EventKind::UserInputRequired(Input {
            request_id: task
                .dedupe_key
                .clone()
                .unwrap_or_else(|| "source-input".into()),
            prompt: task.output,
            user_text: task.user_text,
            dedupe_key: task.dedupe_key,
        }),
        SourceKind::InputAcknowledged => {
            EventKind::SessionUpdated(SessionUpdate::InputAcknowledged {
                request_id: "source-input".into(),
            })
        }
        SourceKind::InputResolved => EventKind::SessionUpdated(SessionUpdate::InputResolved {
            request_id: "source-input".into(),
        }),
    };
    let origin = match source.origin {
        notify_sources::Origin::Hook => Origin::Hook,
        notify_sources::Origin::Watch => Origin::Watch,
        notify_sources::Origin::Plugin => Origin::Plugin,
    };
    let mut event = Event::new(
        source.source.to_string(),
        source.session_id.unwrap_or_default(),
        origin,
        kind,
    );
    event.turn_id = source.turn_id;
    event.session_title = source.session_title;
    event.parent_session_id = source.parent_session_id;
    event.cwd = source.cwd;
    event.timestamp = source.observed_at;
    event
}
