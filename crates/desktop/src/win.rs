//! Small Win32 helpers shared by the desktop modules.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use anyhow::anyhow;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    PostMessageW, SW_SHOWNORMAL, SetForegroundWindow, WM_APP,
};
use windows::core::PCWSTR;

/// Private message posted to the overlay thread's hidden wake window to
/// interrupt its `MsgWaitForMultipleObjects` wait. `lparam` is `0` for a
/// generic wake (cache/worker/stop) or a tracked target HWND raw value for a
/// window-specific WinEvent wake.
pub(crate) const OVERLAY_WAKE_MESSAGE: u32 = WM_APP + 1;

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

/// Wakes the overlay thread by posting [`OVERLAY_WAKE_MESSAGE`] to its hidden
/// wake window. A zero handle (overlay thread not started yet or already
/// stopped) is a no-op.
pub(crate) fn post_overlay_wake(wake_hwnd_raw: isize, target_hwnd_raw: isize) {
    if wake_hwnd_raw == 0 {
        return;
    }
    // SAFETY: `wake_hwnd_raw` is registered by the overlay thread for its
    // lifetime; a stale handle only makes PostMessageW fail, which is ignored.
    let _ = unsafe {
        PostMessageW(
            Some(hwnd(wake_hwnd_raw)),
            OVERLAY_WAKE_MESSAGE,
            WPARAM(0),
            LPARAM(target_hwnd_raw),
        )
    };
}

/// Brings `window` to the foreground. Returns `false` when Windows denies the
/// request (foreground stealing prevention).
pub fn focus(window: HWND) -> bool {
    // SAFETY: `window` is an existing top-level window handle checked by the caller.
    unsafe { SetForegroundWindow(window).as_bool() }
}

/// Opens `path` with the shell's default handler (File Explorer for folders).
pub fn open_path(path: &Path) -> anyhow::Result<()> {
    shell_open(&wide_os(path))
}

/// Opens `url` in the user's default browser.
pub fn open_url(url: &str) -> anyhow::Result<()> {
    shell_open(&wide(url))
}

fn shell_open(target: &[u16]) -> anyhow::Result<()> {
    let operation = wide("open");
    // SAFETY: both wide strings are NUL-terminated and outlive the synchronous
    // call; ShellExecuteW does not retain the pointers.
    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(operation.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = result.0 as isize;
    if code <= 32 {
        return Err(anyhow!("ShellExecuteW failed with code {code}"));
    }
    Ok(())
}

fn wide_os(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}
