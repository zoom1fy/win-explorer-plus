use std::sync::Mutex;

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::messages::WM_APP_STATUS;
use crate::win::hwnd;

/// Stores a new tray status/tooltip string and asks the main thread to refresh
/// the tray icon when the text actually changed. Safe to call from any thread.
pub fn set_status(status: &Mutex<String>, hwnd_raw: isize, text: &str) {
    let changed = {
        let mut guard = status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *guard == text {
            false
        } else {
            *guard = text.to_owned();
            true
        }
    };
    if changed {
        // SAFETY: the handle is our tray window; posting from a worker thread is allowed.
        let _ = unsafe { PostMessageW(Some(hwnd(hwnd_raw)), WM_APP_STATUS, WPARAM(0), LPARAM(0)) };
    }
}
