use std::ffi::c_void;
use std::mem::size_of;

use anyhow::{Context, anyhow};
use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    COLOR_WINDOW, CreateFontIndirectW, DEFAULT_GUI_FONT, DeleteObject, GetStockObject,
    GetSysColorBrush, HFONT, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON,
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetSystemMetrics,
    GetWindowLongPtrW, HMENU, IDC_ARROW, LoadCursorW, NONCLIENTMETRICSW, RegisterClassExW,
    SM_CXSCREEN, SM_CYSCREEN, SPI_GETNONCLIENTMETRICS, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SendMessageW, SetWindowLongPtrW, SystemParametersInfoW, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_CLOSE, WM_COMMAND, WM_CTLCOLORSTATIC, WM_NCCREATE, WM_SETFONT, WNDCLASSEXW, WS_CAPTION,
    WS_CHILD, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};
use windows::core::PCWSTR;

use crate::app::App;
use crate::autostart;
use crate::win;

pub const SETTINGS_CLASS: &str = "WxpSettingsWindow";
pub const SETTINGS_TITLE: &str = "WinExplorer+ Settings";

const BUTTON_OK: usize = 1;
const BUTTON_CANCEL: usize = 2;
const CHECK_AUTOSTART: usize = 101;
const CHECK_AUTOSAVE: usize = 102;

/// The simple settings window: autostart and autosave toggles.
pub struct SettingsWindow {
    pub hwnd: HWND,
    autostart_check: HWND,
    autosave_check: HWND,
    font: HFONT,
}

impl SettingsWindow {
    /// Creates (hidden) and populates the settings window.
    ///
    /// `app_ptr` is stored in `GWLP_USERDATA` so the window procedure can call
    /// back into the single `App` owned by `main`.
    pub fn create(app: &App, app_ptr: *mut App) -> anyhow::Result<Self> {
        // SAFETY: GetModuleHandleW(NULL) returns the module handle of this executable.
        let module = unsafe { GetModuleHandleW(PCWSTR::null()) }.context("GetModuleHandleW")?;
        let hinstance = HINSTANCE(module.0);
        let class_name = win::wide(SETTINGS_CLASS);

        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: Default::default(),
            lpfnWndProc: Some(settings_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: Default::default(),
            // SAFETY: IDC_ARROW is a shared system cursor.
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            // SAFETY: returns the shared system window brush for the current theme.
            hbrBackground: unsafe { GetSysColorBrush(COLOR_WINDOW) },
            lpszMenuName: PCWSTR::null(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            hIconSm: Default::default(),
        };
        // SAFETY: `wc` is fully initialized with cbSize and a valid class name pointer.
        let atom = unsafe { RegisterClassExW(&wc) };
        if atom == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
            return Err(anyhow!("RegisterClassExW failed for the settings window"));
        }

        // SAFETY: reads the system DPI (per-monitor awareness v2 is enabled in main).
        let dpi = unsafe { GetDpiForSystem() };
        let scale = move |value: i32| value * dpi as i32 / 96;
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
        let ex_style = WINDOW_EX_STYLE(0);
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: scale(480),
            bottom: scale(210),
        };
        // SAFETY: `rect` is initialized; the call only adjusts its edges.
        unsafe { AdjustWindowRectEx(&mut rect, style, false, ex_style) }
            .context("AdjustWindowRectEx")?;
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        // SAFETY: reads primary screen metrics.
        let (screen_width, screen_height) =
            unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        let x = (screen_width - width) / 2;
        let y = (screen_height - height) / 2;
        let title = win::wide(SETTINGS_TITLE);

        // SAFETY: CreateWindowExW creates the window and passes `app_ptr` to WM_NCCREATE.
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                style,
                x,
                y,
                width,
                height,
                None,
                None,
                Some(hinstance),
                Some(app_ptr as *const c_void),
            )
        }
        .context("CreateWindowExW(settings)")?;

        match Self::build(hwnd, hinstance, app, &scale) {
            Ok(window) => Ok(window),
            Err(error) => {
                // SAFETY: destroying the window we just created; it is not shown.
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                Err(error)
            }
        }
    }

    fn build(
        hwnd: HWND,
        hinstance: HINSTANCE,
        app: &App,
        scale: &impl Fn(i32) -> i32,
    ) -> anyhow::Result<Self> {
        let font = create_ui_font();

        let header = Control::static_text(
            "WinExplorer+ — File Explorer companion",
            scale(20),
            scale(18),
            scale(440),
            scale(20),
        );
        let autostart_control = Control::checkbox(
            "Start with Windows (tray)",
            CHECK_AUTOSTART,
            scale(20),
            scale(52),
            scale(440),
            scale(24),
        );
        let autosave_control = Control::checkbox(
            "Autosave the session in the background",
            CHECK_AUTOSAVE,
            scale(20),
            scale(84),
            scale(440),
            scale(24),
        );
        let info = Control::static_text(
            &format!(
                "Data folder: {}\nPresets and sessions are managed from the tray menu and the wxp CLI.",
                app.paths.root().display()
            ),
            scale(20),
            scale(120),
            scale(440),
            scale(44),
        );
        let ok = Control::button(
            "OK",
            BUTTON_OK,
            true,
            scale(280),
            scale(162),
            scale(85),
            scale(28),
        );
        let cancel = Control::button(
            "Cancel",
            BUTTON_CANCEL,
            false,
            scale(375),
            scale(162),
            scale(85),
            scale(28),
        );

        let _ = create_control(hwnd, hinstance, font, &header)?;
        let _ = create_control(hwnd, hinstance, font, &info)?;
        let autostart_check = create_control(hwnd, hinstance, font, &autostart_control)?;
        let autosave_check = create_control(hwnd, hinstance, font, &autosave_control)?;
        let _ = create_control(hwnd, hinstance, font, &ok)?;
        let _ = create_control(hwnd, hinstance, font, &cancel)?;

        set_checked(autostart_check, autostart::is_enabled());
        set_checked(autosave_check, app.settings.autosave.enabled);

        Ok(Self {
            hwnd,
            autostart_check,
            autosave_check,
            font,
        })
    }

    pub fn autostart_checked(&self) -> bool {
        is_checked(self.autostart_check)
    }

    pub fn autosave_checked(&self) -> bool {
        is_checked(self.autosave_check)
    }

    /// Destroys the window and releases the UI font.
    pub fn destroy(self) {
        // SAFETY: `self.hwnd` is the window created in `create` and not destroyed yet.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            let _ = DeleteObject(HGDIOBJ(self.font.0));
        }
    }
}

struct Control {
    class: &'static str,
    text: String,
    style: WINDOW_STYLE,
    id: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl Control {
    fn static_text(text: &str, x: i32, y: i32, w: i32, h: i32) -> Self {
        Self {
            class: "STATIC",
            text: text.to_owned(),
            style: WS_CHILD | WS_VISIBLE,
            id: 0,
            x,
            y,
            w,
            h,
        }
    }

    fn checkbox(text: &str, id: usize, x: i32, y: i32, w: i32, h: i32) -> Self {
        Self {
            class: "BUTTON",
            text: text.to_owned(),
            style: WINDOW_STYLE(BS_AUTOCHECKBOX as u32) | WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            id,
            x,
            y,
            w,
            h,
        }
    }

    fn button(text: &str, id: usize, default: bool, x: i32, y: i32, w: i32, h: i32) -> Self {
        let button_style = if default {
            BS_DEFPUSHBUTTON
        } else {
            BS_PUSHBUTTON
        };
        Self {
            class: "BUTTON",
            text: text.to_owned(),
            style: WINDOW_STYLE(button_style as u32) | WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            id,
            x,
            y,
            w,
            h,
        }
    }
}

fn create_ui_font() -> HFONT {
    let mut metrics = NONCLIENTMETRICSW {
        cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    // SAFETY: SystemParametersInfoW fills `metrics`, whose cbSize matches the struct.
    let filled = unsafe {
        SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            metrics.cbSize,
            Some(&mut metrics as *mut _ as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if filled {
        // SAFETY: CreateFontIndirectW copies the LOGFONTW out of `metrics`.
        let font = unsafe { CreateFontIndirectW(&metrics.lfMessageFont) };
        if !font.0.is_null() {
            return font;
        }
    }
    // SAFETY: DEFAULT_GUI_FONT is a shared stock font object.
    HFONT(unsafe { GetStockObject(DEFAULT_GUI_FONT) }.0)
}

fn create_control(
    parent: HWND,
    hinstance: HINSTANCE,
    font: HFONT,
    spec: &Control,
) -> anyhow::Result<HWND> {
    let class = win::wide(spec.class);
    let text = win::wide(&spec.text);
    // SAFETY: CreateWindowExW creates a child control of `parent`; the UTF-16 buffers
    // outlive the call and the control id is passed through the HMENU parameter.
    let control = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class.as_ptr()),
            PCWSTR(text.as_ptr()),
            spec.style,
            spec.x,
            spec.y,
            spec.w,
            spec.h,
            Some(parent),
            Some(HMENU(spec.id as *mut c_void)),
            Some(hinstance),
            None,
        )
    }
    .with_context(|| format!("create control {}", spec.class))?;
    // SAFETY: attaches the UI font to the freshly created child control.
    unsafe {
        SendMessageW(
            control,
            WM_SETFONT,
            Some(WPARAM(font.0 as usize)),
            Some(LPARAM(1)),
        );
    }
    Ok(control)
}

fn is_checked(control: HWND) -> bool {
    // SAFETY: BM_GETCHECK only reads the button state.
    unsafe { SendMessageW(control, BM_GETCHECK, None, None).0 == 1 }
}

fn set_checked(control: HWND, checked: bool) {
    // SAFETY: BM_SETCHECK only updates the button state (1 = BST_CHECKED).
    unsafe {
        SendMessageW(
            control,
            BM_SETCHECK,
            Some(WPARAM(usize::from(checked))),
            None,
        );
    }
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        if !create.is_null() {
            // SAFETY: lpCreateParams is the App pointer passed by SettingsWindow::create.
            let app_ptr = unsafe { (*create).lpCreateParams };
            // SAFETY: stores the App pointer for the lifetime of this window.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize);
            }
        }
        // SAFETY: default handling for WM_NCCREATE.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    // SAFETY: reads back the App pointer stored in WM_NCCREATE.
    let app_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut App;
    if app_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: `app_ptr` points to the live App owned by main while the window exists.
    let app = unsafe { &mut *app_ptr };

    match msg {
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            if id == BUTTON_OK {
                app.apply_settings_from_window();
            } else if id == BUTTON_CANCEL {
                app.close_settings_window();
            }
            LRESULT(0)
        }
        WM_CTLCOLORSTATIC => {
            // Paint static labels with the window background.
            // SAFETY: returns the shared system brush for COLOR_WINDOW.
            LRESULT(unsafe { GetSysColorBrush(COLOR_WINDOW) }.0 as isize)
        }
        WM_CLOSE => {
            app.close_settings_window();
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
