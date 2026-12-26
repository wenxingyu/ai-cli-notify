mod desktop;
mod launch;
mod log;
mod outbox;
mod private;
mod server;
pub mod service;
pub mod watch;

pub use outbox::Job;
pub use server::serve;

use notify_config::{Environment, Paths, Settings};
use notify_core::Session;
use notify_ipc::{Request, Response};
use notify_state::Store;
use notify_types::{now_ms, Event, EventKind, Notification, NotificationKind, Origin, Task};
use serde_json::{json, Value};
use std::{
    fs, io,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone)]
pub struct Profile {
    pub paths: Paths,
    pub env: Environment,
    pub settings: Settings,
}

impl Profile {
    pub fn new(paths: Paths, env: Environment) -> Self {
        let settings = Settings::load(&paths, &env);
        Self {
            paths,
            env,
            settings,
        }
    }

    pub fn reload(&self) -> io::Result<Self> {
        let env = Environment::from_process()
            .load(&self.paths.candidates, self.paths.explicit_env.as_deref());
        let candidate = Self::new(self.paths.clone(), env);
        if candidate.settings.warning.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "daemon could not load settings",
            ));
        }
        Ok(candidate)
    }

    pub fn endpoint(&self) -> io::Result<PathBuf> {
        notify_ipc::endpoint(&self.paths.data_dir)
    }

    pub fn root(&self) -> PathBuf {
        self.paths.data_dir.join("daemon")
    }

    pub fn fallback_enabled(&self) -> bool {
        self.settings.daemon().standalone_fallback
    }

    pub fn request(&self, command: &str, payload: Value) -> io::Result<Response> {
        notify_ipc::call(
            &self.endpoint()?,
            &Request::new(
                format!("cli-{}-{}", std::process::id(), now_ms()),
                command,
                payload,
            ),
            Duration::from_secs(2),
        )
    }

    pub fn start(&self) -> io::Result<Value> {
        if let Ok(response) = self.request("GetStatus", Value::Null) {
            return successful(response);
        }
        fs::create_dir_all(&self.paths.data_dir)?;
        private::ensure(&self.root())?;
        launch::detach(self)?;
        let end = Instant::now() + Duration::from_secs(6);
        loop {
            let attempt = notify_ipc::call(
                &self.endpoint()?,
                &Request::new("startup", "GetStatus", Value::Null),
                Duration::from_millis(200),
            );
            if let Ok(response) = attempt {
                return successful(response);
            }
            if Instant::now() >= end {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "daemon startup timed out; see daemon/daemon.log",
                ));
            }
            thread::sleep(Duration::from_millis(30));
        }
    }

    pub fn stop(&self) -> io::Result<Value> {
        let endpoint = self.endpoint()?;
        let initial = notify_ipc::call(
            &endpoint,
            &Request::new("shutdown", "Shutdown", Value::Null),
            Duration::from_millis(750),
        );
        match initial {
            Ok(reply) => {
                successful(reply)?;
            }
            Err(error) if unavailable(&error) && !self.locked()? => {
                return Ok(json!({"running":false}))
            }
            Err(error) if unavailable(&error) => (), // Another caller is shutting down the daemon.
            Err(error) => return Err(error),
        }
        let until = Instant::now() + Duration::from_secs(8);
        while self.locked()? && Instant::now() < until {
            thread::sleep(Duration::from_millis(30));
        }
        let running = self.locked()?;
        Ok(json!({"running":running,"stopping":running}))
    }

    pub fn locked(&self) -> io::Result<bool> {
        if !self.root().exists() {
            return Ok(false);
        }
        private::ensure(&self.root())?;
        Ok(outbox::try_lock(&self.root().join("instance.lock"))?.is_none())
    }
}

pub fn run_server(profile: Profile) -> io::Result<()> {
    let log = profile.root();
    let result = serve(profile);
    if let Err(error) = &result {
        use std::io::Write;
        if private::ensure(&log).is_ok() {
            if let Ok(mut file) = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(log.join("daemon.log"))
            {
                let _ = writeln!(
                    file,
                    "{} daemon could not run ({:?}: {:?})",
                    now_ms(),
                    error.kind(),
                    error.raw_os_error()
                );
            }
        }
    }
    result
}

pub fn successful(response: Response) -> io::Result<Value> {
    if let Some(error) = response.error {
        return Err(io::Error::other(format!(
            "{}: {}",
            error.code, error.message
        )));
    }
    Ok(response.payload)
}

pub fn unavailable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::TimedOut
            | io::ErrorKind::WouldBlock
            | io::ErrorKind::UnexpectedEof
    )
}

pub enum HookDispatch {
    Receipt(Value),
    Standalone,
}

fn hook_request(job: &Job) -> io::Result<Request> {
    let payload = serde_json::to_value(job).map_err(io::Error::other)?;
    Ok(Request::new(job.event.event_id.clone(), "Notify", payload))
}

/// Missing ingress falls back synchronously. An uncertain exchange uses the shared
/// outbox and the very same event ID before attempting any local delivery.
pub fn send_hook(profile: &Profile, endpoint: &Path, job: &Job) -> io::Result<HookDispatch> {
    let deadline = Instant::now() + notify_ipc::HOOK_TIMEOUT;
    let mut client = match notify_ipc::Client::connect(endpoint, deadline) {
        Ok(client) => client,
        Err(error) if safe_before_send(&error) && profile.fallback_enabled() => {
            return Ok(HookDispatch::Standalone)
        }
        Err(error) if safe_before_send(&error) => return preserve_hook(profile, job, false),
        Err(error) => return Err(error),
    };
    match client.request(&hook_request(job)?, deadline) {
        Ok(response) if response.success => Ok(HookDispatch::Receipt(response.payload)),
        Ok(response) if response.error.as_ref().is_some_and(|error| error.retryable) => {
            preserve_hook(profile, job, profile.fallback_enabled())
        }
        Ok(response) => successful(response).map(HookDispatch::Receipt),
        Err(error) if unavailable(&error) => {
            preserve_hook(profile, job, profile.fallback_enabled())
        }
        Err(error) => Err(error),
    }
}

fn safe_before_send(error: &io::Error) -> bool {
    unavailable(error) || error.kind() == io::ErrorKind::Unsupported
}

fn preserve_hook(profile: &Profile, job: &Job, locally: bool) -> io::Result<HookDispatch> {
    use outbox::{Admission, Outbox};
    fs::create_dir_all(&profile.paths.data_dir)?;
    let outbox = Outbox::open(&profile.root())?;
    let mut db = outbox.connection()?;
    let status = match Outbox::preserve(&mut db, job)? {
        Admission::Accepted => "accepted",
        Admission::Duplicate => "duplicate",
        Admission::Conflict => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "conflicting notification event ID",
            ))
        }
        Admission::Full => {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "daemon notification outbox is full",
            ))
        }
    };
    let id = &job.event.event_id;
    let processed = if locally {
        outbox.process(&db, id, profile, None)?
    } else {
        None
    };
    Ok(HookDispatch::Receipt(
        json!({"status":status,"event_id":id,"persisted":true,"delivery":processed}),
    ))
}

/// Shared notification delivery path used by the daemon outbox, CLI runtime
/// and desktop test command. Applies watch confirmation gating consistently.
pub fn deliver_note(
    profile: &Profile,
    note: &Notification,
    force: bool,
    skip_dedupe: bool,
    native_bridge: bool,
    desktop_sink: Option<notify_channels::DesktopSink>,
) -> io::Result<notify_channels::Delivery> {
    if note.kind == NotificationKind::Confirm && !profile.settings.ui().confirm_alert_enabled {
        return Ok(notify_channels::Delivery::skip(
            "confirmation notifications disabled",
        ));
    }
    notify_channels::submit(notify_channels::DeliveryRequest {
        settings: profile.settings.clone(),
        environment: profile.env.clone(),
        state: Store::new(profile.paths.state()),
        notification: note.clone(),
        force,
        skip_dedupe,
        native_bridge,
        desktop_sink,
    })?
    .wait()
}

/// Evaluate one normalized event with the per-event Core gate and deliver the
/// resulting notification through the shared path.
pub fn deliver_event(
    profile: &Profile,
    event: &Event,
    force: bool,
    skip_dedupe: bool,
    desktop_sink: Option<notify_channels::DesktopSink>,
) -> io::Result<notify_channels::Delivery> {
    match Session::default().apply(event) {
        Some(note) => deliver_note(profile, &note, force, skip_dedupe, false, desktop_sink),
        None => Ok(notify_channels::Delivery::skip("no actionable event")),
    }
}

fn deliver(
    profile: &Profile,
    job: &Job,
    desktop_sink: Option<notify_channels::DesktopSink>,
) -> io::Result<Value> {
    let note = Session::default().apply(&job.event);
    let watch_source = note
        .as_ref()
        .filter(|note| note.origin == Origin::Watch)
        .map(|note| note.source.clone());
    let report = match note {
        Some(note) => deliver_note(
            profile,
            &note,
            job.force,
            job.skip_dedupe,
            false,
            desktop_sink,
        )?,
        None => notify_channels::Delivery::skip("no actionable event"),
    };
    if let Some(source) = watch_source {
        let logger = watch::Logger {
            profile,
            quiet: true,
        };
        let message = report.reason.as_ref().map_or_else(
            || {
                format!(
                    "sent: {}/{}",
                    report.results.iter().filter(|item| item.ok).count(),
                    report.results.len()
                )
            },
            |reason| format!("skipped: {reason}"),
        );
        logger.line(&format!("[watch][{source}] {message}"));
    }
    let mut status = serde_json::to_value(report).map_err(io::Error::other)?;
    if let Some(fields) = status.as_object_mut() {
        fields.remove("summary");
    }
    Ok(status)
}

pub fn test_job(source: &str, title: String) -> Job {
    Job::new(
        Event::new(
            source,
            "daemon-test",
            Origin::Cli,
            EventKind::TaskCompleted(Task {
                title,
                skip_summary: true,
                ..Task::default()
            }),
        ),
        true,
        true,
        0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn confirmation_gate_is_shared_for_watch_and_hook_origins() {
        let root = tempfile::tempdir().unwrap();
        fs::write(
            root.path().join("settings.json"),
            serde_json::to_vec(&json!({
                "version": 2,
                "ui": {"confirmAlert": {"enabled": false}},
                "channels": {"desktop": {"enabled": false}, "sound": {"enabled": false}}
            }))
            .unwrap(),
        )
        .unwrap();
        let profile = profile(root.path());
        let mut note = Notification {
            event_id: "evt".into(),
            source: "claude".into(),
            session_id: "session".into(),
            session_title: String::new(),
            turn_id: None,
            cwd: None,
            origin: Origin::Watch,
            timestamp: 0,
            kind: NotificationKind::Confirm,
            task: Task::default(),
        };
        for origin in [Origin::Watch, Origin::Hook] {
            note.origin = origin;
            let report = deliver_note(&profile, &note, false, false, false, None).unwrap();
            assert!(report.skipped);
            assert_eq!(
                report.reason.as_deref(),
                Some("confirmation notifications disabled")
            );
        }
        let ignored = deliver_event(
            &profile,
            &Event::new(
                "codex",
                "session",
                Origin::Watch,
                EventKind::TaskStarted(Task::default()),
            ),
            false,
            false,
            None,
        )
        .unwrap();
        assert!(ignored.skipped);
        assert_eq!(ignored.reason.as_deref(), Some("no actionable event"));
    }

    #[test]
    fn confirmation_alerts_are_enabled_by_default() {
        let root = tempfile::tempdir().unwrap();
        fs::write(
            root.path().join("settings.json"),
            serde_json::to_vec(&json!({
                "version": 2,
                "channels": {
                    "desktop": {"enabled": false},
                    "sound": {"enabled": false},
                    "webhook": {"enabled": false},
                    "telegram": {"enabled": false},
                    "email": {"enabled": false},
                    "gotify": {"enabled": false}
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let profile = profile(root.path());
        assert!(profile.settings.ui().confirm_alert_enabled);
        let note = Notification {
            event_id: "evt".into(),
            source: "claude".into(),
            session_id: "session".into(),
            session_title: "修复登录超时".into(),
            turn_id: None,
            cwd: None,
            origin: Origin::Hook,
            timestamp: 0,
            kind: NotificationKind::Confirm,
            task: Task::default(),
        };
        let report = deliver_note(&profile, &note, false, false, false, None).unwrap();
        assert!(report.skipped);
        assert_eq!(
            report.reason.as_deref(),
            Some("No notification channels enabled")
        );
    }
}
