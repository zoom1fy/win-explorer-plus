//! Toast window state, timers, and visibility transitions.

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::{ID2D1Factory, ID2D1HwndRenderTarget};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, KillTimer, SW_HIDE, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SetTimer,
    SetWindowPos, ShowWindow,
};

use super::layout::{HEIGHT_DIP, MARGIN_DIP, WIDTH_DIP, place_toast};
use super::render::{Brushes, Formats, accent_color};
use super::{AUTO_HIDE_MS, TIMER_HIDE, apply_dwm_attributes, clamp_progress, primary_work_area};
use crate::palette::system_uses_dark_theme;

/// Borderless non-activating toast window and its Direct2D resources.
pub(crate) struct RestoreProgressWindow {
    pub hwnd: HWND,
    pub(super) factory: ID2D1Factory,
    pub(super) write_factory: IDWriteFactory,
    pub(super) target: Option<ID2D1HwndRenderTarget>,
    pub(super) target_size: (u32, u32),
    pub(super) formats: Option<Formats>,
    pub(super) brushes: Option<Brushes>,
    pub(super) title: String,
    pub(super) detail: String,
    pub(super) progress: f32,
    pub(super) warning: bool,
    pub(super) finished: bool,
    pub(super) dark: bool,
    pub(super) accent: (f32, f32, f32),
    pub(super) scale: f32,
    pub(super) timer_active: bool,
}

impl RestoreProgressWindow {
    /// Updates the toast text/progress and shows it without activating it.
    pub(crate) fn update(&mut self, title: &str, detail: &str, progress: f32) {
        self.stop_timer();
        self.title.clear();
        self.title.push_str(title);
        self.detail.clear();
        self.detail.push_str(detail);
        self.progress = clamp_progress(progress);
        self.warning = false;
        self.finished = false;
        self.show_no_activate();
    }

    /// Shows the final result with a full bar (red when `warning`) and starts
    /// the one-shot auto-hide timer.
    pub(crate) fn finish(&mut self, title: &str, detail: &str, warning: bool) {
        self.stop_timer();
        self.title.clear();
        self.title.push_str(title);
        self.detail.clear();
        self.detail.push_str(detail);
        self.progress = 1.0;
        self.warning = warning;
        self.finished = true;
        self.show_no_activate();
        // SAFETY: installs a timer on our own window; WM_TIMER hides the toast.
        let id = unsafe { SetTimer(Some(self.hwnd), TIMER_HIDE, AUTO_HIDE_MS, None) };
        self.timer_active = id != 0;
        if !self.timer_active {
            tracing::warn!("failed to start the restore-progress auto-hide timer");
        }
    }

    /// Hides the toast and cancels any pending auto-hide timer.
    pub(crate) fn hide(&mut self) {
        self.stop_timer();
        // SAFETY: hides our own window without touching focus.
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
    }

    /// Updates the DPI scale, font formats and window placement.
    pub(crate) fn set_dpi(&mut self, dpi: u32) {
        let dpi = dpi.max(96);
        let scale = dpi as f32 / 96.0;
        if (scale - self.scale).abs() < f32::EPSILON {
            return;
        }
        self.scale = scale;
        self.formats = None;
        self.position_window();
        self.invalidate();
    }

    fn stop_timer(&mut self) {
        if self.timer_active {
            // SAFETY: kills the timer installed on our own window.
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_HIDE);
            }
            self.timer_active = false;
        }
    }

    fn show_no_activate(&mut self) {
        self.refresh_theme();
        let (x, y, width, height) = self.placement();
        // SAFETY: positions and shows our own topmost popup without activating it.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                x,
                y,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        self.invalidate();
    }

    fn position_window(&mut self) {
        let (x, y, width, height) = self.placement();
        // SAFETY: repositions our own window without activating or changing Z-order.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                x,
                y,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    fn placement(&self) -> (i32, i32, i32, i32) {
        let width = (WIDTH_DIP * self.scale).round().max(1.0) as i32;
        let height = (HEIGHT_DIP * self.scale).round().max(1.0) as i32;
        let margin = (MARGIN_DIP * self.scale).round().max(0.0) as i32;
        let (x, y) = place_toast(primary_work_area(), width, height, margin);
        (x, y, width, height)
    }

    fn refresh_theme(&mut self) {
        let dark = system_uses_dark_theme();
        let accent = accent_color();
        if dark != self.dark || accent != self.accent {
            self.dark = dark;
            self.accent = accent;
            apply_dwm_attributes(self.hwnd, dark);
        }
    }

    pub(super) fn invalidate(&self) {
        // SAFETY: asks the system to repaint our own window.
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    /// Destroys the window and releases Direct2D resources.
    pub(crate) fn destroy(mut self) {
        self.stop_timer();
        self.target = None;
        self.brushes = None;
        self.formats = None;
        // SAFETY: `self.hwnd` is the window created in `create` and not destroyed yet.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
