//! Small Win32 helpers shared by the desktop modules.

use std::ffi::c_void;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;

/// NUL-terminated UTF-16 copy of `text`.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn hwnd(raw: isize) -> HWND {
    HWND(raw as *mut c_void)
}

pub fn raw(window: HWND) -> isize {
    window.0 as isize
}

/// Brings `window` to the foreground. Returns `false` when Windows denies the
/// request (foreground stealing prevention).
pub fn focus(window: HWND) -> bool {
    // SAFETY: `window` is an existing top-level window handle checked by the caller.
    unsafe { SetForegroundWindow(window).as_bool() }
}
