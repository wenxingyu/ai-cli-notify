use super::{wide, DesktopCard};
use serde::{Deserialize, Serialize};
use std::{cell::Cell, io, io::Write, process::ExitCode, ptr::null_mut};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
            Controls::{DRAWITEMSTRUCT, ODS_FOCUS, ODS_SELECTED},
            HiDpi::{
                GetDpiForSystem, SetProcessDpiAwarenessContext,
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            },
            Input::KeyboardAndMouse::VK_ESCAPE,
            WindowsAndMessaging::*,
        },
    },
};

pub(super) const MODE: &str = "--internal-desktop-popup";
pub(super) const PROTOCOL: u8 = 1;
const CLASS: *const u16 = w!("AI CLI Notify Desktop Card");
const CLOSE: u16 = 100;
const ACTION: u16 = 101;
const LINE: u32 = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
const WRAP: u32 = DT_WORDBREAK | DT_EDITCONTROL | DT_END_ELLIPSIS;

#[derive(Deserialize, Serialize)]
pub(super) struct Notice<C> {
    pub protocol: u8,
    pub card: C,
    pub claude: bool,
    pub dark: bool,
    pub target: Option<Workspace>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Workspace {
    pub handle: isize,
    pub pid: u32,
    pub maximize: bool,
}

impl Workspace {
    fn activate(&self) {
        let hwnd = self.handle as HWND;
        let mut pid = 0;
        unsafe {
            if GetWindowThreadProcessId(hwnd, &mut pid) == 0 || pid != self.pid {
                return;
            }
            if self.maximize {
                ShowWindowAsync(hwnd, SW_MAXIMIZE);
            } else if IsIconic(hwnd) != 0 {
                ShowWindowAsync(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
        }
    }
}

/// Dispatch before the desktop single-instance check or the CLI argument parser.
pub fn run_windows_popup() -> Option<ExitCode> {
    if std::env::args_os().nth(1).as_deref() != Some(MODE.as_ref()) {
        return None;
    }
    let parsed: Result<Notice<DesktopCard>, _> = serde_json::from_reader(io::stdin().lock());
    Some(match parsed {
        Ok(notice) if notice.protocol == PROTOCOL && unsafe { show(&notice) }.is_ok() => {
            ExitCode::SUCCESS
        }
        _ => ExitCode::FAILURE,
    })
}

struct Palette {
    surface: COLORREF,
    border: COLORREF,
    text: COLORREF,
    muted: COLORREF,
    tile: COLORREF,
    action: COLORREF,
    on_action: COLORREF,
}

impl Palette {
    unsafe fn new(dark: bool) -> Self {
        let mut contrast = HIGHCONTRASTW {
            cbSize: size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };
        if SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            (&mut contrast as *mut HIGHCONTRASTW).cast(),
            0,
        ) != 0
            && contrast.dwFlags & HCF_HIGHCONTRASTON != 0
        {
            return Self {
                surface: GetSysColor(COLOR_WINDOW),
                border: GetSysColor(COLOR_WINDOWTEXT),
                text: GetSysColor(COLOR_WINDOWTEXT),
                muted: GetSysColor(COLOR_WINDOWTEXT),
                tile: GetSysColor(COLOR_BTNFACE),
                action: GetSysColor(COLOR_HIGHLIGHT),
                on_action: GetSysColor(COLOR_HIGHLIGHTTEXT),
            };
        }
        let colors = if dark {
            [
                0x25201d, 0x59463b, 0xfff4ec, 0xceb9ad, 0x492f25, 0xf0a082, 0x291a14,
            ]
        } else {
            [
                0xfffcf8, 0xe6dad0, 0x2a211d, 0x695b52, 0xf6e3d9, 0x963d24, 0xffffff,
            ]
        };
        let [surface, border, text, muted, tile, action, on_action] =
            colors.map(|rgb: u32| rgb.swap_bytes() >> 8);
        Self {
            surface,
            border,
            text,
            muted,
            tile,
            action,
            on_action,
        }
    }
}

struct Font(HFONT);

impl Font {
    unsafe fn new(px: i32, weight: u32) -> Self {
        Self(CreateFontW(
            -px,
            0,
            0,
            0,
            weight as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            0,
            w!("Segoe UI"),
        ))
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { DeleteObject(self.0) };
        }
    }
}

struct Icon(HICON);

impl Icon {
    unsafe fn new(claude: bool, px: i32) -> Self {
        #[repr(align(4))]
        struct Png<const N: usize>([u8; N]);
        macro_rules! logo {
            ($path:literal) => {{
                const BYTES: &[u8; include_bytes!($path).len()] = include_bytes!($path);
                static PNG: Png<{ BYTES.len() }> = Png(*BYTES);
                &PNG.0[..]
            }};
        }
        let bytes = if claude {
            logo!("../../../../../src-ui/assets/sources/claude-color.png")
        } else {
            logo!("../../../../../src-tauri/icons/32x32.png")
        };
        Self(CreateIconFromResourceEx(
            bytes.as_ptr(),
            bytes.len() as u32,
            1,
            0x0003_0000,
            px,
            px,
            0,
        ))
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { DestroyIcon(self.0) };
        }
    }
}

struct Text {
    value: Vec<u16>,
    bounds: RECT,
    color: COLORREF,
    flags: u32,
    font: HFONT,
}

impl Text {
    fn new(value: &str, bounds: RECT, color: COLORREF, flags: u32, font: &Font) -> Self {
        Self {
            value: value.encode_utf16().collect(),
            bounds,
            color,
            flags: flags | DT_NOPREFIX,
            font: font.0,
        }
    }

    unsafe fn draw(&self, dc: HDC, flags: u32) -> i32 {
        // Win32 may inspect the string even when the supplied length is zero.
        if self.value.is_empty() {
            return 0;
        }
        let mut bounds = self.bounds;
        let old = SelectObject(dc, self.font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, self.color);
        let height = DrawTextW(
            dc,
            self.value.as_ptr(),
            self.value.len() as i32,
            &mut bounds,
            self.flags | flags,
        );
        SelectObject(dc, old);
        height
    }

    unsafe fn measure(&self, dc: HDC) -> i32 {
        if self.value.is_empty() {
            return 0;
        }
        let mut bounds = self.bounds;
        let old = SelectObject(dc, self.font);
        DrawTextW(
            dc,
            self.value.as_ptr(),
            self.value.len() as i32,
            &mut bounds,
            self.flags | DT_CALCRECT,
        );
        SelectObject(dc, old);
        bounds.right - bounds.left
    }
}

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

struct CardWindow<'a> {
    title: Vec<u16>,
    target: Option<&'a Workspace>,
    action: &'static str,
    close: &'static str,
    dpi: i32,
    bounds: RECT,
    close_bounds: RECT,
    action_bounds: RECT,
    divider: i32,
    icon: Icon,
    icon_size: i32,
    palette: Palette,
    text: Vec<Text>,
    painted: Cell<bool>,
    // Each Text stores the handle of one of these fonts.
    _fonts: [Font; 4],
}

impl<'a> CardWindow<'a> {
    unsafe fn new(notice: &'a Notice<DesktopCard>, area: RECT, dpi: i32) -> io::Result<Self> {
        let px = |dip| scale(dip, dpi);
        let card = &notice.card;
        let palette = Palette::new(notice.dark);
        let [heading, body, small, button] = [
            Font::new(px(15), FW_SEMIBOLD),
            Font::new(px(14), FW_NORMAL),
            Font::new(px(12), FW_NORMAL),
            Font::new(px(12), FW_SEMIBOLD),
        ];
        if [heading.0, body.0, small.0, button.0]
            .iter()
            .any(|font| font.is_null())
        {
            return Err(io::Error::other("could not create notification fonts"));
        }
        let width = px(394).min(area.right - area.left - px(24));
        let available_height = area.bottom - area.top - px(24);
        if width < px(220) || available_height < px(120) {
            return Err(io::Error::other("work area is too small"));
        }
        let pad = px(16);
        let right = width - pad;
        let close_bounds = rect(right - px(28), px(10), right, px(38));
        let heading_left = pad + px(50);
        let heading_top = if card.context.is_empty() {
            px(23)
        } else {
            px(13)
        };
        let text_right = close_bounds.left - px(8);
        let mut text = vec![Text::new(
            &card.heading,
            rect(heading_left, heading_top, text_right, heading_top + px(22)),
            palette.text,
            LINE,
            &heading,
        )];
        if !card.context.is_empty() {
            text.push(Text::new(
                &card.context,
                rect(heading_left, px(35), text_right, px(53)),
                palette.muted,
                LINE,
                &small,
            ));
        }

        let dc = GetDC(null_mut());
        if dc.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut bottom = px(54);
        for (value, is_task, color, font) in [
            (&card.result, false, palette.text, &body),
            (&card.prompt, true, palette.muted, &small),
        ] {
            if value.is_empty() {
                continue;
            }
            let top = bottom + px(10);
            let max_height = (available_height - top - px(62)).clamp(0, px(84));
            if max_height < px(18) {
                break;
            }
            let left = if is_task {
                let label = if card.english { "Task" } else { "任务" };
                let left = pad + px(32);
                text.push(Text::new(
                    label,
                    rect(pad, top, left, top + px(18)),
                    color,
                    LINE,
                    font,
                ));
                left
            } else {
                pad
            };
            let mut section = Text::new(
                value,
                rect(left, top, right, top + max_height),
                color,
                WRAP,
                font,
            );
            let height = section.draw(dc, DT_CALCRECT).clamp(px(18), max_height);
            bottom = top + height;
            section.bounds.bottom = bottom;
            text.push(section);
        }

        let action = match (notice.target.is_some(), card.english) {
            (true, true) => "Return to workspace",
            (true, false) => "返回工作区",
            (false, true) => "Dismiss",
            (false, false) => "知道了",
        };
        let close = if card.english {
            "Close notification"
        } else {
            "关闭通知"
        };
        let duration = if card.duration.is_empty() {
            String::new()
        } else {
            let label = if card.english { "Duration" } else { "耗时" };
            format!("{label}  {}", card.duration)
        };
        let divider = bottom + px(12);
        let footer = divider + px(8);
        let action_height = px(28);
        let label_width =
            Text::new(action, rect(0, 0, 0, 0), palette.action, LINE, &button).measure(dc);
        let button_width = (label_width + px(24)).max(px(56));
        let action_bounds = rect(right - button_width, footer, right, footer + action_height);
        text.push(Text::new(
            &duration,
            rect(
                pad,
                footer,
                action_bounds.left - px(8),
                action_bounds.bottom,
            ),
            palette.muted,
            LINE,
            &small,
        ));
        ReleaseDC(null_mut(), dc);
        let icon_size = px(if notice.claude { 24 } else { 28 });
        Ok(Self {
            title: wide(&card.title()),
            target: notice.target.as_ref(),
            action,
            close,
            dpi,
            bounds: rect(0, 0, width, action_bounds.bottom + px(14)),
            close_bounds,
            action_bounds,
            divider,
            icon: Icon::new(notice.claude, icon_size),
            icon_size,
            palette,
            text,
            painted: Cell::new(false),
            _fonts: [heading, body, small, button],
        })
    }

    unsafe fn paint(&self, hwnd: HWND) {
        let mut paint = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut paint);
        if !dc.is_null() {
            let px = |dip| scale(dip, self.dpi);
            let pad = px(18);
            rounded(
                dc,
                self.bounds,
                px(28),
                self.palette.surface,
                Some(self.palette.border),
            );
            rounded(
                dc,
                rect(pad, px(14), pad + px(40), px(54)),
                px(20),
                self.palette.tile,
                None,
            );
            if !self.icon.0.is_null() {
                let offset = (px(40) - self.icon_size) / 2;
                DrawIconEx(
                    dc,
                    pad + offset,
                    px(14) + offset,
                    self.icon.0,
                    self.icon_size,
                    self.icon_size,
                    0,
                    null_mut(),
                    DI_NORMAL,
                );
            }
            for text in &self.text {
                text.draw(dc, 0);
            }
            rounded(
                dc,
                rect(pad, self.divider, self.bounds.right - pad, self.divider + 1),
                0,
                self.palette.border,
                None,
            );
            self.painted.set(true);
        }
        EndPaint(hwnd, &paint);
    }

    unsafe fn paint_button(&self, item: &DRAWITEMSTRUCT) {
        let close = item.CtlID == u32::from(CLOSE);
        let pressed = item.itemState & ODS_SELECTED != 0;
        let (label, fg, bg, font) = match (close, pressed) {
            (true, true) => ("×", self.palette.text, self.palette.tile, &self._fonts[0]),
            (true, false) => (
                "×",
                self.palette.muted,
                self.palette.surface,
                &self._fonts[0],
            ),
            (false, true) => (
                self.action,
                self.palette.on_action,
                self.palette.action,
                &self._fonts[3],
            ),
            (false, false) => (
                self.action,
                self.palette.action,
                self.palette.tile,
                &self._fonts[3],
            ),
        };
        let background = CreateSolidBrush(self.palette.surface);
        FillRect(item.hDC, &item.rcItem, background);
        DeleteObject(background);
        rounded(item.hDC, item.rcItem, scale(14, self.dpi), bg, None);
        Text::new(label, item.rcItem, fg, LINE | DT_CENTER, font).draw(item.hDC, 0);
        if item.itemState & ODS_FOCUS != 0 {
            let mut focus = item.rcItem;
            InflateRect(&mut focus, -3, -3);
            DrawFocusRect(item.hDC, &focus);
        }
    }
}

fn scale(dip: i32, dpi: i32) -> i32 {
    (dip * dpi + 48) / 96
}

unsafe fn rounded(dc: HDC, bounds: RECT, diameter: i32, color: COLORREF, border: Option<COLORREF>) {
    let brush = CreateSolidBrush(color);
    if diameter == 0 {
        FillRect(dc, &bounds, brush);
    } else {
        let pen = border.map(|color| CreatePen(PS_SOLID, 1, color));
        let old_brush = SelectObject(dc, brush);
        let old_pen = SelectObject(dc, pen.unwrap_or_else(|| GetStockObject(NULL_PEN)));
        RoundRect(
            dc,
            bounds.left,
            bounds.top,
            bounds.right,
            bounds.bottom,
            diameter,
            diameter,
        );
        SelectObject(dc, old_pen);
        SelectObject(dc, old_brush);
        if let Some(pen) = pen {
            DeleteObject(pen);
        }
    }
    DeleteObject(brush);
}

unsafe fn show(notice: &Notice<DesktopCard>) -> io::Result<()> {
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let mut area = RECT::default();
    if SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut area as *mut RECT).cast(), 0) == 0 {
        return Err(io::Error::last_os_error());
    }
    let dpi = GetDpiForSystem() as i32;
    let card = CardWindow::new(notice, area, dpi.max(96))?;
    let instance = GetModuleHandleW(std::ptr::null());
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        lpszClassName: CLASS,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    };
    if RegisterClassW(&class) == 0 {
        return Err(io::Error::last_os_error());
    }
    let margin = scale(12, card.dpi);
    // The window borrows this state until destruction on this thread.
    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_CONTROLPARENT,
        CLASS,
        card.title.as_ptr(),
        WS_POPUP | WS_CLIPCHILDREN,
        area.right - card.bounds.right - margin,
        area.bottom - card.bounds.bottom - margin,
        card.bounds.right,
        card.bounds.bottom,
        null_mut(),
        null_mut(),
        instance,
        (&card as *const CardWindow<'_>).cast(),
    );
    if hwnd.is_null() {
        return Err(io::Error::last_os_error());
    }

    let diameter = scale(28, card.dpi);
    let region = CreateRoundRectRgn(
        0,
        0,
        card.bounds.right,
        card.bounds.bottom,
        diameter,
        diameter,
    );
    if !region.is_null() && SetWindowRgn(hwnd, region, 0) == 0 {
        DeleteObject(region);
    }
    for (id, label, bounds) in [
        (CLOSE, card.close, card.close_bounds),
        (ACTION, card.action, card.action_bounds),
    ] {
        let button = CreateWindowExW(
            0,
            w!("BUTTON"),
            wide(label).as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_OWNERDRAW as u32,
            bounds.left,
            bounds.top,
            bounds.right - bounds.left,
            bounds.bottom - bounds.top,
            hwnd,
            id as usize as HMENU,
            instance,
            std::ptr::null(),
        );
        if button.is_null() {
            let error = io::Error::last_os_error();
            DestroyWindow(hwnd);
            return Err(error);
        }
    }
    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    UpdateWindow(hwnd);
    let ready = if card.painted.get() && IsWindowVisible(hwnd) != 0 {
        let mut output = io::stdout().lock();
        output.write_all(b"1").and_then(|()| output.flush())
    } else {
        Err(io::Error::other("could not paint notification"))
    };
    if ready.is_err() {
        DestroyWindow(hwnd);
    }
    ready?;

    let mut message = MSG::default();
    loop {
        match GetMessageW(&mut message, null_mut(), 0, 0) {
            0 => return Ok(()),
            -1 => {
                let error = io::Error::last_os_error();
                DestroyWindow(hwnd);
                return Err(error);
            }
            _ if message.message == WM_KEYDOWN && message.wParam == VK_ESCAPE as usize => {
                DestroyWindow(hwnd);
            }
            _ if IsDialogMessageW(hwnd, &message) == 0 => {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            _ => (),
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let creation = &*(lparam as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, creation.lpCreateParams as isize);
    }
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const CardWindow<'_>;
    if let Some(card) = state.as_ref() {
        match message {
            WM_PAINT => {
                card.paint(hwnd);
                return 0;
            }
            WM_DRAWITEM if matches!(wparam as u16, CLOSE | ACTION) => {
                card.paint_button(&*(lparam as *const DRAWITEMSTRUCT));
                return 1;
            }
            WM_COMMAND if wparam >> 16 == BN_CLICKED as usize => match wparam as u16 {
                ACTION => {
                    if let Some(target) = card.target {
                        target.activate();
                    }
                    DestroyWindow(hwnd);
                    return 0;
                }
                CLOSE => {
                    DestroyWindow(hwnd);
                    return 0;
                }
                _ => (),
            },
            WM_DESTROY => {
                PostQuitMessage(0);
                return 0;
            }
            WM_NCDESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            _ => (),
        }
    }
    DefWindowProcW(hwnd, message, wparam, lparam)
}
