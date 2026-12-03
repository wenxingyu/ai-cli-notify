use crate::remaining;
use std::{
    ffi::{c_void, OsStr},
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        LocalFree, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_BUSY,
        ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, HANDLE, INVALID_HANDLE_VALUE,
        WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        },
        GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
        TOKEN_USER,
    },
    Storage::FileSystem::{
        ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
        PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
    },
    System::{
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId,
            PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
        },
        Threading::{
            CreateEventW, GetCurrentProcess, OpenProcess, OpenProcessToken, ResetEvent,
            WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
        },
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
    },
};

pub fn endpoint(key: &str) -> io::Result<PathBuf> {
    Ok(PathBuf::from(format!(
        r"\\.\pipe\ai-reminder-{}-{key}",
        current_sid()?
    )))
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

pub fn current_sid() -> io::Result<String> {
    sid(unsafe { GetCurrentProcess() })
}

pub fn verify_private_directory(path: &Path, sid: &str) -> io::Result<()> {
    use windows_sys::Win32::Security::{
        Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT},
        GetAce, GetSecurityDescriptorControl, ACCESS_ALLOWED_ACE, ACL, DACL_SECURITY_INFORMATION,
        OWNER_SECURITY_INFORMATION, SE_DACL_PROTECTED,
    };
    let name = wide(path.as_os_str());
    let mut owner = null_mut();
    let mut acl: *mut ACL = null_mut();
    let mut descriptor = null_mut();
    let status = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let mut control = 0;
    let mut revision = 0;
    let mut ace: *mut c_void = null_mut();
    // Verify ownership and the single inheritable allow ACE installed at creation.
    let valid = unsafe {
        !owner.is_null()
            && !acl.is_null()
            && (*acl).AceCount == 1
            && GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) != 0
            && control & SE_DACL_PROTECTED != 0
            && GetAce(acl, 0, &mut ace) != 0
            && !ace.is_null()
            && (*ace.cast::<ACCESS_ALLOWED_ACE>()).Header.AceType == 0
            && (*ace.cast::<ACCESS_ALLOWED_ACE>()).Header.AceFlags & 3 == 3
            && sid_text(owner).is_ok_and(|owner| owner == sid)
            && sid_text(std::ptr::addr_of_mut!((*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart).cast())
                .is_ok_and(|owner| owner == sid)
    };
    unsafe { LocalFree(descriptor) };
    if valid {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "daemon data directory ACL is not private",
        ))
    }
}

fn sid(process: *mut c_void) -> io::Result<String> {
    let mut token = null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut size = 0;
    unsafe { GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut size) };
    if size == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut storage = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            storage.as_mut_ptr().cast(),
            size,
            &mut size,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let user = unsafe { &*storage.as_ptr().cast::<TOKEN_USER>() };
    sid_text(user.User.Sid)
}

fn sid_text(sid: *mut c_void) -> io::Result<String> {
    let mut string = null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut string) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let length = (0..)
        .take_while(|i| unsafe { *string.add(*i) } != 0)
        .count();
    let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(string, length) });
    unsafe { LocalFree(string.cast()) };
    Ok(sid)
}

pub struct Listener {
    name: Vec<u16>,
    security: Vec<u16>,
    waiting: Option<File>,
    event: OwnedHandle,
    connecting: Option<Box<OVERLAPPED>>,
}

impl Listener {
    pub fn bind(path: &Path) -> io::Result<Self> {
        validate(path)?;
        let mut listener = Self {
            name: wide(path.as_os_str()),
            security: wide(OsStr::new(&format!("D:P(A;;GA;;;{})", current_sid()?))),
            waiting: None,
            event: event()?,
            connecting: None,
        };
        listener.waiting = Some(listener.instance(true)?);
        Ok(listener)
    }

    fn instance(&self, first: bool) -> io::Result<File> {
        let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                self.security.as_ptr(),
                1,
                &mut descriptor,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let security = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let access = PIPE_ACCESS_DUPLEX
            | FILE_FLAG_OVERLAPPED
            | if first {
                FILE_FLAG_FIRST_PIPE_INSTANCE
            } else {
                0
            };
        let handle = unsafe {
            CreateNamedPipeW(
                self.name.as_ptr(),
                access,
                PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS,
                64,
                65536,
                65536,
                0,
                &security,
            )
        };
        let outcome = if handle == INVALID_HANDLE_VALUE {
            Err(io::Error::last_os_error())
        } else {
            Ok(unsafe { File::from_raw_handle(handle) })
        };
        unsafe { LocalFree(descriptor) };
        outcome
    }

    pub fn accept(&mut self, timeout: Duration) -> io::Result<Option<Stream>> {
        let handle = self
            .waiting
            .as_ref()
            .expect("listening pipe")
            .as_raw_handle();
        if self.connecting.is_none() {
            let mut operation = Box::new(overlapped(&self.event)?);
            if unsafe { ConnectNamedPipe(handle, operation.as_mut()) } == 0 {
                let error = io::Error::last_os_error();
                match error.raw_os_error().map(|code| code as u32) {
                    Some(ERROR_IO_PENDING) => self.connecting = Some(operation),
                    Some(ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED) => {
                        self.waiting = Some(self.instance(false)?);
                        return Ok(None);
                    }
                    Some(ERROR_PIPE_CONNECTED) => (),
                    _ => return Err(error),
                }
            }
        }
        if let Some(operation) = self.connecting.as_ref() {
            if !wait(&self.event, timeout)? {
                return Ok(None);
            }
            let outcome = completed(handle, operation, false);
            self.connecting = None;
            if let Err(error) = outcome {
                if !disconnected(&error) {
                    return Err(error);
                }
                self.waiting = Some(self.instance(false)?);
                return Ok(None);
            }
        }
        let next = self.instance(false)?;
        let connected = self.waiting.replace(next).expect("connected pipe");
        Stream::new(connected, Instant::now()).map(Some)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let (Some(file), Some(operation)) = (&self.waiting, &self.connecting) {
            cancel(file.as_raw_handle(), operation);
        }
    }
}

fn event() -> io::Result<OwnedHandle> {
    let handle = unsafe { CreateEventW(null(), 1, 0, null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn overlapped(event: &OwnedHandle) -> io::Result<OVERLAPPED> {
    if unsafe { ResetEvent(event.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(OVERLAPPED {
        hEvent: event.as_raw_handle(),
        ..OVERLAPPED::default()
    })
}

fn wait(event: &OwnedHandle, timeout: Duration) -> io::Result<bool> {
    let ms = timeout
        .as_nanos()
        .div_ceil(1_000_000)
        .min(u32::MAX as u128 - 1) as u32;
    match unsafe { WaitForSingleObject(event.as_raw_handle(), ms) } {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => Ok(false),
        _ => Err(io::Error::last_os_error()),
    }
}

fn completed(handle: HANDLE, operation: &OVERLAPPED, block: bool) -> io::Result<usize> {
    let mut count = 0;
    if unsafe { GetOverlappedResult(handle, operation, &mut count, i32::from(block)) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(count as usize)
}

fn cancel(handle: HANDLE, operation: &OVERLAPPED) {
    // The OS may still access the OVERLAPPED and its buffer after cancellation is requested.
    unsafe { CancelIoEx(handle, operation) };
    let _ = completed(handle, operation, true);
}

fn disconnected(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error().map(|code| code as u32),
        Some(ERROR_NO_DATA | ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED)
    )
}

fn validate(path: &Path) -> io::Result<()> {
    if path.to_str().is_some_and(|value| {
        value
            .strip_prefix(r"\\.\pipe\")
            .is_some_and(|name| !name.is_empty() && !name.contains(['\\', '/', '\0']))
    }) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a local Windows named pipe",
        ))
    }
}

pub struct Stream {
    file: File,
    event: OwnedHandle,
    deadline: Instant,
}

impl Stream {
    pub fn connect(path: &Path, deadline: Instant) -> io::Result<Self> {
        validate(path)?;
        let file = loop {
            match OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(FILE_FLAG_OVERLAPPED)
                .security_qos_flags(SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION)
                .open(path)
            {
                Ok(file) => break file,
                Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                    thread::sleep(remaining(deadline)?.min(Duration::from_millis(2)))
                }
                Err(error) => return Err(error),
            }
        };
        let mut pid = 0;
        if unsafe { GetNamedPipeServerProcessId(file.as_raw_handle(), &mut pid) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let process = unsafe { OwnedHandle::from_raw_handle(process) };
        if sid(process.as_raw_handle())? != current_sid()? {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "IPC server belongs to another user",
            ));
        }
        Self::new(file, deadline)
    }

    fn new(file: File, deadline: Instant) -> io::Result<Self> {
        Ok(Self {
            file,
            event: event()?,
            deadline,
        })
    }

    pub fn set_deadline(&mut self, deadline: Instant) {
        self.deadline = deadline;
    }

    fn transfer(
        &mut self,
        invoke: impl FnOnce(HANDLE, *mut u32, *mut OVERLAPPED) -> i32,
    ) -> io::Result<usize> {
        remaining(self.deadline)?;
        let handle = self.file.as_raw_handle();
        let mut count = 0;
        let mut operation = overlapped(&self.event)?;
        if invoke(handle, &mut count, &mut operation) != 0 {
            return Ok(count as usize);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
            return Err(error);
        }

        match remaining(self.deadline).and_then(|timeout| wait(&self.event, timeout)) {
            Ok(true) => completed(handle, &operation, false),
            other => {
                cancel(handle, &operation);
                other.and(Err(io::ErrorKind::TimedOut.into()))
            }
        }
    }
}

impl Read for Stream {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        match self.transfer(|handle, count, operation| unsafe {
            ReadFile(
                handle,
                bytes.as_mut_ptr(),
                bytes.len().min(u32::MAX as usize) as u32,
                count,
                operation,
            )
        }) {
            Err(error) if disconnected(&error) => Ok(0),
            other => other,
        }
    }
}

impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        self.transfer(|handle, count, operation| unsafe {
            WriteFile(
                handle,
                bytes.as_ptr(),
                bytes.len().min(u32::MAX as usize) as u32,
                count,
                operation,
            )
        })
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
