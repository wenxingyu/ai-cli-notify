mod desktop;
mod launch;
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
use notify_types::{now_ms, Event, EventKind, NotificationKind, Origin, Task};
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
        self.settings.value()["daemon"]["standaloneFallback"] != false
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

fn deliver(
    profile: &Profile,
    job: &Job,
    desktop_sink: Option<notify_channels::DesktopSink>,
) -> io::Result<Value> {
    let Some(note) = Session::default().apply(&job.event) else {
        return Ok(json!({"skipped":true,"reason":"no actionable event"}));
    };
    if note.origin == Origin::Watch
        && note.kind == NotificationKind::Confirm
        && profile.settings.value()["ui"]["confirmAlert"]["enabled"] != true
    {
        return Ok(json!({"skipped":true,"reason":"confirmation notifications disabled"}));
    }
    let watch_source = (note.origin == Origin::Watch).then(|| note.source.clone());
    let report = notify_channels::submit(notify_channels::DeliveryRequest {
        settings: profile.settings.clone(),
        environment: profile.env.clone(),
        state: Store::new(profile.paths.state()),
        notification: note,
        force: job.force,
        skip_dedupe: job.skip_dedupe,
        native_bridge: false,
        desktop_sink,
    })?
    .wait()?;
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
