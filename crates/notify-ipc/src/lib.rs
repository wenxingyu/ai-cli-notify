//! Local, same-user framed IPC for the optional notification daemon.
#[cfg(unix)]
#[path = "unix.rs"]
mod native;
#[cfg(windows)]
#[path = "windows.rs"]
mod native;

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub const MAX_FRAME: usize = 1024 * 1024;
pub const VERSION: Version = Version { major: 1, minor: 0 };
pub const HOOK_TIMEOUT: Duration = Duration::from_millis(450);
pub const COMMANDS: &[&str] = &[
    "Notify",
    "RegisterSession",
    "UnregisterSession",
    "WatchStatus",
    "GetStatus",
    "TestNotification",
    "ReloadConfig",
    "Shutdown",
    "TakeDesktopNotifications",
];

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Version {
    pub major: u16,
    pub minor: u16,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Request {
    pub protocol_version: Version,
    pub request_id: String,
    pub command: String,
    #[serde(default)]
    pub payload: Value,
}

impl Request {
    pub fn new(id: impl Into<String>, command: &str, payload: Value) -> Self {
        Self {
            protocol_version: VERSION,
            request_id: id.into(),
            command: command.into(),
            payload,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Fault {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

impl Fault {
    pub fn new(code: &str, message: &str, retryable: bool) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Response {
    pub protocol_version: Version,
    pub request_id: String,
    pub success: bool,
    pub error: Option<Fault>,
    pub payload: Value,
}

impl Response {
    pub fn new(request_id: String, result: Result<Value, Fault>) -> Self {
        match result {
            Ok(payload) => Self {
                protocol_version: VERSION,
                request_id,
                success: true,
                error: None,
                payload,
            },
            Err(error) => Self {
                protocol_version: VERSION,
                request_id,
                success: false,
                error: Some(error),
                payload: Value::Null,
            },
        }
    }
}

pub fn path_key(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    // Namespace the same profile before and after first use, including with a
    // symlinked or differently normalized parent directory.
    let canonical = absolute
        .ancestors()
        .find_map(|ancestor| {
            let tail = absolute.strip_prefix(ancestor).ok()?;
            let mut root = ancestor.canonicalize().ok()?;
            if !tail.as_os_str().is_empty() {
                root.push(tail);
            }
            Some(root)
        })
        .unwrap_or(absolute);
    #[cfg(windows)]
    let bytes = {
        let path = canonical.to_string_lossy();
        if let Some(network) = path.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{network}").to_lowercase().into_bytes()
        } else {
            path.strip_prefix(r"\\?\")
                .unwrap_or(&path)
                .to_lowercase()
                .into_bytes()
        }
    };
    #[cfg(unix)]
    let bytes = std::os::unix::ffi::OsStrExt::as_bytes(canonical.as_os_str());
    format!("{:x}", Sha256::digest(bytes))[..32].into()
}

pub fn endpoint(data_dir: &Path) -> io::Result<PathBuf> {
    native::endpoint(&path_key(data_dir))
}

pub fn read_frame<T: DeserializeOwned>(stream: &mut impl Read) -> io::Result<T> {
    let mut prefix = [0; 4];
    stream.read_exact(&mut prefix)?;
    let size = u32::from_be_bytes(prefix) as usize;
    if size == 0 || size > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid IPC frame size",
        ));
    }
    let mut bytes = vec![0; size];
    stream.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid IPC JSON"))
}

pub fn write_frame(stream: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    if bytes.len() > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "IPC frame exceeds 1 MiB",
        ));
    }
    let mut frame = Vec::with_capacity(4 + bytes.len());
    frame.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    frame.extend(bytes);
    stream.write_all(&frame)
}

#[cfg(windows)]
pub use native::{current_sid as user_identity, verify_private_directory};
pub use native::{Listener, Stream};

pub struct Client(Stream);

impl Client {
    pub fn connect(endpoint: &Path, deadline: Instant) -> io::Result<Self> {
        let mut client = Self(Stream::connect(endpoint, deadline)?);
        let response = client.request(
            &Request::new("hello", "Hello", json!({"min_minor":0})),
            deadline,
        )?;
        if !response.success || response.protocol_version.major != VERSION.major {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "daemon IPC version negotiation failed",
            ));
        }
        Ok(client)
    }

    pub fn request(&mut self, request: &Request, deadline: Instant) -> io::Result<Response> {
        self.0.set_deadline(deadline);
        write_frame(&mut self.0, request)?;
        let response: Response = read_frame(&mut self.0)?;
        if response.request_id != request.request_id || response.success == response.error.is_some()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid IPC reply",
            ));
        }
        Ok(response)
    }
}

pub fn call(endpoint: &Path, request: &Request, timeout: Duration) -> io::Result<Response> {
    let deadline = Instant::now() + timeout;
    Client::connect(endpoint, deadline)?.request(request, deadline)
}

pub(crate) fn remaining(deadline: Instant) -> io::Result<Duration> {
    let duration = deadline.saturating_duration_since(Instant::now());
    if duration.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "IPC deadline elapsed",
        ));
    }
    Ok(duration)
}

#[cfg(test)]
mod tests {
    #[test]
    fn profile_key_is_stable_across_directory_creation() {
        let parent = tempfile::tempdir().unwrap();
        let profile = parent.path().join("profile 配置");
        let before = super::path_key(&profile);
        std::fs::create_dir(&profile).unwrap();
        assert_eq!(super::path_key(&profile), before);
    }
}
