//! Modern custom-drawn settings window.
//!
//! The window is a borderless DWM-rounded popup painted with Direct2D and
//! DirectWrite, matching the palette and tab overlay: toggle cards for
//! autostart, minimized startup, restore prompt and autosave, steppers for the
//! autosave interval and snapshot history limit, a data-folder card with Open
//! folder / Copy path buttons, and Save / Cancel buttons. The header info
//! button toggles an About view with version, license and repository details.
//! Keyboard focus (Tab / Shift+Tab, Space, Enter, Esc, Left/Right for steppers)
//! and mouse interaction are handled directly; there are no native child controls.

mod hit_test;
mod layout;
mod paint;
mod render;
mod state;

use std::ffi::c_void;
use std::mem::size_of;

use anyhow::{Context, anyhow};
use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1CreateFactory, ID2D1Factory,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory,
};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, GWLP_USERDATA, GetSystemMetrics,
    GetWindowLongPtrW, IDC_ARROW, LoadCursorW, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN,
    SWP_NOACTIVATE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, WM_CHAR, WM_CLOSE,
    WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_NCCALCSIZE, WM_NCCREATE, WM_NCHITTEST, WM_PAINT, WM_SYSCHAR, WM_SYSKEYDOWN, WNDCLASSEXW,
    WS_EX_APPWINDOW, WS_POPUP, WS_THICKFRAME,
};
use windows::core::PCWSTR;

use crate::app::App;
use crate::app_icon;
use crate::autostart;
use crate::palette::system_uses_dark_theme;
use crate::win;
use wxp_core::{Hotkey, MAX_SNAPSHOT_LIMIT, MIN_SNAPSHOT_LIMIT, normalize_autosave_interval_ms};

use self::hit_test::Focus;
use self::layout::{HEIGHT, WIDTH};
use self::render::{accent_color, create_formats};

pub use self::state::SettingsWindow;

pub const SETTINGS_CLASS: &str = "WxpSettingsWindow";
pub const SETTINGS_TITLE: &str = "WinExplorer+ Settings";
pub(crate) const REPOSITORY_URL: &str = "https://github.com/zoom1fy/win-explorer-plus";

pub(crate) enum SettingsAction {
    None,
    Save,
    Cancel,
    OpenDataFolder,
    CopyDataPath,
    OpenRepository,
    Update,
}

pub(crate) enum SettingsKeyAction {
    None,
    Save,
    Cancel,
    OpenDataFolder,
    CopyDataPath,
    OpenRepository,
    Update,
}

impl SettingsWindow {
    /// Creates the hidden modern settings window.
    ///
    /// `app_ptr` is stored in `GWLP_USERDATA` so the window procedure can call
    /// back into the single `App` owned by `main`.
    pub fn create(app: &App, app_ptr: *mut App) -> anyhow::Result<Self> {
        Self::create_with(
            app.settings.startup.prompt_restore,
            app.settings.startup.start_minimized,
            app.settings.autosave.enabled,
            app.settings.autosave.poll_interval_ms,
            app.settings.autosave.history_limit,
            app.settings.hotkey.clone(),
            app.paths.root().display().to_string(),
            app_ptr,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn create_with(
        prompt_restore_enabled: bool,
        start_minimized_enabled: bool,
        autosave_enabled: bool,
        autosave_interval_ms: u64,
        history_limit: usize,
        hotkey: Hotkey,
        data_path: String,
        app_ptr: *mut App,
    ) -> anyhow::Result<Self> {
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
            hIcon: app_icon::large(),
            // SAFETY: IDC_ARROW is a shared system cursor.
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            hbrBackground: Default::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            hIconSm: app_icon::small(),
        };
        // SAFETY: `wc` is fully initialized with cbSize and a valid class name pointer.
        let atom = unsafe { RegisterClassExW(&wc) };
        if atom == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
            return Err(anyhow!("RegisterClassExW failed for the settings window"));
        }

        // SAFETY: reads the system DPI (per-monitor awareness v2 is enabled in main).
        let dpi = unsafe { GetDpiForSystem() }.max(96);
        let scale = dpi as f32 / 96.0;
        let width = (WIDTH * scale).round() as i32;
        let height = (HEIGHT * scale).round() as i32;
        // SAFETY: reads primary screen metrics.
        let (screen_width, screen_height) =
            unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        let x = (screen_width - width) / 2;
        let y = (screen_height - height) / 2;
        let title = win::wide(SETTINGS_TITLE);
        let style = WS_POPUP | WS_THICKFRAME;

        // SAFETY: CreateWindowExW creates the window and passes `app_ptr` to WM_NCCREATE.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_APPWINDOW,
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

        let dark = system_uses_dark_theme();
        let accent = accent_color();
        apply_dwm_attributes(hwnd, dark);

        // SAFETY: creates the single-threaded D2D factory; no options are needed.
        let factory: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
                .context("D2D1CreateFactory(settings)")?;
        // SAFETY: creates the shared DirectWrite factory.
        let write_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
                .context("DWriteCreateFactory(settings)")?;
        let formats = create_formats(&write_factory, scale).ok();

        Ok(Self {
            hwnd,
            factory,
            write_factory,
            target: None,
            logo: None,
            target_size: (0, 0),
            formats,
            brushes: None,
            autostart_enabled: autostart::is_enabled(),
            start_minimized_enabled,
            prompt_restore_enabled,
            autosave_enabled,
            autosave_interval_ms: normalize_autosave_interval_ms(autosave_interval_ms),
            history_limit: history_limit.clamp(MIN_SNAPSHOT_LIMIT, MAX_SNAPSHOT_LIMIT),
            hotkey,
            capturing_hotkey: false,
            hotkey_error: None,
            focus: Focus::Autostart,
            hover: None,
            dark,
            accent,
            scale,
            tracking_mouse: false,
            data_path,
            show_about: false,
            available_update: None,
        })
    }
}

fn apply_dwm_attributes(hwnd: HWND, dark: bool) {
    // SAFETY: all pointers refer to initialized values valid for the calls.
    unsafe {
        let backdrop = DWMSBT_TRANSIENTWINDOW;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop as *const _ as *const c_void,
            size_of_val(&backdrop) as u32,
        );
        let dark_flag: i32 = i32::from(dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_flag as *const _ as *const c_void,
            size_of_val(&dark_flag) as u32,
        );
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const c_void,
            size_of_val(&corner) as u32,
        );
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
    }
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCALCSIZE && wparam.0 != 0 {
        return LRESULT(0);
    }
    if msg == WM_ERASEBKGND {
        return LRESULT(1);
    }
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
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            // SAFETY: BeginPaint/EndPaint bracket our Direct2D drawing for this window.
            unsafe {
                let _ = BeginPaint(hwnd, &mut paint);
            }
            app.settings_render();
            // SAFETY: pairs with BeginPaint above.
            unsafe {
                let _ = EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            LRESULT(app.settings_nchittest(x, y))
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            app.settings_mouse_move(x, y);
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            app.settings_mouse_leave();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            app.settings_click(x, y);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            app.settings_key(wparam.0 as u32);
            LRESULT(0)
        }
        WM_CHAR => {
            if app.settings_is_capturing_hotkey() {
                LRESULT(0)
            } else {
                // SAFETY: default handling for translated characters.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
        WM_SYSKEYDOWN => {
            if app.settings_is_capturing_hotkey() {
                app.settings_key(wparam.0 as u32);
                LRESULT(0)
            } else {
                // SAFETY: default handling for system key combinations such as Alt+F4.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
        // The settings window has no menu mnemonics; suppressing WM_SYSCHAR also
        // prevents a beep after Alt-based hotkey capture.
        WM_SYSCHAR => LRESULT(0),
        WM_KILLFOCUS => {
            app.settings_focus_lost();
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = ((wparam.0 >> 16) & 0xFFFF) as u32;
            let suggested = lparam.0 as *const RECT;
            if !suggested.is_null() {
                // SAFETY: Windows passes a valid suggested window rect for the new DPI.
                let rect = unsafe { *suggested };
                // SAFETY: moves our own window to the suggested DPI-scaled rect.
                let _ = unsafe {
                    SetWindowPos(
                        hwnd,
                        None,
                        rect.left,
                        rect.top,
                        rect.right - rect.left,
                        rect.bottom - rect.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                };
            }
            app.settings_set_dpi(dpi);
            LRESULT(0)
        }
        WM_CLOSE => {
            app.close_settings_window();
            LRESULT(0)
        }
        // SAFETY: default handling for all other messages.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::layout::{CLOSE_RECT, hotkey_rect, update_button_rect};
    use super::*;
    use crate::hotkey::HeldModifiers;
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_ESCAPE};
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, HTCAPTION, HTCLIENT};
    use wxp_core::Hotkey;

    #[test]
    fn creates_hit_tests_and_destroys_the_settings_window() {
        let mut window = SettingsWindow::create_with(
            true,
            true,
            true,
            30_000,
            5,
            Hotkey::default(),
            r"C:\data".to_owned(),
            std::ptr::null_mut(),
        )
        .expect("settings window");
        assert!(window.start_minimized_checked());
        assert!(window.prompt_restore_checked());
        assert!(window.autosave_checked());
        assert_eq!(window.autosave_interval_ms(), 30_000);
        assert_eq!(window.history_limit(), 5);
        let hwnd = window.hwnd;

        window.set_available_update(Some("9.9.9".to_owned()));
        window.set_about(true);
        let update_button = update_button_rect();
        let click_x = ((update_button.x + update_button.w / 2.0) * window.scale).round() as i32;
        let click_y = ((update_button.y + update_button.h / 2.0) * window.scale).round() as i32;
        assert!(matches!(
            window.click(click_x, click_y),
            SettingsAction::Update
        ));
        assert!(unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)) }.as_bool());

        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetWindowRect(hwnd, &mut rect) }.expect("window rect");
        let scale = window.scale;
        let caption_x = rect.left + (120.0 * scale).round() as i32;
        let caption_y = rect.top + (12.0 * scale).round() as i32;
        assert_eq!(window.nc_hit_test(caption_x, caption_y), HTCAPTION as isize);
        let close_x = rect.left + ((CLOSE_RECT.x + CLOSE_RECT.w / 2.0) * scale).round() as i32;
        let close_y = rect.top + ((CLOSE_RECT.y + CLOSE_RECT.h / 2.0) * scale).round() as i32;
        assert_eq!(window.nc_hit_test(close_x, close_y), HTCLIENT as isize);
        let body_y = rect.top + (100.0 * scale).round() as i32;
        assert_eq!(window.nc_hit_test(caption_x, body_y), HTCLIENT as isize);

        window.destroy();
        assert!(
            !unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)) }.as_bool()
        );
    }

    #[test]
    fn captures_hotkeys_with_modifiers_and_cancels_with_escape() {
        let mut window = SettingsWindow::create_with(
            true,
            true,
            true,
            30_000,
            5,
            Hotkey::default(),
            r"C:\data".to_owned(),
            std::ptr::null_mut(),
        )
        .expect("settings window");
        let rect = hotkey_rect();
        let click_x = ((rect.x + rect.w / 2.0) * window.scale).round() as i32;
        let click_y = ((rect.y + rect.h / 2.0) * window.scale).round() as i32;
        assert!(matches!(
            window.click(click_x, click_y),
            SettingsAction::None
        ));
        assert!(window.is_capturing_hotkey());

        // Modifier-only key presses keep capture active.
        let _ = window.key(u32::from(VK_CONTROL.0), HeldModifiers::default());
        assert!(window.is_capturing_hotkey());

        // A bare key is rejected and capture stays active.
        let _ = window.key(u32::from(b'K'), HeldModifiers::default());
        assert!(window.is_capturing_hotkey());
        assert_eq!(window.hotkey(), Hotkey::default());

        // Modifier + key captures a new binding.
        let modifiers = HeldModifiers {
            ctrl: true,
            alt: true,
            shift: false,
            win: false,
        };
        let _ = window.key(u32::from(b'K'), modifiers);
        assert!(!window.is_capturing_hotkey());
        assert_eq!(window.hotkey().to_string(), "Ctrl+Alt+K");

        // Esc cancels an in-progress capture and keeps the previous binding.
        let _ = window.click(click_x, click_y);
        assert!(window.is_capturing_hotkey());
        let _ = window.key(u32::from(VK_ESCAPE.0), modifiers);
        assert!(!window.is_capturing_hotkey());
        assert_eq!(window.hotkey().to_string(), "Ctrl+Alt+K");

        window.destroy();
    }
}
