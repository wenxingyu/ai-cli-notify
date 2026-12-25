use crate::{
    desktop::Bridge,
    outbox::{self, Admission, Outbox},
    private, test_job,
    watch::{configuration, Driver, Logger, Spec},
    Job, Profile,
};
use notify_ipc::{
    read_frame, write_frame, Fault, Listener, Request, Response, Stream, COMMANDS, VERSION,
};
use notify_types::{now_ms, EventKind};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    fs, io,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Condvar, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

const CLIENTS: usize = 8;
const DELIVERY_WORKERS: usize = 4;
const FRAME_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Deserialize)]
struct Registration {
    session_id: String,
    #[serde(default)]
    watch: Spec,
    #[serde(default = "default_lease")]
    lease_ms: u64,
    #[serde(default)]
    native_desktop: bool,
}

fn default_lease() -> u64 {
    300_000
}

struct Shared {
    profile: Mutex<Profile>,
    outbox: Outbox,
    desktop: Arc<Bridge>,
    admission: Mutex<()>,
    exit: AtomicBool,
    started: u64,
    config_revision: AtomicU64,
    registry: Mutex<BTreeMap<String, RegistrationEntry>>,
    watcher: Mutex<WatchState>,
    notify_worker: Condvar,
    work_epoch: Mutex<u64>,
}

struct RegistrationEntry {
    watch: Spec,
    expires: Instant,
}

#[derive(Default)]
struct WatchState {
    online: bool,
    roots: usize,
    sources: Vec<String>,
    wake: Option<Box<dyn Fn() + Send + Sync>>,
}

impl Shared {
    fn signal(&self) {
        let mut epoch = self.work_epoch.lock().expect("work epoch");
        *epoch = epoch.wrapping_add(1);
        self.notify_worker.notify_all();
    }

    fn profile(&self) -> Profile {
        self.profile.lock().expect("profile").clone()
    }

    fn wake_watch(&self) {
        if let Some(wake) = &self.watcher.lock().expect("watcher").wake {
            wake();
        }
    }

    fn shutdown(&self) {
        self.exit.store(true, Ordering::Release);
        self.signal();
        self.wake_watch();
    }

    fn watch_status(&self) -> Value {
        let now = Instant::now();
        let registrations = self
            .registry
            .lock()
            .expect("registry")
            .values()
            .filter(|entry| entry.expires > now)
            .count();
        let watch = self.watcher.lock().expect("watcher");
        json!({"registrations":registrations,"active":!watch.sources.is_empty(),"native_online":watch.online,"roots":watch.roots,"sources":watch.sources})
    }

    fn desired_watch(&self, profile: &Profile) -> Spec {
        let now = Instant::now();
        let mut registry = self.registry.lock().expect("registry");
        registry.retain(|_, entry| entry.expires > now);
        let mut spec = Spec::default();
        if let Some(sources) = profile.settings.daemon().watch_sources.as_deref() {
            spec.sources = Spec::sources(sources);
        }
        let mut active = registry
            .values()
            .filter(|entry| !entry.watch.sources.is_empty())
            .peekable();
        if spec.sources.is_empty() {
            if let Some(entry) = active.next() {
                spec = entry.watch.clone();
            }
        }
        for entry in active {
            spec.sources.extend(entry.watch.sources.iter().cloned());
            spec.interval_ms = spec.interval_ms.min(entry.watch.interval_ms);
            spec.gemini_quiet_ms = spec.gemini_quiet_ms.max(entry.watch.gemini_quiet_ms);
            spec.claude_quiet_ms = spec.claude_quiet_ms.max(entry.watch.claude_quiet_ms);
        }
        spec
    }
}

pub fn serve(profile: Profile) -> io::Result<()> {
    fs::create_dir_all(&profile.paths.data_dir)?;
    private::ensure(&profile.root())?;
    let Some(_instance) = outbox::try_lock(&profile.root().join("instance.lock"))? else {
        return Ok(());
    };
    let outbox = Outbox::open(&profile.root())?;
    let mut listener = Listener::bind(&profile.endpoint()?)?;
    let shared = Arc::new(Shared {
        profile: Mutex::new(profile),
        outbox,
        desktop: Arc::new(Bridge::default()),
        admission: Mutex::new(()),
        exit: AtomicBool::new(false),
        started: now_ms(),
        config_revision: AtomicU64::new(0),
        registry: Mutex::new(BTreeMap::new()),
        watcher: Mutex::new(WatchState::default()),
        notify_worker: Condvar::new(),
        work_epoch: Mutex::new(0),
    });
    let stop = Arc::downgrade(&shared);
    ctrlc::set_handler(move || {
        if let Some(shared) = stop.upgrade() {
            shared.shutdown();
        }
    })
    .map_err(io::Error::other)?;
    thread::scope(|scope| {
        let (send, receive) = mpsc::sync_channel::<Stream>(CLIENTS);
        let receive = Arc::new(Mutex::new(receive));
        for _ in 0..CLIENTS {
            let shared = &shared;
            let receive = Arc::clone(&receive);
            scope.spawn(move || loop {
                let next = receive.lock().expect("IPC receiver").recv();
                let Ok(stream) = next else {
                    break;
                };
                if shared.exit.load(Ordering::Acquire) {
                    break;
                }
                connection(stream, shared);
            });
        }
        for index in 0..DELIVERY_WORKERS {
            let shared = &shared;
            scope.spawn(move || delivery_worker(shared, index == 0));
        }
        scope.spawn(|| watch_worker(&shared));
        let result = loop {
            if shared.exit.load(Ordering::Acquire) {
                break Ok(());
            }
            match listener.accept(Duration::from_millis(100)) {
                Ok(Some(stream)) => {
                    let _ = send.try_send(stream);
                }
                Ok(None) => (),
                Err(error) => break Err(error),
            }
        };
        shared.shutdown();
        drop(send);
        result
    })
}

fn connection(mut stream: Stream, shared: &Shared) {
    let mut negotiated = false;
    let mut db = None;
    loop {
        let deadline = Instant::now() + FRAME_TIMEOUT;
        stream.set_deadline(deadline);
        let Ok(value) = read_frame::<Value>(&mut stream) else {
            break;
        };
        if value.get("requestId").is_some() && value.get("request_id").is_none() {
            let reply = legacy(shared, &mut db, &mut negotiated, value);
            if write_frame(&mut stream, &reply).is_err() {
                break;
            }
            continue;
        }
        let request_id = value["request_id"]
            .as_str()
            .filter(|id| outbox::valid_id(id))
            .unwrap_or_default()
            .to_owned();
        let result = match serde_json::from_value::<Request>(value) {
            Ok(request) if !request_id.is_empty() => {
                if request.protocol_version.major != VERSION.major
                    || (request.command == "Hello"
                        && request.payload["min_minor"].as_u64().unwrap_or(0)
                            > u64::from(VERSION.minor))
                    || (request.command != "Hello"
                        && request.protocol_version.minor > VERSION.minor)
                {
                    Err(Fault::new(
                        "VERSION_MISMATCH",
                        "unsupported IPC version",
                        false,
                    ))
                } else if request.command == "Hello" {
                    negotiated = true;
                    Ok(
                        json!({"version":VERSION,"capabilities":COMMANDS,"max_frame":notify_ipc::MAX_FRAME}),
                    )
                } else if !negotiated {
                    Err(Fault::new(
                        "HANDSHAKE_REQUIRED",
                        "send Hello before using commands",
                        false,
                    ))
                } else if shared.exit.load(Ordering::Acquire) {
                    Err(Fault::new("UNAVAILABLE", "daemon is stopping", true))
                } else {
                    dispatch(shared, &mut db, request)
                }
            }
            _ => Err(invalid("invalid IPC request envelope")),
        };
        if write_frame(&mut stream, &Response::new(request_id, result)).is_err() {
            break;
        }
        // The client reads the last response before closing; closing the server end early
        // can discard queued bytes on Windows named pipes.
    }
}

fn legacy(
    shared: &Shared,
    db: &mut Option<Connection>,
    negotiated: &mut bool,
    value: Value,
) -> Value {
    let Some(id) = value["requestId"]
        .as_str()
        .filter(|id| outbox::valid_id(id))
    else {
        return json!({"requestId":"","ok":false,"error":invalid("invalid legacy request ID")});
    };
    let result = match value["method"].as_str() {
        Some("hello") if value["params"]["major"] == VERSION.major => {
            *negotiated = true;
            Ok(json!({"major":VERSION.major,"minor":VERSION.minor,"capabilities":["event.ingest"]}))
        }
        Some("hello") => Err(Fault::new(
            "VERSION_MISMATCH",
            "unsupported IPC version",
            false,
        )),
        _ if !*negotiated => Err(Fault::new(
            "HANDSHAKE_REQUIRED",
            "send hello before using commands",
            false,
        )),
        _ if shared.exit.load(Ordering::Acquire) => {
            Err(Fault::new("UNAVAILABLE", "daemon is stopping", true))
        }
        Some("event.ingest") => legacy_ingest(shared, db, &value["params"]),
        _ => Err(Fault::new(
            "UNKNOWN_COMMAND",
            "unknown daemon command",
            false,
        )),
    };
    match result {
        Ok(payload) => json!({"requestId":id,"ok":true,"result":payload}),
        Err(error) => json!({"requestId":id,"ok":false,"error":error}),
    }
}

fn legacy_ingest(
    shared: &Shared,
    db: &mut Option<Connection>,
    params: &Value,
) -> Result<Value, Fault> {
    let event: notify_sources::Event = serde_json::from_value(params["event"].clone())
        .map_err(|_| invalid("legacy source event required"))?;
    let delay = event.delay_ms.min(86_400_000);
    let normalized = serde_json::to_vec(&event).map_err(|_| invalid("invalid legacy event"))?;
    let mut event = notify_watch::core_event(event);
    event.event_id = format!("p2:{:x}", Sha256::digest(normalized));
    let ready_at = if delay == 0 {
        0
    } else {
        event
            .timestamp
            .saturating_add(delay)
            .min(now_ms().saturating_add(86_400_000))
    };
    let job = Job {
        event,
        force: false,
        skip_dedupe: false,
        ready_at,
    };
    admit(shared, db, &job)
}

fn invalid(message: &str) -> Fault {
    Fault::new("INVALID_REQUEST", message, false)
}

fn storage_fault(error: io::Error) -> Fault {
    match error.kind() {
        io::ErrorKind::WouldBlock => Fault::new("BACKPRESSURE", "daemon storage busy", true),
        io::ErrorKind::InvalidInput => invalid("invalid event"),
        _ => Fault::new("INTERNAL", "daemon storage unavailable", true),
    }
}

fn database<'a>(
    shared: &Shared,
    db: &'a mut Option<Connection>,
) -> Result<&'a mut Connection, Fault> {
    if db.is_none() {
        *db = Some(shared.outbox.connection().map_err(storage_fault)?);
    }
    Ok(db.as_mut().expect("connection set"))
}

fn dispatch(
    shared: &Shared,
    db: &mut Option<Connection>,
    request: Request,
) -> Result<Value, Fault> {
    match request.command.as_str() {
        "Notify" => {
            let job: Job = serde_json::from_value(request.payload)
                .map_err(|_| invalid("normalized event required"))?;
            admit(shared, db, &job)
        }
        "TestNotification" => {
            let source = request.payload["source"].as_str().unwrap_or("claude");
            let title = request.payload["title"]
                .as_str()
                .unwrap_or("AI CLI daemon test");
            if !outbox::valid_id(source) || title.len() > 1024 {
                return Err(invalid("invalid test notification"));
            }
            let mut job = test_job(source, title.into());
            job.event.event_id =
                format!("test:{:x}", Sha256::digest(request.request_id.as_bytes()));
            job.event.timestamp = 0; // Retries of the same test request retain identical content.
            admit(shared, db, &job)
        }
        "GetStatus" => {
            let db = database(shared, db)?;
            let receipt = match request.payload.get("event_id") {
                Some(value) => {
                    let id = value
                        .as_str()
                        .filter(|id| outbox::valid_id(id))
                        .ok_or_else(|| invalid("invalid event ID"))?;
                    Outbox::status(db, id).map_err(storage_fault)?
                }
                None => Value::Null,
            };
            Ok(
                json!({"running":true,"pid":std::process::id(),"started_at":shared.started,
                "uptime_ms":now_ms().saturating_sub(shared.started),"pending":Outbox::pending(db).map_err(storage_fault)?,
                "config_revision":shared.config_revision.load(Ordering::Acquire),"watch":shared.watch_status(),"receipt":receipt}),
            )
        }
        "WatchStatus" => Ok(shared.watch_status()),
        "RegisterSession" => {
            let registration: Registration = serde_json::from_value(request.payload)
                .map_err(|_| invalid("invalid session registration"))?;
            if !outbox::valid_id(&registration.session_id)
                || !(1000..=3_600_000).contains(&registration.lease_ms)
                || registration
                    .watch
                    .sources
                    .iter()
                    .any(|id| !matches!(id.as_str(), "claude" | "codex" | "gemini"))
                || registration.watch.gemini_quiet_ms > 300_000
                || registration
                    .watch
                    .claude_quiet_ms
                    .is_some_and(|ms| ms > 300_000)
                || registration.watch.interval_ms > 86_400_000
            {
                return Err(invalid("invalid watch session or lease"));
            }
            if registration.native_desktop {
                if !cfg!(target_os = "macos") || !registration.watch.sources.is_empty() {
                    return Err(invalid(
                        "native desktop registration requires macOS and a separate session",
                    ));
                }
                shared.desktop.register(
                    &registration.session_id,
                    Duration::from_millis(registration.lease_ms),
                );
                return Ok(
                    json!({"session_id":registration.session_id,"lease_ms":registration.lease_ms}),
                );
            }
            let mut registry = shared.registry.lock().expect("registry");
            if registry.len() >= 256 && !registry.contains_key(&registration.session_id) {
                return Err(Fault::new(
                    "BACKPRESSURE",
                    "watch registration limit reached",
                    true,
                ));
            }
            let expires = Instant::now() + Duration::from_millis(registration.lease_ms);
            let unchanged = registry
                .get(&registration.session_id)
                .is_some_and(|entry| entry.watch == registration.watch);
            registry.insert(
                registration.session_id.clone(),
                RegistrationEntry {
                    watch: registration.watch,
                    expires,
                },
            );
            drop(registry);
            if !unchanged {
                shared.wake_watch();
            }
            Ok(json!({"session_id":registration.session_id,"lease_ms":registration.lease_ms}))
        }
        "UnregisterSession" => {
            let id = request.payload["session_id"]
                .as_str()
                .filter(|id| outbox::valid_id(id))
                .ok_or_else(|| invalid("invalid session ID"))?;
            shared.desktop.unregister(id);
            let removed = shared
                .registry
                .lock()
                .expect("registry")
                .remove(id)
                .is_some();
            if removed {
                shared.wake_watch();
            }
            Ok(json!({"removed":removed}))
        }
        "ReloadConfig" => {
            let mut profile = shared.profile.lock().expect("profile");
            *profile = profile
                .reload()
                .map_err(|_| invalid("settings could not be reloaded"))?;
            let revision = shared.config_revision.fetch_add(1, Ordering::AcqRel) + 1;
            drop(profile);
            shared.wake_watch();
            Ok(json!({"config_revision":revision}))
        }
        "TakeDesktopNotifications" => {
            let id = request.payload["session_id"]
                .as_str()
                .filter(|id| outbox::valid_id(id))
                .ok_or_else(|| invalid("invalid desktop session ID"))?;
            Ok(json!({"notices":shared.desktop.take(id)}))
        }
        "Shutdown" => {
            shared.shutdown();
            Ok(json!({"stopping":true}))
        }
        _ => Err(Fault::new(
            "UNKNOWN_COMMAND",
            "unknown daemon command",
            false,
        )),
    }
}

fn admit(shared: &Shared, db: &mut Option<Connection>, job: &Job) -> Result<Value, Fault> {
    // SQLite serializes writes across processes. Serialize local publishers first
    // so concurrent clients do not repeatedly contend for the WAL write lock.
    let _publish = shared.admission.lock().expect("outbox admission");
    let status = match Outbox::enqueue(database(shared, db)?, job).map_err(storage_fault)? {
        Admission::Accepted => {
            shared.signal();
            "accepted"
        }
        Admission::Duplicate => "duplicate",
        Admission::Conflict => {
            return Err(Fault::new(
                "CONFLICT",
                "event ID already refers to different content",
                false,
            ))
        }
        Admission::Full => {
            return Err(Fault::new(
                "BACKPRESSURE",
                "notification outbox is full",
                true,
            ))
        }
    };
    Ok(json!({"status":status,"event_id":job.event.event_id,"persisted":true}))
}

fn delivery_worker(shared: &Shared, maintain: bool) {
    let mut db = None;
    let mut prune_at = Instant::now();
    while !shared.exit.load(Ordering::Acquire) {
        let epoch = *shared.work_epoch.lock().expect("work epoch");
        let step = || -> io::Result<Duration> {
            let db = match db.as_ref() {
                Some(db) => db,
                None => return Err(io::Error::other("outbox connection unavailable")),
            };
            if maintain && Instant::now() >= prune_at {
                Outbox::prune(db)?;
            }
            let ids = Outbox::due(db)?;
            if !ids.is_empty() {
                let profile = shared.profile();
                for id in ids {
                    if shared.exit.load(Ordering::Acquire) {
                        break;
                    }
                    shared
                        .outbox
                        .process(db, &id, &profile, shared.desktop.sink())?;
                }
            }
            Outbox::delay(db)
        };
        let delay = if db.is_none() {
            db = shared.outbox.connection().ok();
            if db.is_some() {
                Duration::ZERO
            } else {
                Duration::from_secs(1)
            }
        } else {
            let delay = step().unwrap_or_else(|_| Duration::from_secs(1));
            if Instant::now() >= prune_at {
                prune_at = Instant::now() + Duration::from_secs(60);
            }
            delay
        };
        let guard = shared.work_epoch.lock().expect("work epoch");
        let _ = shared
            .notify_worker
            .wait_timeout_while(guard, delay, |count| {
                *count == epoch && !shared.exit.load(Ordering::Acquire)
            });
    }
}

fn watch_worker(shared: &Shared) {
    let mut current = None;
    let mut driver = None;
    let mut pending = VecDeque::new();
    let mut db = None;
    let mut log_prune_at = Instant::now();
    while !shared.exit.load(Ordering::Acquire) {
        let profile = shared.profile();
        let logger = Logger {
            profile: &profile,
            quiet: true,
        };
        let spec = shared.desired_watch(&profile);
        let settings = (!spec.sources.is_empty()).then(|| configuration(&profile, &spec));
        if current != settings {
            driver = settings
                .as_ref()
                .map(|(options, interval)| Driver::from_config(options.clone(), *interval));
            let mut status = shared.watcher.lock().expect("watcher");
            *status = WatchState {
                sources: spec.sources.iter().cloned().collect(),
                wake: driver
                    .as_ref()
                    .map(|driver| Box::new(driver.waker()) as Box<dyn Fn() + Send + Sync>),
                ..WatchState::default()
            };
            current = settings;
        }
        if let Some(driver) = driver.as_mut() {
            if Instant::now() >= log_prune_at {
                logger.prune();
                log_prune_at = Instant::now() + Duration::from_secs(3600);
            }
            if pending.is_empty() {
                pending.extend(
                    driver
                        .step(Duration::from_secs(1), |line| logger.line(line))
                        .into_iter()
                        .map(|event| {
                            let force = !matches!(event.kind, EventKind::TaskCompleted(_));
                            Job::new(event, force, false, 0)
                        }),
                );
            } else {
                thread::sleep(Duration::from_millis(250));
            }
            let mut status = shared.watcher.lock().expect("watcher");
            status.online = driver.online();
            status.roots = driver.roots();
        } else {
            thread::sleep(Duration::from_millis(100));
        }
        while let Some(job) = pending.front() {
            if admit(shared, &mut db, job).is_err() {
                break;
            }
            pending.pop_front();
        }
    }
    // Final best-effort persistence for the bounded update already read from Watch.
    for job in pending {
        if admit(shared, &mut db, &job).is_err() {
            break;
        }
    }
}
