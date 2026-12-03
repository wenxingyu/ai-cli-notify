use super::{toast_xml, Problem};
use ::windows::{
    core::HSTRING,
    Data::Xml::Dom::XmlDocument,
    Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
    UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager},
};
use notify_types::NotificationKind;
use std::{
    path::Path,
    ptr::{null, null_mut},
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Media::Multimedia::mciSendStringW,
    System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD},
    UI::{
        Shell::{
            Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIIF_ERROR, NIIF_INFO, NIIF_NOSOUND,
            NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
        },
        WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, LoadIconW, IDI_INFORMATION, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_POPUP,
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
) -> Result<(), Problem> {
    // A hidden STATIC window is an owner for the tray icon. It is never activated.
    let window = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            wide("STATIC").as_ptr(),
            null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        )
    };
    if window.is_null() {
        return Err(Problem::Unavailable);
    }
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        uFlags: NIF_ICON,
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
            std::thread::sleep(timeout);
        }
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &data);
        }
    }
    unsafe {
        DestroyWindow(window);
    }
    if shown {
        Ok(())
    } else {
        Err(Problem::Unavailable)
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
