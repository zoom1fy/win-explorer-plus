use std::ffi::c_void;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowTextW, IsWindowVisible};

pub(crate) fn window_title(handle: isize) -> String {
    let window = HWND(handle as *mut c_void);
    let mut buffer = [0u16; 512];
    // SAFETY: `buffer` is a valid writable slice and the handle comes from the
    // shell; an invalid handle simply returns zero.
    let length = unsafe { GetWindowTextW(window, &mut buffer) };
    if length <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..length as usize])
}

pub(crate) fn is_visible(handle: isize) -> bool {
    let window = HWND(handle as *mut c_void);
    // SAFETY: `IsWindowVisible` only reads the window state.
    unsafe { IsWindowVisible(window).as_bool() }
}
