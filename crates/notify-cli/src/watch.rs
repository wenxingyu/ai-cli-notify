use crate::{
    args::{flag, WatchArgs},
    runtime::Runtime,
};
use notify_core::Session;
use notify_daemon::watch::{Driver, Logger, Spec};
use notify_ipc::{call, Request};
use notify_types::{Notification, NotificationKind};
use serde_json::json;
use std::{
    io,
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn run(runtime: &Runtime, args: WatchArgs) -> Result<()> {
    let profile = runtime.profile();
    let spec = Spec {
        sources: Spec::sources(&args.sources),
        interval_ms: args.interval_ms,
        gemini_quiet_ms: args.gemini_quiet_ms,
        claude_quiet_ms: args.claude_quiet_ms,
    };
    let id = format!("watch-{}-{}", std::process::id(), notify_types::now_ms());
    let registration = Request::new(
        &id,
        "RegisterSession",
        json!({"session_id":id,"watch":spec,"lease_ms":12000}),
    );
    let managed = runtime.settings.daemon().mode.as_deref() != Some("standalone");
    let logger = Logger {
        profile: &profile,
        quiet: flag(&args.quiet),
    };
    let (signal, stop) = mpsc::sync_channel(1);
    ctrlc::set_handler(move || {
        let _ = signal.try_send(());
    })
    .map_err(io::Error::other)?;
    std::thread::scope(|threads| -> Result<()> {
        let (send, receive) = mpsc::sync_channel(256);
        let receive = Arc::new(Mutex::new(receive));
        for _ in 0..2 {
            let receive = Arc::clone(&receive);
            let logger = &logger;
            threads.spawn(move || loop {
                let note = {
                    let queue = receive.lock().unwrap_or_else(|error| error.into_inner());
                    queue.recv()
                };
                let Ok(note) = note else { break };
                deliver(runtime, logger, note);
            });
        }
        let mut driver = None;
        let mut registered = false;
        let mut attach_at = Instant::now();
        while stop.try_recv().is_err() {
            if managed && Instant::now() >= attach_at {
                attach_at = Instant::now() + Duration::from_secs(3);
                match call(
                    &profile.endpoint()?,
                    &registration,
                    Duration::from_millis(300),
                ) {
                    Ok(reply) if reply.success => {
                        if !registered {
                            logger.line(&format!("watching sources={} (daemon)", args.sources));
                        }
                        registered = true;
                        driver = None;
                    }
                    Ok(reply) => {
                        notify_daemon::successful(reply)?;
                    }
                    Err(error) if notify_daemon::unavailable(&error) => {
                        registered = profile.locked()?;
                    }
                    Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                        registered = false;
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            if registered {
                driver = None;
                if stop.recv_timeout(Duration::from_millis(250)).is_ok() {
                    break;
                }
                continue;
            }
            let watcher = driver.get_or_insert_with(|| {
                logger.prune();
                logger.line(&format!("watching sources={} intervalMs={} geminiQuietMs={} claudeQuietMs={} (standalone)",
                    args.sources, args.interval_ms, args.gemini_quiet_ms,
                    args.claude_quiet_ms.map_or_else(|| "default".into(), |n| n.to_string())));
                Driver::new(&profile, &spec)
            });
            for event in watcher.step(Duration::from_secs(1), |message| logger.line(message)) {
                if let Some(note) = Session::default().apply(&event) {
                    if send.send(note).is_err() {
                        return Ok(());
                    }
                }
            }
        }
        if registered {
            let _ = profile.request("UnregisterSession", json!({"session_id":id}));
        }
        Ok(())
    })
}

fn deliver(runtime: &Runtime, logger: &Logger, note: Notification) {
    let report = runtime.deliver(&note, note.kind != NotificationKind::Complete, false, true);
    match report {
        Ok(report) => {
            let message = if let Some(reason) = report.reason {
                format!("skipped: {reason}")
            } else {
                let mut status = format!(
                    "sent: {}/{}",
                    report.results.iter().filter(|result| result.ok).count(),
                    report.results.len()
                );
                for result in report.results.iter().filter(|result| !result.ok) {
                    if let Some(error) = &result.error {
                        status.push_str(&format!(" {}: {error}", result.channel));
                    }
                }
                status
            };
            logger.line(&format!("[watch][{}] {message}", note.source));
        }
        Err(error) => logger.line(&format!("[watch][{}] delivery error: {error}", note.source)),
    }
}
