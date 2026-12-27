//! Alias editor window procedure.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, DefWindowProcW, GWLP_USERDATA, HTCLIENT, SetWindowLongPtrW, WA_INACTIVE,
    WM_ACTIVATE, WM_CHAR, WM_CLOSE, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS, WM_NCCALCSIZE,
    WM_NCCREATE, WM_NCHITTEST, WM_PAINT, WM_SETFOCUS, WM_TIMER,
};

use super::super::alias_editor::EDITOR_CARET_TIMER_ID;
use super::proc::editor_app_pointer;

/// Window procedure of the temporary inline alias editor.
///
/// # Safety
/// Called by Windows with a valid window handle.
pub(super) unsafe extern "system" fn alias_editor_wnd_proc(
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
            // SAFETY: lpCreateParams is the OverlayApp pointer passed by start_alias_edit.
            let app_ptr = unsafe { (*create).lpCreateParams };
            // SAFETY: stores the pointer for the lifetime of this editor window.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize);
            }
        }
        // SAFETY: default handling for WM_NCCREATE.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let app_ptr = editor_app_pointer(hwnd);
    match msg {
        WM_PAINT => {
            if !app_ptr.is_null() {
                let mut paint = PAINTSTRUCT::default();
                // SAFETY: BeginPaint/EndPaint bracket our Direct2D drawing.
                unsafe {
                    let _ = BeginPaint(hwnd, &mut paint);
                }
                // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by the overlay thread.
                unsafe {
                    (&mut *app_ptr).render_editor(hwnd);
                }
                // SAFETY: pairs with BeginPaint above.
                unsafe {
                    let _ = EndPaint(hwnd, &paint);
                }
            }
            LRESULT(0)
        }
        WM_CHAR => {
            if !app_ptr.is_null() {
                // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by the overlay thread.
                unsafe {
                    let app = &mut *app_ptr;
                    app.editor_input_char(hwnd, wparam.0 as u32);
                    app.wake = true;
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if !app_ptr.is_null() {
                // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by the overlay thread.
                unsafe {
                    let app = &mut *app_ptr;
                    app.editor_key(hwnd, wparam.0 as u32);
                    app.wake = true;
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if !app_ptr.is_null() && wparam.0 == EDITOR_CARET_TIMER_ID {
                // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by the overlay thread.
                let app = unsafe { &mut *app_ptr };
                if let Some(editor) = app.editor.as_mut().filter(|editor| editor.hwnd == hwnd) {
                    editor.caret_visible = !editor.caret_visible;
                    editor.invalidate();
                }
            }
            LRESULT(0)
        }
        WM_SETFOCUS => {
            if !app_ptr.is_null() {
                // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by the overlay thread.
                let app = unsafe { &mut *app_ptr };
                if let Some(editor) = app.editor.as_mut().filter(|editor| editor.hwnd == hwnd) {
                    editor.focus_acquired = true;
                    editor.focus_lost = false;
                }
                app.wake = true;
            }
            LRESULT(0)
        }
        WM_KILLFOCUS | WM_ACTIVATE => {
            let inactive = msg != WM_ACTIVATE || (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE;
            if inactive && !app_ptr.is_null() {
                // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by the overlay thread.
                let app = unsafe { &mut *app_ptr };
                if let Some(editor) = app.editor.as_mut().filter(|editor| editor.hwnd == hwnd) {
                    if editor.focus_acquired {
                        editor.focus_lost = true;
                    }
                }
                app.wake = true;
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            if !app_ptr.is_null() {
                // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by the overlay thread.
                let app = unsafe { &mut *app_ptr };
                if let Some(editor) = app.editor.as_mut().filter(|editor| editor.hwnd == hwnd) {
                    editor.focus_lost = true;
                }
                app.wake = true;
            }
            LRESULT(0)
        }
        // SAFETY: default handling for all other messages.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
