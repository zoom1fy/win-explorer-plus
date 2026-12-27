//! Command palette: a native Win32 popup rendered with Direct2D and DirectWrite.
//!
//! The palette is a borderless topmost window with a Win11 flyout backdrop.
//! It shows all Explorer tabs (filtered as you type) and, when the query starts
//! with `>`, a list of commands (restore/save session, presets, settings).
//! Rendering is pure Direct2D; input is handled by `palette_wnd_proc`, which
//! delegates every action to `App`.

mod hit_test;
mod layout;
mod render;
mod state;
mod window;

use std::mem::size_of;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
    DwmGetColorizationColor, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    PAINTSTRUCT,
};
use windows::Win32::System::Threading::AttachThreadInput;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CREATESTRUCTW, DefWindowProcW, GWLP_USERDATA, GetCursorPos,
    GetForegroundWindow, GetSystemMetrics, GetWindowLongPtrW, GetWindowThreadProcessId, HTCLIENT,
    SM_CXSCREEN, SM_CYSCREEN, SetForegroundWindow, SetWindowLongPtrW, SwitchToThisWindow,
    WA_INACTIVE, WM_ACTIVATE, WM_CHAR, WM_CLOSE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP,
    WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCCREATE, WM_NCHITTEST, WM_PAINT, WM_TIMER,
};
use windows::core::BOOL;
use wxp_core::{Location, WindowHandle};

use crate::app::App;
use crate::messages::WM_APP_PALETTE_REFRESH;

pub(crate) use self::state::Palette;

pub(crate) const PALETTE_CLASS: &str = "WxpPaletteWindow";
pub(crate) const PALETTE_TITLE: &str = "WinExplorer+ Palette";
pub(crate) const TIMER_CARET: usize = 1;
const CARET_BLINK_MS: u32 = 530;

/// Result of committing the inline alias editor.
pub(crate) struct AliasEditRequest {
    pub window: WindowHandle,
    pub tab_index: u32,
    pub location: Location,
    pub raw_alias: String,
}

/// Window procedure of the palette window.
///
/// # Safety
/// Called by Windows with a valid window handle.
pub(crate) unsafe extern "system" fn palette_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Borderless custom frame: the whole window rect is client area.
    if msg == WM_NCCALCSIZE && wparam.0 != 0 {
        return LRESULT(0);
    }
    // No resize borders; the palette is not resizable by the user.
    if msg == WM_NCHITTEST {
        return LRESULT(HTCLIENT as isize);
    }
    // D2D paints every pixel; skip the default background erase.
    if msg == WM_ERASEBKGND {
        return LRESULT(1);
    }

    if msg == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        if !create.is_null() {
            // SAFETY: lpCreateParams is the App pointer passed by Palette::create.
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
        // SAFETY: default handling before the pointer is installed or after it is cleared.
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
            app.palette_render();
            // SAFETY: pairs with BeginPaint above.
            unsafe {
                let _ = EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                if ch >= ' ' && ch != '\u{7f}' {
                    app.palette_input_char(ch);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            app.palette_key(wparam.0 as u32);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_CARET {
                app.palette_toggle_caret();
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            app.palette_click(x, y);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
            if delta != 0 {
                app.palette_wheel(delta);
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                // Hide only when the palette actually had focus before: showing an
                // inactive palette may deliver WA_INACTIVE before/without activation.
                // Transient deactivations while we bring the palette to the
                // foreground inside `open` must not hide it again.
                if !app.palette_is_activating() && app.palette_deactivate() {
                    app.hide_palette();
                }
            } else {
                app.palette_set_active();
            }
            LRESULT(0)
        }
        WM_APP_PALETTE_REFRESH => {
            app.refresh_palette_data();
            LRESULT(0)
        }
        WM_CLOSE => {
            app.hide_palette();
            LRESULT(0)
        }
        // SAFETY: default handling for all other messages.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn apply_dwm_attributes(hwnd: HWND, dark: bool) {
    // SAFETY: all pointers refer to initialized values that live for the duration of each call.
    unsafe {
        let backdrop = DWMSBT_TRANSIENTWINDOW;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop as *const _ as *const std::ffi::c_void,
            size_of_val(&backdrop) as u32,
        );
        let dark_flag: i32 = i32::from(dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_flag as *const _ as *const std::ffi::c_void,
            size_of_val(&dark_flag) as u32,
        );
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const std::ffi::c_void,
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

/// Brings the palette to the foreground even when another application owns
/// the foreground window: temporarily attaches our input queue to the current
/// foreground thread, then brings our window to the top and activates it.
pub(crate) fn force_foreground(hwnd: HWND) {
    // SAFETY: all handles are valid; AttachThreadInput pairs are balanced.
    unsafe {
        let foreground = GetForegroundWindow();
        let foreground_thread = GetWindowThreadProcessId(foreground, None);
        // The palette window belongs to the current (UI) thread.
        let current_thread = GetWindowThreadProcessId(hwnd, None);
        let attached = foreground_thread != 0
            && foreground_thread != current_thread
            && AttachThreadInput(current_thread, foreground_thread, true).as_bool();
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        if attached {
            let _ = AttachThreadInput(current_thread, foreground_thread, false);
        }
        let _ = SetFocus(Some(hwnd));
        if GetForegroundWindow() != hwnd {
            // Fallback for foreground-lock cases where SetForegroundWindow is denied.
            SwitchToThisWindow(hwnd, true);
            let _ = SetFocus(Some(hwnd));
        }
        if GetForegroundWindow() != hwnd {
            tracing::warn!("desktop: could not bring the window to the foreground");
        }
    }
}

fn cursor_monitor_work_area() -> (RECT, u32) {
    let mut point = POINT::default();
    // SAFETY: valid out pointer; failure keeps the default point.
    unsafe {
        let _ = GetCursorPos(&mut point);
    }
    // SAFETY: MonitorFromPoint never fails (falls back to the nearest monitor).
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        rcMonitor: RECT::default(),
        rcWork: RECT::default(),
        dwFlags: 0,
    };
    // SAFETY: `info.cbSize` is set and the pointer is valid.
    let work = if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        info.rcWork
    } else {
        // SAFETY: reads primary screen metrics.
        let (width, height) =
            unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        }
    };
    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    // SAFETY: both out pointers are valid; failure keeps the 96 DPI fallback.
    let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    (work, dpi_x.max(96))
}

pub(crate) fn system_uses_dark_theme() -> bool {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    let current_user = RegKey::predef(HKEY_CURRENT_USER);
    current_user
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|key| key.get_value::<u32, _>("AppsUseLightTheme"))
        .map(|light| light == 0)
        .unwrap_or(false)
}

pub(crate) fn accent_color() -> (f32, f32, f32) {
    let mut colorization = 0u32;
    let mut opaque_blend = BOOL::default();
    // SAFETY: both out pointers are valid.
    let ok = unsafe { DwmGetColorizationColor(&mut colorization, &mut opaque_blend) }.is_ok();
    if ok {
        let red = ((colorization >> 16) & 0xFF) as f32 / 255.0;
        let green = ((colorization >> 8) & 0xFF) as f32 / 255.0;
        let blue = (colorization & 0xFF) as f32 / 255.0;
        (red, green, blue)
    } else {
        (0.0, 0.47, 0.83)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_hit_tests_and_destroys_the_palette_window() {
        let palette = Palette::create(std::ptr::null_mut()).expect("palette window");
        let hwnd = palette.hwnd();
        assert!(unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)) }.as_bool());
        let hit = unsafe {
            windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::WM_NCHITTEST,
                Some(windows::Win32::Foundation::WPARAM(0)),
                Some(windows::Win32::Foundation::LPARAM(0)),
            )
        };
        assert_eq!(
            hit.0,
            windows::Win32::UI::WindowsAndMessaging::HTCLIENT as isize
        );
        let erase = unsafe {
            windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::WM_ERASEBKGND,
                Some(windows::Win32::Foundation::WPARAM(0)),
                Some(windows::Win32::Foundation::LPARAM(0)),
            )
        };
        assert_eq!(erase.0, 1);
        palette.destroy();
        assert!(
            !unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)) }.as_bool()
        );
    }
}
