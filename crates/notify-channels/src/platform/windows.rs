mod popup;

pub use popup::run_windows_popup;

use super::{DesktopCard, Problem};
use notify_config::{Environment, Settings};
use std::{
    io::{self, Read, Write},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, GetLastError, SetHandleInformation, ERROR_ACCESS_DENIED, HANDLE_FLAG_INHERIT,
        HWND, LPARAM, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Media::Multimedia::mciSendStringW,
    System::{
        Diagnostics::Debug::Beep,
        Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD},
        Threading::{
            CreateProcessW, DeleteProcThreadAttributeList, InitializeProcThreadAttributeList,
            OpenProcess, QueryFullProcessImageNameW, TerminateProcess, UpdateProcThreadAttribute,
            WaitForSingleObject, CREATE_NO_WINDOW, EXTENDED_STARTUPINFO_PRESENT,
            PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTF_USESTDHANDLES, STARTUPINFOEXW,
        },
    },
    UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    },
};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn is_popup_host(path: &Path) -> bool {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(|stem| {
            stem.eq_ignore_ascii_case("ai-reminder") || stem.eq_ignore_ascii_case("ai-cli-notify")
        })
}

fn popup_host_from(current: &Path) -> PathBuf {
    if is_popup_host(current) {
        return current.to_path_buf();
    }
    if let Some(directory) = current.parent() {
        for name in ["ai-reminder.exe", "ai-cli-notify.exe"] {
            let candidate = directory.join(name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    current.to_path_buf()
}

pub(super) fn persistent_popup(
    card: &DesktopCard,
    source: &str,
    dark: bool,
    focus: Option<FocusRequest>,
) -> Result<(), Problem> {
    let target = focus.and_then(|focus| {
        let window = focus.target()?;
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(window, &mut pid) };
        Some(popup::Workspace {
            handle: window as isize,
            pid,
            maximize: focus.maximize,
        })
    });
    let payload = serde_json::to_vec(&popup::Notice {
        protocol: popup::PROTOCOL,
        card,
        claude: source == "claude",
        dark,
        target,
    })
    .map_err(|_| Problem::Failed)?;
    let (child_input, mut input) = io::pipe().map_err(|_| Problem::Unavailable)?;
    let (mut ready, child_output) = io::pipe().map_err(|_| Problem::Unavailable)?;
    let stderr = std::fs::OpenOptions::new()
        .write(true)
        .open("NUL")
        .map_err(|_| Problem::Unavailable)?;
    let child = spawn_popup(&child_input, &child_output, &stderr)?;
    drop((child_input, child_output, stderr));
    let (send, receive) = mpsc::sync_channel(1);
    // The popup outlives a standalone Hook command. Only its startup is part of delivery.
    let worker = std::thread::Builder::new().spawn(move || {
        let written = input.write_all(&payload).is_ok();
        drop(input);
        let mut status = [0];
        let shown = written && ready.read_exact(&mut status).is_ok() && status == *b"1";
        let _ = send.send(shown);
    });
    let result = match worker {
        Ok(_) => match receive.recv_timeout(Duration::from_secs(5)) {
            Ok(true) => return Ok(()),
            Err(mpsc::RecvTimeoutError::Timeout) => Problem::Timeout,
            _ => Problem::Failed,
        },
        Err(_) => Problem::Failed,
    };
    unsafe { TerminateProcess(child.as_raw_handle(), 1) };
    Err(result)
}

fn spawn_popup(
    input: &io::PipeReader,
    output: &io::PipeWriter,
    stderr: &std::fs::File,
) -> Result<OwnedHandle, Problem> {
    let executable = std::env::current_exe()
        .map_err(|_| Problem::Unavailable)
        .map(|current| popup_host_from(&current))?;
    // A persistent popup should not keep the task's working directory open.
    let directory: Vec<_> = executable
        .parent()
        .ok_or(Problem::Unavailable)?
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let application: Vec<_> = executable
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let mut command = wide(&format!("ai-notify-popup {}", popup::MODE));

    // Inherit only the helper's own pipes. Inheriting the Hook's stdout pipe would
    // keep the caller waiting for EOF until someone closes the popup.
    let handles = [
        input.as_raw_handle(),
        output.as_raw_handle(),
        stderr.as_raw_handle(),
    ];
    for handle in handles {
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
            return Err(Problem::Unavailable);
        }
    }
    let mut bytes = 0;
    unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut bytes) };
    if bytes == 0 {
        return Err(Problem::Unavailable);
    }
    let mut storage = vec![0_usize; bytes.div_ceil(std::mem::size_of::<usize>())];
    let list = storage.as_mut_ptr().cast();
    if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut bytes) } == 0 {
        return Err(Problem::Unavailable);
    }
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = handles[0];
    startup.StartupInfo.hStdOutput = handles[1];
    startup.StartupInfo.hStdError = handles[2];
    startup.lpAttributeList = list;
    let mut process = PROCESS_INFORMATION::default();
    let started = unsafe {
        let updated = UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            handles.as_ptr().cast(),
            std::mem::size_of_val(&handles),
            null_mut(),
            null(),
        );
        let started = updated != 0
            && CreateProcessW(
                application.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                1,
                CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT,
                null(),
                directory.as_ptr(),
                &startup.StartupInfo,
                &mut process,
            ) != 0;
        DeleteProcThreadAttributeList(list);
        started
    };
    if !started {
        return Err(Problem::Unavailable);
    }
    unsafe { CloseHandle(process.hThread) };
    Ok(unsafe { OwnedHandle::from_raw_handle(process.hProcess) })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Editor,
    Terminal,
}

pub(super) struct FocusRequest {
    preferred: Family,
    auto: bool,
    folder: String,
    maximize: bool,
}

impl FocusRequest {
    pub fn from_settings(
        settings: &Settings,
        env: &Environment,
        cwd: Option<&Path>,
    ) -> Option<Self> {
        let ui = settings.ui();
        if !ui.auto_focus_on_notify {
            return None;
        }
        let (preferred, auto) = match ui.focus_target.as_deref() {
            Some("vscode") => (Family::Editor, false),
            Some("terminal") => (Family::Terminal, false),
            _ => (
                if env
                    .nonempty("TERM_PROGRAM")
                    .is_some_and(|name| name.eq_ignore_ascii_case("vscode"))
                {
                    Family::Editor
                } else {
                    Family::Terminal
                },
                true,
            ),
        };
        let folder = cwd
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        Some(Self {
            preferred,
            auto,
            folder,
            maximize: ui.force_maximize_on_focus,
        })
    }

    fn score(&self, family: Family, title: &str) -> u8 {
        let exact = !self.folder.is_empty()
            && title
                .to_lowercase()
                .split(" - ")
                .any(|part| part.trim() == self.folder);
        match (self.auto, family == self.preferred, exact) {
            (_, true, true) => 4,
            (_, true, false) => 2,
            (true, false, true) => 3,
            (true, false, false) => 1,
            (false, false, _) => 0,
        }
    }

    fn target(&self) -> Option<HWND> {
        let mut found = Candidate {
            request: self,
            result: None,
        };
        unsafe {
            EnumWindows(
                Some(collect_window),
                std::ptr::from_mut(&mut found) as isize,
            )
        };
        found.result.map(|(window, _)| window)
    }
}

struct Candidate<'a> {
    request: &'a FocusRequest,
    result: Option<(HWND, u8)>,
}

unsafe extern "system" fn collect_window(window: HWND, data: LPARAM) -> i32 {
    let candidate = unsafe { &mut *(data as *mut Candidate<'_>) };
    if unsafe { IsWindowVisible(window) } == 0 {
        return 1;
    }
    let mut title = [0; 512];
    let count = unsafe { GetWindowTextW(window, title.as_mut_ptr(), title.len() as i32) };
    if count <= 0 {
        return 1;
    }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    let Some(family) = family(pid) else {
        return 1;
    };
    let score = candidate
        .request
        .score(family, &String::from_utf16_lossy(&title[..count as usize]));
    if score > candidate.result.map_or(0, |(_, previous)| previous) {
        candidate.result = Some((window, score));
    }
    1
}

fn family(pid: u32) -> Option<Family> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    let mut path = [0; 1024];
    let mut len = path.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len) } != 0;
    unsafe { CloseHandle(process) };
    if !ok {
        return None;
    }
    let path = String::from_utf16_lossy(&path[..len as usize]);
    let name = path.rsplit('\\').next()?.to_ascii_lowercase();
    match name.as_str() {
        "code.exe" | "code - insiders.exe" | "codium.exe" | "cursor.exe" | "windsurf.exe" => {
            Some(Family::Editor)
        }
        "windowsterminal.exe"
        | "conhost.exe"
        | "openconsole.exe"
        | "wezterm-gui.exe"
        | "alacritty.exe"
        | "mintty.exe"
        | "conemu64.exe" => Some(Family::Terminal),
        _ => None,
    }
}

pub(super) fn dark_theme() -> bool {
    let subkey = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let name = wide("AppsUseLightTheme");
    let mut value: u32 = 1;
    let mut len: u32 = 4;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut value as *mut u32).cast(),
            &mut len,
        )
    };
    result == 0 && value == 0
}

pub(super) fn beep() -> Result<(), Problem> {
    if unsafe { Beep(800, 350) } == 0 {
        return Err(match unsafe { GetLastError() } {
            ERROR_ACCESS_DENIED => Problem::Denied,
            _ => Problem::Failed,
        });
    }
    Ok(())
}

pub(super) fn speak(text: &str, volume: u32, timeout: Duration) -> Result<(), Problem> {
    use ::windows::{
        core::PCWSTR,
        Win32::{
            Media::Speech::{ISpVoice, SpVoice, SPF_ASYNC, SPF_IS_NOT_XML, SPF_PURGEBEFORESPEAK},
            System::Com::{
                CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
                COINIT_MULTITHREADED,
            },
        },
    };

    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    let start = Instant::now();
    let text: Vec<_> = text
        .encode_utf16()
        .filter(|&unit| unit != 0)
        .chain(Some(0))
        .collect();
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(|_| Problem::Unavailable)?;
        let _apartment = Apartment;
        let voice: ISpVoice = CoCreateInstance(&SpVoice, None, CLSCTX_INPROC_SERVER)
            .map_err(|_| Problem::Unavailable)?;
        voice
            .SetVolume(volume as u16)
            .map_err(|_| Problem::Failed)?;
        // Task titles are plain text, including titles starting with '<'.
        voice
            .Speak(
                PCWSTR(text.as_ptr()),
                (SPF_ASYNC.0 | SPF_IS_NOT_XML.0) as u32,
                None,
            )
            .map_err(|_| Problem::Failed)?;
        let ms = timeout.saturating_sub(start.elapsed()).as_millis() as u32;
        // SAPI owns this event until the voice is released.
        let result = WaitForSingleObject(voice.SpeakCompleteEvent().0, ms);
        if result == WAIT_OBJECT_0 {
            return Ok(());
        }
        let _ = voice.Speak(
            PCWSTR::null(),
            (SPF_ASYNC.0 | SPF_PURGEBEFORESPEAK.0) as u32,
            None,
        );
        Err(if result == WAIT_TIMEOUT {
            Problem::Timeout
        } else {
            Problem::Failed
        })
    }
}

pub(super) fn play_file(path: &Path, volume: u32, timeout: Duration) -> Result<(), Problem> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let absolute = std::path::absolute(path).map_err(|_| Problem::Failed)?;
    let path = absolute.to_str().ok_or(Problem::Failed)?;
    if path.contains(['"', '\0', '\n', '\r']) {
        return Err(Problem::Failed);
    }
    let alias = format!("NotifyAudio{}", NEXT.fetch_add(1, Ordering::Relaxed));
    struct Media<'a>(&'a str);
    impl Drop for Media<'_> {
        fn drop(&mut self) {
            let _ = mci(&format!("close {}", self.0), None);
        }
    }
    let open = |device: &str| {
        mci(&format!("open \"{path}\"{device} alias {alias}"), None)?;
        Ok(Media(&alias))
    };
    let mut media = open("")?;
    if volume != 100 {
        let set_volume = format!("setaudio {alias} volume to {}", volume * 10);
        if mci(&set_volume, None).is_err() {
            // The default waveform driver cannot set the volume of a WAV file.
            drop(media);
            media = open(" type mpegvideo")?;
            mci(&set_volume, None)?;
        }
    }
    mci(&format!("play {}", media.0), None)?;
    let deadline = Instant::now() + timeout;
    loop {
        let mut buffer = [0; 32];
        mci(&format!("status {} mode", media.0), Some(&mut buffer))?;
        let size = buffer
            .iter()
            .position(|ch| *ch == 0)
            .unwrap_or(buffer.len());
        let mode = String::from_utf16_lossy(&buffer[..size]);
        if mode == "stopped" {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(Problem::Timeout);
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn mci(command: &str, buffer: Option<&mut [u16]>) -> Result<(), Problem> {
    let (pointer, len) = buffer.map_or((null_mut(), 0), |value| {
        (value.as_mut_ptr(), value.len() as u32)
    });
    let error = unsafe { mciSendStringW(wide(command).as_ptr(), pointer, len, null_mut()) };
    if error == 0 {
        Ok(())
    } else {
        Err(Problem::Failed)
    }
}

#[cfg(test)]
mod tests {
    use super::{is_popup_host, popup_host_from};
    use std::path::Path;

    #[test]
    fn popup_hosts_are_recognized_and_resolved_from_siblings() {
        assert!(is_popup_host(Path::new(r"C:\app\ai-reminder.exe")));
        assert!(is_popup_host(Path::new("AI-CLI-NOTIFY.EXE")));
        assert!(!is_popup_host(Path::new("notify-hook.exe")));

        let directory = tempfile::tempdir().unwrap();
        let unrelated = directory.path().join("notify-hook.exe");
        assert_eq!(popup_host_from(&unrelated), unrelated);
        let sibling = directory.path().join("ai-reminder.exe");
        std::fs::write(&sibling, b"stub").unwrap();
        assert_eq!(popup_host_from(&unrelated), sibling);
        let desktop = directory.path().join("ai-cli-notify.exe");
        assert_eq!(popup_host_from(&desktop), desktop);
    }
}
