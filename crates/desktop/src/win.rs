//! Small Win32 helpers shared by the desktop modules.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use anyhow::anyhow;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNORMAL, SetForegroundWindow};
use windows::core::PCWSTR;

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
