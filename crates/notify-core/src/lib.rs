use notify_types::{Event, EventKind, Notification, NotificationKind, Origin, SessionUpdate, Task};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Idle,
    Running,
    WaitingForTools,
    WaitingForSubAgents,
    AwaitingUserInput,
    Completed,
    Failed,
    Cancelled,
}

/// Per-event gate and state machine for completion candidates.
///
/// Runtime entry points evaluate each normalized candidate event with a fresh
/// `Session::default()`. Cross-event lifecycle and timing state currently live in
/// the Source adapters, `notify_sources::WatchSessions`, and adapter timing files;
/// `Engine` is the pure in-memory stateful variant exercised by tests/benchmarks.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Session {
    pub turn_id: Option<String>,
    pub phase: Phase,
    pub closed: bool,
    pub is_subagent: bool,
    pub started_at: Option<u64>,
    tools: BTreeSet<String>,
    children: BTreeSet<String>,
    inputs: BTreeSet<String>,
    requested: BTreeSet<String>,
    deferred: Option<Notification>,
    last_activity_at: Option<u64>,
    retired_turns: VecDeque<String>,
    seen: VecDeque<String>,
}

impl Session {
    /// Apply Source evidence. Text, inactivity, and question marks cannot trigger a completion.
    pub fn apply(&mut self, event: &Event) -> Option<Notification> {
        if self.closed || self.seen.contains(&event.event_id) {
            return None;
        }
        self.seen.push_back(event.event_id.clone());
        if self.seen.len() > 256 {
            self.seen.pop_front();
        }
        if !matches!(event.kind, EventKind::SessionClosed(_)) && self.wrong_turn(event) {
            return None;
        }

        match &event.kind {
            EventKind::TaskStarted(_) => {
                if self.started_at.is_some_and(|at| event.timestamp < at)
                    || self.turn_id.is_some() && self.turn_id == event.turn_id
                {
                    return None;
                }
                self.start_turn(event);
            }
            EventKind::TaskCompleted(task) => {
                if self.is_terminal() || self.is_subagent || self.deferred.is_some() {
                    return None;
                }
                self.ensure_turn(event);
                self.deferred = Some(self.note(event, NotificationKind::Complete, task.clone()));
                return self.settle();
            }
            EventKind::TaskFailed(task) => {
                if self.is_terminal() {
                    return None;
                }
                self.ensure_turn(event);
                self.phase = Phase::Failed;
                self.deferred = None;
                if !self.is_subagent {
                    return Some(self.note(event, NotificationKind::Error, task.clone()));
                }
            }
            EventKind::UserInputRequired(input) => {
                if self.is_terminal() || input.request_id.is_empty() {
                    return None;
                }
                self.ensure_turn(event);
                self.inputs.insert(input.request_id.clone());
                self.refresh_phase();
                if !self.is_subagent && self.requested.insert(input.request_id.clone()) {
                    return Some(self.note(
                        event,
                        NotificationKind::Confirm,
                        Task {
                            title: "需要确认".into(),
                            output: input.prompt.clone(),
                            user_text: input.user_text.clone(),
                            skip_summary: true,
                            dedupe_key: input.dedupe_key.clone(),
                            ..Task::default()
                        },
                    ));
                }
            }
            EventKind::SessionUpdated(SessionUpdate::SessionRole { is_subagent }) => {
                self.is_subagent = *is_subagent;
                if *is_subagent {
                    self.deferred = None;
                }
            }
            EventKind::SessionUpdated(change) if !self.is_terminal() => {
                if matches!(change, SessionUpdate::TurnCancelled {}) {
                    self.phase = Phase::Cancelled;
                    self.deferred = None;
                    return None;
                }
                let changed = match change {
                    SessionUpdate::ToolStarted { call_id } => {
                        self.ensure_turn(event);
                        self.tools.insert(call_id.clone())
                    }
                    SessionUpdate::ToolFinished { call_id } => self.tools.remove(call_id),
                    SessionUpdate::ChildStarted { session_id } => {
                        self.ensure_turn(event);
                        self.children.insert(session_id.clone())
                    }
                    SessionUpdate::ChildFinished { session_id } => self.children.remove(session_id),
                    SessionUpdate::InputResolved { request_id } => self.inputs.remove(request_id),
                    _ => false,
                };
                if changed {
                    return self.settle();
                }
            }
            EventKind::SessionClosed(_) => {
                self.closed = true;
                if !self.is_terminal() {
                    self.phase = Phase::Cancelled;
                }
                self.deferred = None;
            }
            EventKind::WatchActivity(_) => {
                self.last_activity_at =
                    Some(self.last_activity_at.unwrap_or(0).max(event.timestamp));
            }
            _ => (),
        }
        None
    }

    fn start_turn(&mut self, event: &Event) {
        if let Some(old) = self.turn_id.take() {
            self.retired_turns.push_back(old);
            if self.retired_turns.len() > 64 {
                self.retired_turns.pop_front();
            }
        }
        self.turn_id.clone_from(&event.turn_id);
        self.started_at = Some(event.timestamp);
        self.phase = Phase::Running;
        self.tools.clear();
        self.children.clear();
        self.inputs.clear();
        self.requested.clear();
        self.deferred = None;
    }

    fn ensure_turn(&mut self, event: &Event) {
        if self.turn_id.is_none() {
            self.turn_id.clone_from(&event.turn_id);
        }
        if self.phase == Phase::Idle {
            self.phase = Phase::Running;
        }
    }

    fn wrong_turn(&self, event: &Event) -> bool {
        event.turn_id.as_ref().is_some_and(|id| {
            self.retired_turns.contains(id)
                || !matches!(event.kind, EventKind::TaskStarted(_))
                    && self.turn_id.as_ref().is_some_and(|active| active != id)
        })
    }

    fn is_terminal(&self) -> bool {
        matches!(
            self.phase,
            Phase::Completed | Phase::Failed | Phase::Cancelled
        )
    }

    fn settle(&mut self) -> Option<Notification> {
        self.refresh_phase();
        if self.phase != Phase::Running || self.is_subagent {
            return None;
        }
        let notification = self.deferred.take()?;
        self.phase = Phase::Completed;
        Some(notification)
    }

    fn refresh_phase(&mut self) {
        self.phase = if !self.inputs.is_empty() {
            Phase::AwaitingUserInput
        } else if !self.children.is_empty() {
            Phase::WaitingForSubAgents
        } else if !self.tools.is_empty() {
            Phase::WaitingForTools
        } else {
            Phase::Running
        };
    }

    fn note(&self, event: &Event, kind: NotificationKind, mut task: Task) -> Notification {
        if task.duration_ms.is_none() && kind != NotificationKind::Confirm {
            task.duration_ms = self
                .started_at
                .and_then(|at| event.timestamp.checked_sub(at));
        }
        Notification {
            event_id: event.event_id.clone(),
            source: event.source.clone(),
            session_id: event.session_id.clone(),
            session_title: event.session_title.clone(),
            turn_id: event.turn_id.clone().or_else(|| self.turn_id.clone()),
            cwd: event.cwd.clone(),
            timestamp: event.timestamp,
            origin: event.origin,
            kind,
            task,
        }
    }
}

#[derive(Default, Debug, Serialize, Deserialize)]
pub struct Engine {
    sessions: BTreeMap<String, BTreeMap<String, Session>>,
}

impl Engine {
    pub fn apply(&mut self, event: &Event) -> Option<Notification> {
        self.sessions
            .entry(event.source.clone())
            .or_default()
            .entry(event.session_id.clone())
            .or_default()
            .apply(event)
    }
    pub fn session(&self, source: &str, session_id: &str) -> Option<&Session> {
        self.sessions.get(source)?.get(session_id)
    }
    pub fn detach(&mut self, source: &str, session_id: &str) {
        if let Some(sessions) = self.sessions.get_mut(source) {
            sessions.remove(session_id);
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Policy {
    pub enabled: bool,
    pub watch_only: bool,
    pub min_duration_ms: u64,
    pub force: bool,
}

impl Policy {
    pub fn skip_reason(self, notification: &Notification) -> Option<String> {
        if !self.enabled {
            return Some(format!("source {} disabled", notification.source));
        }
        if self.watch_only
            && notification.origin == Origin::Hook
            && matches!(notification.source.as_str(), "claude" | "codex" | "gemini")
        {
            return Some(format!(
                "notificationMode is watch; hook-originated notification skipped for {}",
                notification.source
            ));
        }
        if !self.force && self.min_duration_ms > 0 {
            let minutes = self.min_duration_ms as f64 / 60_000.0;
            match notification.task.duration_ms {
                None => return Some(format!("No duration recorded (threshold {minutes} min)")),
                Some(ms) if ms < self.min_duration_ms => {
                    return Some(format!(
                        "Duration {} below threshold {minutes} min",
                        format_duration(ms)
                    ))
                }
                _ => (),
            }
        }
        None
    }
}

pub fn format_duration(ms: u64) -> String {
    let seconds = ms / 1000;
    if seconds < 60 {
        format!("{seconds}s")
    } else {
        format!("{}m {}s", seconds / 60, seconds % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify_types::{Activity, Input, SessionClose};

    fn evt(turn: &str, at: u64, kind: EventKind) -> Event {
        let mut event = Event::new("codex", "session", Origin::Hook, kind);
        event.turn_id = Some(turn.into());
        event.timestamp = at;
        event
    }
    fn update(change: SessionUpdate) -> Event {
        evt("t1", 1100, EventKind::SessionUpdated(change))
    }

    #[test]
    fn tools_children_and_only_matching_user_resolution_gate_completion() {
        let mut session = Session::default();
        assert!(session
            .apply(&evt("t1", 1000, EventKind::TaskStarted(Task::default())))
            .is_none());
        session.apply(&update(SessionUpdate::ToolStarted {
            call_id: "tool".into(),
        }));
        assert_eq!(session.phase, Phase::WaitingForTools);
        session.apply(&update(SessionUpdate::ChildStarted {
            session_id: "child".into(),
        }));
        assert_eq!(session.phase, Phase::WaitingForSubAgents);
        let question = evt(
            "t1",
            1200,
            EventKind::UserInputRequired(Input {
                request_id: "q".into(),
                prompt: "继续？".into(),
                user_text: "修复登录".into(),
                dedupe_key: None,
            }),
        );
        let confirm = session.apply(&question).unwrap();
        assert_eq!(confirm.kind, NotificationKind::Confirm);
        assert_eq!(confirm.task.output, "继续？");
        assert_eq!(confirm.task.user_text, "修复登录");
        assert!(session.apply(&question).is_none());
        assert_eq!(session.phase, Phase::AwaitingUserInput);
        let complete = evt("t1", 1500, EventKind::TaskCompleted(Task::default()));
        assert!(session.apply(&complete).is_none());
        assert!(session
            .apply(&update(SessionUpdate::InputAcknowledged {
                request_id: "q".into()
            }))
            .is_none());
        assert!(session
            .apply(&update(SessionUpdate::InputResolved {
                request_id: "wrong".into()
            }))
            .is_none());
        assert!(session
            .apply(&update(SessionUpdate::ToolFinished {
                call_id: "tool".into()
            }))
            .is_none());
        assert!(session
            .apply(&update(SessionUpdate::ChildFinished {
                session_id: "child".into()
            }))
            .is_none());
        let note = session
            .apply(&update(SessionUpdate::InputResolved {
                request_id: "q".into(),
            }))
            .unwrap();
        assert_eq!(note.task.duration_ms, Some(500));
        assert_eq!(session.phase, Phase::Completed);
        assert!(session.apply(&complete).is_none());
    }

    #[test]
    fn activity_is_never_completion_and_closed_sessions_ignore_old_records() {
        let mut engine = Engine::default();
        assert!(engine
            .apply(&evt(
                "t1",
                1000,
                EventKind::WatchActivity(Activity {
                    description: "Done?".into()
                })
            ))
            .is_none());
        engine.apply(&evt("t1", 1000, EventKind::TaskStarted(Task::default())));
        engine.apply(&evt("t2", 2000, EventKind::TaskStarted(Task::default())));
        assert!(engine
            .apply(&evt("t1", 3000, EventKind::TaskCompleted(Task::default())))
            .is_none());
        engine.apply(&evt(
            "t2",
            4000,
            EventKind::SessionClosed(SessionClose::default()),
        ));
        assert_eq!(
            engine.session("codex", "session").unwrap().phase,
            Phase::Cancelled
        );
        assert!(engine
            .apply(&evt("t3", 5000, EventKind::TaskStarted(Task::default())))
            .is_none());
    }

    #[test]
    fn failed_and_child_turns_have_distinct_outcomes() {
        let mut session = Session::default();
        session.apply(&update(SessionUpdate::SessionRole { is_subagent: true }));
        assert!(session
            .apply(&evt("t1", 1000, EventKind::TaskFailed(Task::default())))
            .is_none());
        assert_eq!(session.phase, Phase::Failed);
        session.apply(&update(SessionUpdate::SessionRole { is_subagent: false }));
        session.apply(&evt("t2", 2000, EventKind::TaskStarted(Task::default())));
        assert_eq!(
            session
                .apply(&evt("t2", 2100, EventKind::TaskFailed(Task::default())))
                .unwrap()
                .kind,
            NotificationKind::Error
        );
        assert!(session
            .apply(&evt("t2", 2500, EventKind::TaskCompleted(Task::default())))
            .is_none());
    }
}
