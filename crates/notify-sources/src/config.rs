use fs2::FileExt;
use serde_json::{Map, Value};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Json(serde_json::Error),
    Invalid(String),
    Conflict(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => e.fmt(f),
            Self::Json(e) => e.fmt(f),
            Self::Invalid(e) | Self::Conflict(e) => f.write_str(e),
        }
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::Json(e)
    }
}

pub(crate) fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.file_type().is_file() => {
            return Err(Error::Conflict(format!(
                "not a regular file: {}",
                path.display()
            )));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(_) => {}
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 16 * 1024 * 1024 {
        return Err(Error::Invalid(format!(
            "configuration exceeds 16 MiB: {}",
            path.display()
        )));
    }
    Ok(Some(bytes))
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Value> {
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    let value: Value = serde_json::from_slice(bytes)?;
    if !value.is_object() {
        return Err(Error::Invalid("configuration must be a JSON object".into()));
    }
    Ok(value)
}

pub(crate) fn read_json(path: &Path) -> Result<Option<Value>> {
    read(path)?.map(|raw| decode(&raw)).transpose()
}

pub(crate) fn encode(value: &Value) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub(crate) fn sibling(path: &Path, suffix: &str) -> Result<PathBuf> {
    let mut name = path
        .file_name()
        .ok_or_else(|| Error::Invalid("missing file name".into()))?
        .to_os_string();
    name.push(suffix);
    Ok(path.with_file_name(name))
}

pub(crate) fn lock(path: &Path) -> Result<File> {
    if fs::symlink_metadata(path).is_ok_and(|meta| !meta.file_type().is_file()) {
        return Err(Error::Conflict(format!(
            "unsafe lock file: {}",
            path.display()
        )));
    }
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    FileExt::lock_exclusive(&file)?;
    Ok(file)
}

pub(crate) fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub(crate) fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    publish(path, bytes, false)
}

fn publish(path: &Path, bytes: &[u8], create_only: bool) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| Error::Invalid("missing parent directory".into()))?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    if let Ok(existing) = fs::symlink_metadata(path) {
        if !existing.file_type().is_file() {
            return Err(Error::Conflict(format!(
                "not a regular file: {}",
                path.display()
            )));
        }
        file.as_file().set_permissions(existing.permissions())?;
    }
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    if create_only {
        file.persist_noclobber(path).map_err(|e| e.error)?;
    } else {
        file.persist(path).map_err(|e| e.error)?;
    }
    sync_directory(dir)
}

pub(crate) fn edit(
    path: &Path,
    create_parent: bool,
    update: impl FnOnce(Option<&[u8]>) -> Result<Option<Vec<u8>>>,
) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| Error::Invalid("missing parent directory".into()))?;
    if create_parent {
        fs::create_dir_all(parent)?;
    }
    if !parent.exists() {
        return Ok(());
    }
    let _lock = lock(&sibling(path, ".notify.lock")?)?;
    let before = read(path)?;
    let after = update(before.as_deref())?;
    if after == before {
        return Ok(());
    }
    if read(path)? != before {
        return Err(Error::Conflict(format!(
            "configuration changed during edit: {}",
            path.display()
        )));
    }
    if let Some(bytes) = &before {
        replace(&sibling(path, ".notify.bak")?, bytes)?;
    }
    if read(path)? != before {
        return Err(Error::Conflict(format!(
            "configuration changed during backup: {}",
            path.display()
        )));
    }
    match after {
        Some(bytes) => publish(path, &bytes, before.is_none()),
        None => {
            fs::remove_file(path)?;
            sync_directory(parent)
        }
    }
}

pub(crate) fn edit_json(
    path: &Path,
    install: bool,
    update: impl FnOnce(&mut Value) -> Result<()>,
) -> Result<()> {
    edit(path, install, |before| {
        if before.is_none() && !install {
            return Ok(None);
        }
        let mut root = before
            .map(decode)
            .transpose()?
            .unwrap_or_else(|| Value::Object(Map::new()));
        let old = root.clone();
        update(&mut root)?;
        if root == old {
            return Ok(before.map(<[u8]>::to_vec));
        }
        Ok(Some(encode(&root)?))
    })
}

pub(crate) fn object_mut<'a>(root: &'a mut Value, key: &str) -> Result<&'a mut Map<String, Value>> {
    root.as_object_mut()
        .ok_or_else(|| Error::Invalid("invalid parent object".into()))?
        .entry(key)
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| Error::Conflict(format!("{key} must be an object")))
}

pub(crate) fn run_bounded(
    command: &mut std::process::Command,
    seconds: u64,
) -> Result<std::process::Output> {
    use std::process::{Output, Stdio};
    use std::time::{Duration, Instant};
    let stdout = tempfile::NamedTempFile::new()?;
    let stderr = tempfile::NamedTempFile::new()?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(stdout.reopen()?)
        .stderr(stderr.reopen()?)
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::Io(io::Error::new(
                io::ErrorKind::TimedOut,
                "integration command timed out",
            )));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let read_output = |file: &tempfile::NamedTempFile| -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        File::open(file.path())?
            .take(2 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > 2 * 1024 * 1024 {
            return Err(Error::Invalid(
                "integration command produced too much output".into(),
            ));
        }
        Ok(bytes)
    };
    Ok(Output {
        status,
        stdout: read_output(&stdout)?,
        stderr: read_output(&stderr)?,
    })
}
