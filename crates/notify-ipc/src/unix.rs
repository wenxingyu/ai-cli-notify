use crate::remaining;
use socket2::{Domain, SockAddr, Socket, Type};
use std::{
    fs::{self, DirBuilder},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, FileTypeExt, MetadataExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub fn endpoint(key: &str) -> io::Result<PathBuf> {
    Ok(
        PathBuf::from(format!("/tmp/ai-reminder-{}", unsafe { libc::geteuid() }))
            .join(format!("{key}.sock")),
    )
}

fn private_parent(path: &Path, create: bool) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "IPC directory missing"))?;
    if create {
        match DirBuilder::new().mode(0o700).create(parent) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error),
        }
    }
    let meta = fs::symlink_metadata(parent)?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "IPC directory must be private and owned by the current user",
        ));
    }
    Ok(())
}

pub struct Listener {
    listener: UnixListener,
    path: PathBuf,
    identity: (u64, u64),
}

impl Listener {
    /// The caller must hold the profile singleton lock before binding.
    pub fn bind(path: &Path) -> io::Result<Self> {
        private_parent(path, true)?;
        match fs::symlink_metadata(path) {
            Ok(meta)
                if meta.file_type().is_socket() && meta.uid() == unsafe { libc::geteuid() } =>
            {
                match Stream::connect(path, Instant::now() + std::time::Duration::from_millis(100))
                {
                    Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
                        fs::remove_file(path)?
                    }
                    _ => {
                        return Err(io::Error::new(
                            io::ErrorKind::AddrInUse,
                            "IPC endpoint active",
                        ))
                    }
                }
            }
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "refusing to replace IPC endpoint",
                ))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
        let listener = UnixListener::bind(path)?;
        listener.set_nonblocking(true)?;
        let meta = fs::symlink_metadata(path)?;
        Ok(Self {
            listener,
            path: path.into(),
            identity: (meta.dev(), meta.ino()),
        })
    }

    pub fn accept(&mut self, timeout: Duration) -> io::Result<Option<Stream>> {
        let mut ready = libc::pollfd {
            fd: self.listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ready = unsafe {
            libc::poll(
                &mut ready,
                1,
                timeout.as_millis().clamp(1, i32::MAX as u128) as i32,
            )
        };
        if ready == 0 {
            return Ok(None);
        }
        if ready < 0 {
            let error = io::Error::last_os_error();
            return if error.kind() == io::ErrorKind::Interrupted {
                Ok(None)
            } else {
                Err(error)
            };
        }
        match self.listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                Ok(Some(Stream {
                    stream,
                    deadline: Instant::now(),
                }))
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(error) => Err(error),
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path)
            .is_ok_and(|meta| (meta.dev(), meta.ino()) == self.identity)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub struct Stream {
    stream: UnixStream,
    deadline: Instant,
}

impl Stream {
    pub fn connect(path: &Path, deadline: Instant) -> io::Result<Self> {
        private_parent(path, false)?;
        let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
        socket.set_nonblocking(true)?;
        if let Err(error) = socket.connect(&SockAddr::unix(path)?) {
            if error.raw_os_error() != Some(libc::EINPROGRESS) {
                return Err(error);
            }
            let mut item = libc::pollfd {
                fd: socket.as_raw_fd(),
                events: libc::POLLOUT,
                revents: 0,
            };
            loop {
                let wait = remaining(deadline)?.as_millis().clamp(1, i32::MAX as u128) as i32;
                match unsafe { libc::poll(&mut item, 1, wait) } {
                    0 => return Err(io::ErrorKind::TimedOut.into()),
                    result if result > 0 => break,
                    _ if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => (),
                    _ => return Err(io::Error::last_os_error()),
                }
            }
            if let Some(error) = socket.take_error()? {
                return Err(error);
            }
        }
        socket.set_nonblocking(false)?;
        let fd: std::os::fd::OwnedFd = socket.into();
        Ok(Self {
            stream: UnixStream::from(fd),
            deadline,
        })
    }

    pub fn set_deadline(&mut self, deadline: Instant) {
        self.deadline = deadline;
    }
}

impl Read for Stream {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.stream
            .set_read_timeout(Some(remaining(self.deadline)?))?;
        self.stream.read(bytes)
    }
}

impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.stream
            .set_write_timeout(Some(remaining(self.deadline)?))?;
        self.stream.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn rejects_public_parents_symlink_parents_and_endpoint_replacement() {
        let dir = tempfile::Builder::new()
            .prefix("ipc-")
            .tempdir_in("/tmp")
            .unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        let path = dir.path().join("socket");
        assert!(
            matches!(Listener::bind(&path), Err(error) if error.kind() == io::ErrorKind::PermissionDenied)
        );
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(dir.path(), &alias).unwrap();
        assert!(
            matches!(Listener::bind(&alias.join("socket")), Err(error) if error.kind() == io::ErrorKind::PermissionDenied)
        );
        fs::write(&path, b"unrelated").unwrap();
        assert!(
            matches!(Listener::bind(&path), Err(error) if error.kind() == io::ErrorKind::PermissionDenied)
        );
        assert_eq!(fs::read(&path).unwrap(), b"unrelated");
    }
}
