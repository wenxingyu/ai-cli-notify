use crate::{
    config, ClaimOutcome, ClaimStore, Error, Event, EventKind, InstallContext, Origin, Result,
    SourceId, Transport,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

#[derive(Clone, Copy, Debug)]
pub struct CompletionPolicy {
    pub enabled: bool,
    pub watch_only: bool,
    pub min_duration_ms: u64,
    pub force: bool,
    pub dedupe_ms: u64,
    pub skip_dedupe: bool,
}

impl Default for CompletionPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            watch_only: false,
            min_duration_ms: 0,
            force: false,
            dedupe_ms: 120_000,
            skip_dedupe: false,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Receipt {
    Accepted,
    Duplicate,
    Suppressed,
    TimingOnly,
}

/// Persist an event for a standalone consumer or send it to the local daemon.
/// This acknowledgement is for ingress, before actual notification delivery.
pub fn accept(ctx: &InstallContext, event: &Event, policy: CompletionPolicy) -> Result<Receipt> {
    if matches!(
        event.kind,
        EventKind::Started | EventKind::InputAcknowledged | EventKind::InputResolved
    ) {
        return Ok(Receipt::TimingOnly);
    }
    if !policy.enabled
        || (policy.watch_only
            && event.origin == Origin::Hook
            && matches!(
                event.source,
                SourceId::Claude | SourceId::Codex | SourceId::Gemini
            ))
    {
        return Ok(Receipt::Suppressed);
    }
    if !policy.force
        && policy.min_duration_ms > 0
        && event.kind == EventKind::Completed
        && event
            .duration_ms
            .is_none_or(|ms| ms < policy.min_duration_ms)
    {
        return Ok(Receipt::Suppressed);
    }

    let fingerprint = if policy.skip_dedupe {
        None
    } else {
        fingerprint(event)
    };
    if let Transport::Daemon(endpoint) = &ctx.transport {
        return send_to_daemon(endpoint, event, fingerprint.as_deref(), policy.dedupe_ms);
    }
    let spool = ctx.data_dir.join("source-inbox");
    fs::create_dir_all(&spool)?;
    let store = ClaimStore::new(
        ctx.data_dir.join("source-claims"),
        policy.dedupe_ms.max(30_000),
    );
    let claim = match &fingerprint {
        Some(key) => match store.acquire(key, crate::Clock::now().0)? {
            ClaimOutcome::Duplicate => return Ok(Receipt::Duplicate),
            ClaimOutcome::Acquired(claim) => Some(claim),
        },
        None => None,
    };
    let mut pending = tempfile::NamedTempFile::new_in(&spool)?;
    serde_json::to_writer(
        &mut pending,
        &json!({"version":1,"event":event,"fingerprint":fingerprint}),
    )?;
    pending.write_all(b"\n")?;
    pending.as_file().sync_all()?;
    let file = pending.path().with_extension("json");
    let accepted_at = crate::Clock::now().0;
    if let Some(claim) = &claim {
        claim.prepare_publish(&file, accepted_at)?;
    }
    pending
        .persist_noclobber(file)
        .map_err(|error| error.error)?;
    config::sync_directory(&spool)?;
    if let Some(claim) = claim {
        claim.commit(accepted_at)?;
    }
    Ok(Receipt::Accepted)
}

fn fingerprint(event: &Event) -> Option<String> {
    let key = event
        .dedupe_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty());
    if event.source == SourceId::Codex {
        if let Some(key) = key.filter(|key| key.starts_with("codex-complete:")) {
            return Some(key.to_owned());
        }
    }
    let content = if event.output.trim().is_empty() {
        event.task.as_deref().unwrap_or_default()
    } else {
        &event.output
    };
    let normalized = key
        .unwrap_or(content)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let normalized =
        String::from_utf16_lossy(&normalized.encode_utf16().take(240).collect::<Vec<_>>());
    if normalized.is_empty() {
        return None;
    }
    let cwd = event
        .cwd
        .as_deref()
        .filter(|_| key.is_none())
        .map(|p| {
            p.to_string_lossy()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase()
        })
        .unwrap_or_default();
    Some(format!("{}::{cwd}::{normalized}", event.source))
}

const MAX_FRAME: usize = 1024 * 1024;

fn write_frame(stream: &mut impl Write, frame: &Value) -> Result<()> {
    let frame = serde_json::to_vec(frame)?;
    if frame.len() > MAX_FRAME {
        return Err(Error::Invalid("IPC frame exceeds 1 MiB".into()));
    }
    stream.write_all(&(frame.len() as u32).to_be_bytes())?;
    stream.write_all(&frame)?;
    stream.flush()?;
    Ok(())
}
fn read_frame(stream: &mut impl Read) -> Result<Value> {
    let mut len = [0; 4];
    stream.read_exact(&mut len)?;
    let n = u32::from_be_bytes(len) as usize;
    if n == 0 || n > MAX_FRAME {
        return Err(Error::Invalid("invalid daemon IPC frame size".into()));
    }
    let mut buf = vec![0; n];
    stream.read_exact(&mut buf)?;
    Ok(serde_json::from_slice(&buf)?)
}

fn exchange(
    stream: &mut (impl Read + Write),
    event: &Event,
    key: Option<&str>,
    window_ms: u64,
) -> Result<Receipt> {
    write_frame(
        stream,
        &json!({"requestId":"hello","method":"hello","params":{"major":1,"minor":0,"capabilities":["event.ingest"]}}),
    )?;
    let hello = read_frame(stream)?;
    if hello["requestId"] != "hello" || hello["ok"] != true || hello["result"]["major"] != 1 {
        return Err(Error::Invalid(
            "daemon IPC version negotiation failed".into(),
        ));
    }
    write_frame(
        stream,
        &json!({"requestId":"event","method":"event.ingest",
        "params":{"event":event,"dedupeKey":key,"dedupeMs":window_ms}}),
    )?;
    let result = read_frame(stream)?;
    if result["requestId"] != "event" || result["ok"] != true {
        return Err(Error::Invalid(format!(
            "daemon rejected event: {}",
            result["error"]["code"].as_str().unwrap_or("unknown")
        )));
    }
    match result["result"]["status"].as_str() {
        Some("accepted") => Ok(Receipt::Accepted),
        Some("duplicate") => Ok(Receipt::Duplicate),
        Some("suppressed") => Ok(Receipt::Suppressed),
        _ => Err(Error::Invalid(
            "daemon returned an unrecognized event status".into(),
        )),
    }
}

#[cfg(unix)]
fn send_to_daemon(endpoint: &Path, event: &Event, key: Option<&str>, ms: u64) -> Result<Receipt> {
    use std::os::unix::net::UnixStream;
    let mut stream = UnixStream::connect(endpoint)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    exchange(&mut stream, event, key, ms)
}

#[cfg(windows)]
fn send_to_daemon(endpoint: &Path, event: &Event, key: Option<&str>, ms: u64) -> Result<Receipt> {
    if !endpoint.to_string_lossy().starts_with(r"\\.\pipe\") {
        return Err(Error::Invalid("expected a local Windows named pipe".into()));
    }
    let endpoint = endpoint.to_owned();
    let event = event.clone();
    let key = key.map(str::to_owned);
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let reply = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(endpoint)
            .map_err(Error::from)
            .and_then(|mut pipe| exchange(&mut pipe, &event, key.as_deref(), ms));
        let _ = send.send(reply);
    });
    receive
        .recv_timeout(Duration::from_secs(4))
        .map_err(|_| Error::Invalid("daemon IPC acknowledgement timed out".into()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(mut connection: impl Read + Write) {
        let hello = read_frame(&mut connection).unwrap();
        assert_eq!(hello["method"], "hello");
        write_frame(
            &mut connection,
            &json!({"requestId":"hello","ok":true,"result":{"major":1}}),
        )
        .unwrap();
        let ingest = read_frame(&mut connection).unwrap();
        assert_eq!(ingest["method"], "event.ingest");
        assert_eq!(ingest["params"]["dedupeKey"], "key");
        assert_eq!(ingest["params"]["event"]["source"], "codex");
        write_frame(
            &mut connection,
            &json!({"requestId":"event","ok":true,"result":{"status":"duplicate"}}),
        )
        .unwrap();
    }

    fn event() -> Event {
        Event::new(SourceId::Codex, Origin::Hook, EventKind::Completed, 1000)
    }

    #[cfg(unix)]
    #[test]
    fn native_unix_socket_negotiates_and_forwards_event() {
        use std::os::unix::net::UnixListener;
        let root = tempfile::Builder::new()
            .prefix("nh-")
            .tempdir_in("/tmp")
            .unwrap();
        let path = root.path().join("sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (connection, _) = listener.accept().unwrap();
            reply(connection);
        });
        assert_eq!(
            send_to_daemon(&path, &event(), Some("key"), 120_000).unwrap(),
            Receipt::Duplicate
        );
        server.join().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn native_windows_pipe_negotiates_and_forwards_event() {
        use std::os::windows::io::{AsRawHandle, FromRawHandle};
        use windows_sys::Win32::Foundation::{ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{FlushFileBuffers, PIPE_ACCESS_DUPLEX};
        use windows_sys::Win32::System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
        };
        let path = format!(
            r"\\.\pipe\notify-sources-test-{}-{}",
            std::process::id(),
            crate::Clock::now().0
        );
        let wide: Vec<_> = path.encode_utf16().chain([0]).collect();
        // The test owns both ends. The successful handle is transferred to File once.
        let handle = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                4096,
                4096,
                0,
                std::ptr::null(),
            )
        };
        assert_ne!(
            handle,
            INVALID_HANDLE_VALUE,
            "{}",
            std::io::Error::last_os_error()
        );
        let pipe = unsafe { fs::File::from_raw_handle(handle) };
        let server = std::thread::spawn(move || {
            let connected = unsafe { ConnectNamedPipe(pipe.as_raw_handle(), std::ptr::null_mut()) };
            if connected == 0 {
                assert_eq!(
                    std::io::Error::last_os_error().raw_os_error(),
                    Some(ERROR_PIPE_CONNECTED as i32)
                );
            }
            reply(&pipe);
            // A server closing the pipe can discard buffered response bytes.
            assert_ne!(unsafe { FlushFileBuffers(pipe.as_raw_handle()) }, 0);
        });
        assert_eq!(
            send_to_daemon(Path::new(&path), &event(), Some("key"), 120_000).unwrap(),
            Receipt::Duplicate
        );
        server.join().unwrap();
    }
}
