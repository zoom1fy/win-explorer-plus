//! Overlay context-menu window class registration and procedure.

use std::mem::size_of;

use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, DefWindowProcW, GWLP_USERDATA, HTCLIENT, IDC_ARROW, LoadCursorW, MA_NOACTIVATE,
    RegisterClassExW, SetWindowLongPtrW, WA_INACTIVE, WM_ACTIVATE, WM_CLOSE, WM_DPICHANGED,
    WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_NCCALCSIZE, WM_NCCREATE, WM_NCHITTEST, WM_PAINT, WNDCLASS_STYLES, WNDCLASSEXW,
};
use windows::core::PCWSTR;

use crate::overlay_menu_view::OVERLAY_MENU_CLASS;
use crate::win;

use super::proc::editor_app_pointer;

/// Registers the window class used by the overlay context menu popup.
///
/// Called once on the overlay thread before any menu window is created; tests
/// call it directly to exercise the real menu window lifecycle.
pub(crate) fn register_overlay_menu_class(hinstance: HINSTANCE) -> anyhow::Result<()> {
    let menu_class_name = win::wide(OVERLAY_MENU_CLASS);
    let menu_wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: WNDCLASS_STYLES(0),
        lpfnWndProc: Some(overlay_menu_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: crate::app_icon::large(),
        // SAFETY: IDC_ARROW is a shared system cursor.
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
        hbrBackground: Default::default(),
        lpszMenuName: PCWSTR::null(),
        lpszClassName: PCWSTR(menu_class_name.as_ptr()),
        hIconSm: crate::app_icon::small(),
    };
    // SAFETY: `menu_wc` is fully initialized with cbSize and a valid class name.
    let menu_atom = unsafe { RegisterClassExW(&menu_wc) };
    if menu_atom == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
        anyhow::bail!("RegisterClassExW(context menu) failed");
    }
    Ok(())
}

/// Window procedure of the custom context menu popup (main card and submenu).
///
/// # Safety
/// Called by Windows with a valid window handle.
unsafe extern "system" fn overlay_menu_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCALCSIZE && wparam.0 != 0 {
        return LRESULT(0);
    }
    if msg == WM_NCHITTEST {
        return LRESULT(HTCLIENT as isize);
    }
    if msg == WM_ERASEBKGND {
        return LRESULT(1);
    }
    if msg == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        if !create.is_null() {
            // SAFETY: lpCreateParams is the OverlayApp pointer passed by show_context_menu.
            let app_ptr = unsafe { (*create).lpCreateParams };
            // SAFETY: stores the pointer for the lifetime of this menu window.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize);
            }
        }
        // SAFETY: default handling for WM_NCCREATE.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let app_ptr = editor_app_pointer(hwnd);
    if app_ptr.is_null() {
        // SAFETY: default handling before the pointer is installed or after clearing.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by the overlay thread.
    let app = unsafe { &mut *app_ptr };
    match msg {
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            // SAFETY: BeginPaint/EndPaint bracket our Direct2D drawing.
            unsafe {
                let _ = BeginPaint(hwnd, &mut paint);
            }
            app.render_menu(hwnd);
            // SAFETY: pairs with BeginPaint above.
            unsafe {
                let _ = EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            app.menu_mouse_move(hwnd, x, y);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            app.wake = true;
            app.menu_left_up(hwnd, x, y);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            app.wake = true;
            app.menu_key(hwnd, wparam.0 as u32);
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let active = (wparam.0 & 0xFFFF) as u32 != WA_INACTIVE;
            app.wake = true;
            app.menu_activate(hwnd, active);
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            app.wake = true;
            app.menu_kill_focus(hwnd);
            LRESULT(0)
        }
        WM_CLOSE => {
            app.wake = true;
            app.menu_close_request(hwnd);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            app.wake = true;
            app.menu_dpi_changed();
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => {
            if app.menu_is_submenu(hwnd) {
                LRESULT(MA_NOACTIVATE as isize)
            } else {
                // SAFETY: default handling activates the main menu on click.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
        // SAFETY: default handling for all other messages.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
