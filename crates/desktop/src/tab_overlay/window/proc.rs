//! Overlay and wake window procedures.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, DefWindowProcW, GWLP_USERDATA, GetCursorPos, GetWindowLongPtrW, HTCLIENT,
    MA_NOACTIVATE, SetWindowLongPtrW, WM_CONTEXTMENU, WM_ERASEBKGND, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCCALCSIZE, WM_NCCREATE, WM_NCHITTEST, WM_PAINT, WM_RBUTTONUP,
};

use crate::win;

use super::super::app::OverlayApp;

/// Reads back the `OverlayApp` pointer stored on an editor/menu window during
/// `WM_NCCREATE`.
pub(super) fn editor_app_pointer(hwnd: HWND) -> *mut OverlayApp {
    // SAFETY: reads the user-data slot Windows stored for our own window.
    unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut OverlayApp }
}

/// Window procedure of the hidden wake window that forwards WinEvent
/// location notifications from the hook callback to the overlay thread state.
///
/// # Safety
/// Called by Windows with a valid window handle.
pub(super) unsafe extern "system" fn overlay_wake_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        if !create.is_null() {
            // SAFETY: lpCreateParams is the OverlayApp pointer passed by run().
            let app_ptr = unsafe { (*create).lpCreateParams };
            // SAFETY: stores the pointer for the lifetime of this wake window.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize);
            }
        }
        // SAFETY: default handling for WM_NCCREATE.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    if msg == win::OVERLAY_WAKE_MESSAGE {
        let app_ptr = editor_app_pointer(hwnd);
        if !app_ptr.is_null() {
            // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by the
            // overlay thread (this callback runs on that same thread).
            let app = unsafe { &mut *app_ptr };
            app.note_wake(lparam.0);
        }
        return LRESULT(0);
    }
    // SAFETY: default handling for the wake window.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// # Safety
/// Called by Windows with a valid window handle.
pub(super) unsafe extern "system" fn overlay_wnd_proc(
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
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    if msg == WM_ERASEBKGND {
        return LRESULT(1);
    }
    if msg == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        if !create.is_null() {
            // SAFETY: lpCreateParams is the OverlayApp pointer passed by create_overlay.
            let app_ptr = unsafe { (*create).lpCreateParams };
            // SAFETY: stores the pointer for the lifetime of this overlay window.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize);
            }
        }
        // SAFETY: default handling for WM_NCCREATE.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: reads back the OverlayApp pointer stored in WM_NCCREATE.
    let app_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut OverlayApp;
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
            app.render(hwnd);
            // SAFETY: pairs with BeginPaint above.
            unsafe {
                let _ = EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            app.wake = true;
            app.handle_mouse_move(hwnd, x, y);
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            app.wake = true;
            app.handle_mouse_leave(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            app.wake = true;
            app.handle_left_down(hwnd, x, y);
            LRESULT(0)
        }
        WM_LBUTTONUP => LRESULT(0),
        WM_LBUTTONDBLCLK => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            app.wake = true;
            app.handle_left_double_click(hwnd, x, y);
            LRESULT(0)
        }
        WM_MBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            app.wake = true;
            app.handle_middle_down(hwnd, x, y);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            app.wake = true;
            app.handle_mouse_wheel(hwnd, delta);
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            app.wake = true;
            app.handle_right_click(hwnd, x, y);
            LRESULT(0)
        }
        WM_CONTEXTMENU => {
            let point = if lparam.0 == -1 {
                let mut cursor = POINT::default();
                // SAFETY: valid out pointer.
                if unsafe { GetCursorPos(&mut cursor) }.is_err() {
                    return LRESULT(0);
                }
                cursor
            } else {
                POINT {
                    x: (lparam.0 & 0xFFFF) as i16 as i32,
                    y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
                }
            };
            app.wake = true;
            app.handle_context_menu(hwnd, point);
            LRESULT(0)
        }
        // SAFETY: default handling for all other messages.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
