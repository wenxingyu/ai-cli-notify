use super::{toast_xml, Problem};
use ::windows::{
    core::HSTRING,
    Data::Xml::Dom::XmlDocument,
    Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
    UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager},
};
use notify_config::{Environment, Settings};
use notify_types::NotificationKind;
use std::{
    path::Path,
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicU32, Ordering},
        OnceLock,
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, LPARAM, LRESULT, WPARAM},
    Media::Multimedia::mciSendStringW,
    System::{
        LibraryLoader::GetModuleHandleW,
        Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD},
        Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION},
    },
    UI::{
        Shell::{
            Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIIF_ERROR, NIIF_INFO,
            NIIF_NOSOUND, NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIN_BALLOONUSERCLICK,
            NOTIFYICONDATAW,
        },
        WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows,
            GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
            LoadIconW, PeekMessageW, RegisterClassW, SetForegroundWindow, SetWindowLongPtrW,
            ShowWindowAsync, GWLP_USERDATA, IDI_INFORMATION, MSG, PM_REMOVE, SW_MAXIMIZE,
            SW_RESTORE, WM_APP, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
        },
    },
};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

pub(super) fn toast(app: &str, title: &str, body: &str) -> Result<(), Problem> {
    // Each delivery worker owns its COM apartment for the duration of this call.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| Problem::Unavailable)?;
    struct RoApartment;
    impl Drop for RoApartment {
        fn drop(&mut self) {
            unsafe { RoUninitialize() };
        }
    }
    let _apartment = RoApartment;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app))
        .map_err(|_| Problem::Unavailable)?;
    match notifier.Setting() {
        Ok(NotificationSetting::Enabled) => (),
        Ok(
            NotificationSetting::DisabledForApplication
            | NotificationSetting::DisabledForUser
            | NotificationSetting::DisabledByGroupPolicy,
        ) => return Err(Problem::Denied),
        _ => return Err(Problem::Unavailable),
    }
    let xml = XmlDocument::new().map_err(|_| Problem::Unavailable)?;
    xml.LoadXml(&HSTRING::from(toast_xml(title, body)))
        .map_err(|_| Problem::Failed)?;
    let toast = ToastNotification::CreateToastNotification(&xml).map_err(|_| Problem::Failed)?;
    notifier.Show(&toast).map_err(|_| Problem::Failed)
}

pub(super) fn balloon(
    title: &str,
    body: &str,
    timeout: Duration,
    kind: NotificationKind,
    focus: Option<FocusRequest>,
) -> Result<(), Problem> {
    let class = if focus.is_some() {
        focus_class()?
    } else {
        wide("STATIC")
    };
    let instance = if focus.is_some() {
        unsafe { GetModuleHandleW(null()) }
    } else {
        null_mut()
    };
    let window = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            class.as_ptr(),
            null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        )
    };
    if window.is_null() {
        return Err(Problem::Unavailable);
    }
    let clicked = std::cell::Cell::new(false);
    if focus.is_some() {
        unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, std::ptr::from_ref(&clicked) as isize) };
    }
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        uFlags: NIF_ICON | if focus.is_some() { NIF_MESSAGE } else { 0 },
        uCallbackMessage: BALLOON_EVENT,
        hIcon: unsafe { LoadIconW(null_mut(), IDI_INFORMATION) },
        ..Default::default()
    };
    let added = unsafe { Shell_NotifyIconW(NIM_ADD, &data) != 0 };
    let mut shown = false;
    if added {
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_NOSOUND
            | match kind {
                NotificationKind::Error => NIIF_ERROR,
                NotificationKind::Confirm => NIIF_WARNING,
                NotificationKind::Complete => NIIF_INFO,
            };
        utf16_copy(&mut data.szInfoTitle, title);
        utf16_copy(
            &mut data.szInfo,
            if body.is_empty() {
                "AI CLI Notify"
            } else {
                body
            },
        );
        shown = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) != 0 };
        if shown {
            if focus.is_some() {
                let until = Instant::now() + timeout;
                let mut message = MSG::default();
                while !clicked.get() && Instant::now() < until {
                    while unsafe { PeekMessageW(&mut message, window, 0, 0, PM_REMOVE) } != 0 {
                        unsafe { DispatchMessageW(&message) };
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            } else {
                std::thread::sleep(timeout);
            }
        }
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &data);
        }
    }
    unsafe {
        DestroyWindow(window);
    }
    if let Some(focus) = focus.filter(|_| clicked.get()) {
        focus.activate();
    }
    if shown {
        Ok(())
    } else {
        Err(Problem::Unavailable)
    }
}

const BALLOON_EVENT: u32 = WM_APP + 17;

fn focus_class() -> Result<Vec<u16>, Problem> {
    static CLASS: OnceLock<Option<Vec<u16>>> = OnceLock::new();
    CLASS
        .get_or_init(|| {
            let name = wide("AiReminderBalloonClick");
            let class = WNDCLASSW {
                hInstance: unsafe { GetModuleHandleW(null()) },
                lpszClassName: name.as_ptr(),
                lpfnWndProc: Some(balloon_message),
                ..WNDCLASSW::default()
            };
            (unsafe { RegisterClassW(&class) } != 0).then_some(name)
        })
        .clone()
        .ok_or(Problem::Unavailable)
}

unsafe extern "system" fn balloon_message(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
) -> LRESULT {
    if message == BALLOON_EVENT && l as u32 == NIN_BALLOONUSERCLICK {
        let pointer =
            unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) } as *const std::cell::Cell<bool>;
        // The owner thread sets the pointer after creation, pumps messages, and destroys
        // the window before the stack cell expires. Only that thread runs this callback.
        if let Some(clicked) = unsafe { pointer.as_ref() } {
            clicked.set(true);
        }
        return 0;
    }
    unsafe { DefWindowProcW(window, message, w, l) }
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
        let ui = &settings.value()["ui"];
        if ui["autoFocusOnNotify"] != true {
            return None;
        }
        let (preferred, auto) = match ui["focusTarget"].as_str() {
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
            maximize: ui["forceMaximizeOnFocus"] == true,
        })
    }

    pub fn hint(&self, config: &Settings, body: &str) -> String {
        let en = config.value()["ui"]["language"]
            .as_str()
            .is_some_and(|language| language.starts_with("en"));
        let hint = match (self.auto, self.preferred, en) {
            (true, _, true) => "Return to workspace",
            (true, _, false) => "点击返回工作界面",
            (_, Family::Editor, true) => "Return to VS Code",
            (_, Family::Editor, false) => "点击返回 VS Code",
            (_, Family::Terminal, true) => "Return to terminal",
            (_, Family::Terminal, false) => "点击返回命令行",
        };
        if body.is_empty() {
            hint.into()
        } else {
            format!("{body}\n{hint}")
        }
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

    fn activate(&self) {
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
        if let Some((window, _)) = found.result {
            unsafe {
                if self.maximize {
                    ShowWindowAsync(window, SW_MAXIMIZE);
                } else if IsIconic(window) != 0 {
                    ShowWindowAsync(window, SW_RESTORE);
                }
                SetForegroundWindow(window);
            }
        }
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

fn utf16_copy(dest: &mut [u16], text: &str) {
    let mut offset = 0;
    for ch in text.chars().filter(|ch| *ch != '\0') {
        let count = ch.len_utf16();
        if offset + count >= dest.len() {
            break;
        }
        ch.encode_utf16(&mut dest[offset..offset + count]);
        offset += count;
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

pub(super) fn play_file(path: &Path, volume: u32, timeout: Duration) -> Result<(), Problem> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let absolute = std::path::absolute(path).map_err(|_| Problem::Failed)?;
    let path = absolute.to_str().ok_or(Problem::Failed)?;
    if path.contains(['"', '\0', '\n', '\r']) {
        return Err(Problem::Failed);
    }
    let alias = format!("NotifyAudio{}", NEXT.fetch_add(1, Ordering::Relaxed));
    mci(&format!("open \"{path}\" alias {alias}"), None)?;
    struct Media(String);
    impl Drop for Media {
        fn drop(&mut self) {
            let _ = mci(&format!("close {}", self.0), None);
        }
    }
    let media = Media(alias);
    if volume != 100 {
        mci(
            &format!("setaudio {} volume to {}", media.0, volume * 10),
            None,
        )?;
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
