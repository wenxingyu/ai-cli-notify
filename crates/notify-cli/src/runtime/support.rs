use super::{emit_json, Result, HOOK_LIMIT};
use crate::args::{flag, Autostart, DaemonAction, OpenArgs};
use notify_config::Paths;
use notify_sources::HookStatus;
use serde_json::{json, Value};
use std::{
    io::{self, Read},
    path::Path,
    process::{Command as Process, Stdio},
    time::{Duration, Instant},
};

#[cfg(windows)]
pub(super) fn cmd_quote(value: &str) -> String {
    if value
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '"' | '&' | '|' | '<' | '>'))
        || value.is_empty()
    {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

pub(super) fn hook_status(status: HookStatus) -> Value {
    let mut value = json!({"installed":status.installed,"settingsPath":status.settings_path});
    if let Some(enabled) = status.hooks_enabled {
        value["hooksEnabled"] = json!(enabled);
    }
    if let Some(Value::Object(details)) = status.details {
        value.as_object_mut().expect("object").extend(details);
    }
    value
}

pub(super) fn daemon(profile: notify_daemon::Profile, action: DaemonAction) -> Result<u8> {
    use notify_daemon::{service, successful, unavailable};
    use service::Action;
    let (result, exit) = match action {
        DaemonAction::Serve => {
            notify_daemon::run_server(profile)?;
            return Ok(0);
        }
        DaemonAction::Start => (profile.start()?, 0),
        DaemonAction::Stop => {
            let value = profile.stop()?;
            let exit = u8::from(value["running"] == true);
            (value, exit)
        }
        DaemonAction::Restart => {
            if profile.stop()?["running"] == true {
                return Err(io::Error::other("daemon shutdown still in progress").into());
            }
            (profile.start()?, 0)
        }
        DaemonAction::Status { ref event_id } => match profile.request(
            "GetStatus",
            event_id
                .as_ref()
                .map_or(Value::Null, |id| json!({"event_id":id})),
        ) {
            Ok(reply) => (successful(reply)?, 0),
            Err(error) if unavailable(&error) => {
                let live = profile.locked()?;
                (json!({"running":live,"reachable":false}), 0)
            }
            Err(error) => return Err(error.into()),
        },
        DaemonAction::Health => match profile.request("GetStatus", Value::Null) {
            Ok(reply) => {
                let status = successful(reply)?;
                (json!({"healthy":true,"status":status}), 0)
            }
            Err(error) if unavailable(&error) => {
                (json!({"healthy":false,"running":profile.locked()?}), 1)
            }
            Err(error) => return Err(error.into()),
        },
        DaemonAction::Install => (service::control(&profile, Action::Install)?, 0),
        DaemonAction::Uninstall => (service::control(&profile, Action::Uninstall)?, 0),
        DaemonAction::Autostart { mode } => (
            service::control(
                &profile,
                match mode {
                    Autostart::Status => Action::Status,
                    Autostart::On => Action::Enable,
                    Autostart::Off => Action::Disable,
                },
            )?,
            0,
        ),
        DaemonAction::ReloadConfig => (
            successful(profile.request("ReloadConfig", Value::Null)?)?,
            0,
        ),
        DaemonAction::WatchStatus => (successful(profile.request("WatchStatus", Value::Null)?)?, 0),
        DaemonAction::TestNotification { source, title } => (
            successful(
                profile.request("TestNotification", json!({"source":source,"title":title}))?,
            )?,
            0,
        ),
    };
    emit_json(&result, false)?;
    Ok(exit)
}

pub(super) fn read_hook(timeout: u64) -> io::Result<Option<Value>> {
    let (tx, rx) = std::sync::mpsc::sync_channel(4);
    std::thread::spawn(move || {
        let mut stdin = io::stdin().lock();
        let mut chunk = [0; 8192];
        loop {
            match stdin.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    if tx.send(Ok(chunk[..n].to_vec())).is_err() {
                        break;
                    }
                }
                Err(error) => {
                    let _ = tx.send(Err(error));
                    break;
                }
            }
        }
    });
    let mut bytes = Vec::new();
    let bound = Duration::from_millis(timeout.clamp(1, 120_000));
    let deadline = Instant::now() + bound;
    while let Ok(chunk) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        bytes.extend(chunk?);
        if bytes.len() > HOOK_LIMIT {
            return Err(io::Error::other("hook input exceeds 1 MiB"));
        }
    }
    Ok(serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(Value::is_object))
}

pub(super) fn open(paths: &Paths, args: OpenArgs, watch: bool) -> Result<u8> {
    let log = watch.then(|| paths.latest_log()).flatten();
    let log_ready = log.is_some();
    let path = if watch {
        log.unwrap_or_else(|| paths.data_dir.clone())
    } else {
        args.positional
            .or(args.path)
            .ok_or_else(|| io::Error::other("missing file path"))?
    };
    let target = paths.cwd.join(path);
    if !target.exists() {
        return Err(io::Error::other(format!("File does not exist: {}", target.display())).into());
    }
    start_opener(&target, log_ready || flag(&args.text))?;
    let result = if watch {
        json!({"ok":true,"logReady":log_ready})
    } else {
        json!({"ok":true})
    };
    emit_json(&result, false)?;
    Ok(0)
}
fn start_opener(path: &Path, text: bool) -> io::Result<()> {
    let exec = if cfg!(windows) {
        if text {
            "notepad.exe"
        } else {
            "explorer.exe"
        }
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    Process::new(exec)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}
