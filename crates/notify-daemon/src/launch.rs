use crate::Profile;
use std::io;

#[cfg(unix)]
pub fn detach(profile: &Profile) -> io::Result<()> {
    use std::{
        os::unix::process::CommandExt,
        process::{Command, Stdio},
    };
    let mut command = Command::new(&profile.paths.exe);
    command
        .args(["daemon", "serve", "--data-dir"])
        .arg(&profile.paths.data_dir)
        .current_dir(&profile.paths.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // setsid is async-signal-safe and detaches the child from the invoking terminal.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    let mut child = command.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(windows)]
pub fn detach(profile: &Profile) -> io::Result<()> {
    use std::{ffi::OsStr, os::windows::ffi::OsStrExt, ptr::null};
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{
            CreateProcessW, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS, PROCESS_INFORMATION,
            STARTUPINFOW,
        },
    };
    let wide = |arg: &OsStr| arg.encode_wide().chain([0]).collect::<Vec<_>>();
    let exe = wide(profile.paths.exe.as_os_str());
    let cwd = wide(profile.paths.cwd.as_os_str());
    let mut command = Vec::new();
    quote(profile.paths.exe.as_os_str(), &mut command);
    command.extend(" daemon serve --data-dir ".encode_utf16());
    quote(profile.paths.data_dir.as_os_str(), &mut command);
    command.push(0);
    let startup = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..STARTUPINFOW::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    // Restrict inherited handles. A long-lived daemon must close the invoking CLI's
    // captured stdout and stderr immediately, including when used inside a pipeline.
    if unsafe {
        CreateProcessW(
            exe.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS,
            null(),
            cwd.as_ptr(),
            &startup,
            &mut process,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    unsafe {
        CloseHandle(process.hThread);
        CloseHandle(process.hProcess);
    }
    Ok(())
}

#[cfg(windows)]
fn quote(arg: &std::ffi::OsStr, command: &mut Vec<u16>) {
    use std::os::windows::ffi::OsStrExt;
    const QUOTE: u16 = b'"' as u16;
    const SLASH: u16 = b'\\' as u16;
    command.push(QUOTE);
    let mut slashes = 0;
    for unit in arg.encode_wide() {
        if unit == SLASH {
            slashes += 1;
            continue;
        }
        let count = if unit == QUOTE {
            slashes * 2 + 1
        } else {
            slashes
        };
        command.extend(std::iter::repeat_n(SLASH, count));
        command.push(unit);
        slashes = 0;
    }
    command.extend(std::iter::repeat_n(SLASH, slashes * 2));
    command.push(QUOTE);
}
