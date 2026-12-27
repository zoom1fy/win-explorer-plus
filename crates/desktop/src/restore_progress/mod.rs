//! Non-activating restore-progress toast.
//!
//! A small topmost `WS_POPUP` window (`WxpRestoreProgress`) placed in the
//! bottom-right corner of the primary monitor work area while a restore runs.
//! It never activates or steals focus (`WS_EX_NOACTIVATE`,
//! `WM_MOUSEACTIVATE = MA_NOACTIVATE`) and is painted with Direct2D/DirectWrite
//! in the same dark/light visual language as the settings window and palette:
//! a title, a single-line detail with ellipsis, and a rounded progress bar
//! (accent, or red on failure). The worker thread posts
//! `RestoreProgressEvent` values through `WM_APP_RESTORE_PROGRESS`; a single
//! auto-hide timer hides the toast shortly after the final state.

mod layout;
mod render;
mod state;
mod window;

pub(crate) use self::state::RestoreProgressWindow;

use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, PostMessageW, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

use crate::messages::WM_APP_RESTORE_PROGRESS;
use crate::win;

use self::layout::WorkArea;

const PROGRESS_CLASS: &str = "WxpRestoreProgress";
const PROGRESS_TITLE: &str = "WinExplorer+ Restore Progress";

const TIMER_HIDE: usize = 1;
const AUTO_HIDE_MS: u32 = 1800;

/// Worker-to-UI update delivered through `WM_APP_RESTORE_PROGRESS`.
#[derive(Debug)]
pub(crate) enum RestoreProgressEvent {
    /// Restore is in progress; `progress` is in `0.0..=1.0`.
    Update {
        title: String,
        detail: String,
        progress: f32,
    },
    /// Restore finished; the bar becomes full and turns red when `warning`.
    Finished {
        title: String,
        detail: String,
        warning: bool,
    },
}

impl RestoreProgressEvent {
    /// Posts this event to `hwnd_raw` (the tray window), reclaiming the boxed
    /// payload if the post fails.
    pub(crate) fn post(self, hwnd_raw: isize) {
        let raw = Box::into_raw(Box::new(self));
        // SAFETY: ownership of the boxed payload moves to the window procedure via
        // WM_APP_RESTORE_PROGRESS and is reclaimed there; on failure we reclaim it here.
        let posted = unsafe {
            PostMessageW(
                Some(win::hwnd(hwnd_raw)),
                WM_APP_RESTORE_PROGRESS,
                WPARAM(0),
                LPARAM(raw as isize),
            )
        };
        if posted.is_err() {
            // SAFETY: the message was not queued, so the allocation is still ours.
            unsafe {
                drop(Box::from_raw(raw));
            }
        }
    }
}

/// Clamps a raw progress fraction to `0.0..=1.0`.
pub(crate) fn clamp_progress(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Computes a progress fraction from completed and total counts.
///
/// A zero total yields `0.0` (never `NaN`), and overshoot is clamped to `1.0`.
pub(crate) fn progress_fraction(done: usize, total: usize) -> f32 {
    if total == 0 {
        return 0.0;
    }
    clamp_progress(done as f32 / total as f32)
}

fn primary_work_area() -> WorkArea {
    let mut rect = RECT::default();
    // SAFETY: SPI_GETWORKAREA writes the primary monitor work area into `rect`.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut rect as *mut RECT as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if ok && rect.right > rect.left && rect.bottom > rect.top {
        return WorkArea {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        };
    }
    // SAFETY: reads primary screen metrics as a fallback.
    let (width, height) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    WorkArea {
        left: 0,
        top: 0,
        right: width.max(1),
        bottom: height.max(1),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_fraction_clamps_and_handles_zero_total() {
        assert_eq!(progress_fraction(0, 0), 0.0);
        assert_eq!(progress_fraction(5, 0), 0.0);
        assert!(progress_fraction(0, 0).is_finite());
        assert_eq!(progress_fraction(0, 5), 0.0);
        assert!((progress_fraction(2, 5) - 0.4).abs() < 1e-6);
        assert_eq!(progress_fraction(5, 5), 1.0);
        assert_eq!(progress_fraction(9, 5), 1.0);
        assert_eq!(progress_fraction(usize::MAX, usize::MAX), 1.0);
        assert!((progress_fraction(usize::MAX, 1) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn progress_clamp_handles_non_finite_values() {
        assert_eq!(clamp_progress(f32::NAN), 0.0);
        assert_eq!(clamp_progress(f32::INFINITY), 0.0);
        assert_eq!(clamp_progress(f32::NEG_INFINITY), 0.0);
        assert_eq!(clamp_progress(-0.5), 0.0);
        assert_eq!(clamp_progress(0.25), 0.25);
        assert_eq!(clamp_progress(2.0), 1.0);
    }

    #[test]
    fn creates_hit_tests_and_destroys_the_progress_window() {
        let window = RestoreProgressWindow::create(std::ptr::null_mut()).expect("progress window");
        let hwnd = window.hwnd;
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
        let activate = unsafe {
            windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::WM_MOUSEACTIVATE,
                Some(windows::Win32::Foundation::WPARAM(0)),
                Some(windows::Win32::Foundation::LPARAM(0)),
            )
        };
        assert_eq!(
            activate.0,
            windows::Win32::UI::WindowsAndMessaging::MA_NOACTIVATE as isize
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

        window.destroy();
        assert!(
            !unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)) }.as_bool()
        );
    }
}
