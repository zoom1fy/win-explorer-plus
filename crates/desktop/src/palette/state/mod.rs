//! Palette window state and selection transitions.

mod editing;

use self::editing::EditState;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::{ID2D1Factory, ID2D1HwndRenderTarget};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, HWND_TOPMOST, KillTimer, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SetTimer, SetWindowPos, ShowWindow,
};

use crate::tab_index::{PaletteData, PaletteItem, TabEntry, filter_items};

use super::layout::{Metrics, WIDTH};
use super::render::{Formats, PaletteBrushes, create_formats};
use super::{
    CARET_BLINK_MS, TIMER_CARET, accent_color, apply_dwm_attributes, cursor_monitor_work_area,
    force_foreground, system_uses_dark_theme,
};

/// Command palette window, D2D resources and UI state.
pub(crate) struct Palette {
    pub(super) hwnd: HWND,
    pub(super) factory: ID2D1Factory,
    pub(super) target: Option<ID2D1HwndRenderTarget>,
    pub(super) target_size: (u32, u32),
    pub(super) brushes: Option<PaletteBrushes>,
    pub(super) write_factory: IDWriteFactory,
    pub(super) formats: Option<Formats>,
    pub(super) data: PaletteData,
    pub(super) items: Vec<PaletteItem>,
    pub(super) query: String,
    pub(super) edit: Option<EditState>,
    pub(super) open: bool,
    pub(super) active: bool,
    pub(super) activating: bool,
    pub(super) selected: usize,
    pub(super) scroll: usize,
    pub(super) caret_visible: bool,
    pub(super) caret_timer: bool,
    pub(super) width: i32,
    pub(super) height: i32,
    pub(super) scale: f32,
    pub(super) dark: bool,
    pub(super) accent: (f32, f32, f32),
    pub(super) metrics: Metrics,
}

impl Palette {
    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Records that the window became active (WM_ACTIVATE with WA_ACTIVE).
    pub fn set_active(&mut self) {
        self.active = true;
    }

    /// Records deactivation; returns `true` when the window had been active,
    /// i.e. focus moved away from an open palette and it should hide.
    pub fn deactivate(&mut self) -> bool {
        let was_active = self.active;
        self.active = false;
        was_active
    }

    /// True while `open` is bringing the window to the foreground; transient
    /// `WM_ACTIVATE` deactivations during that window are ignored.
    pub fn is_activating(&self) -> bool {
        self.activating
    }

    pub fn selected_item(&self) -> Option<&PaletteItem> {
        self.items.get(self.selected)
    }

    pub fn page_size(&self) -> usize {
        self.metrics.rows_visible
    }

    /// Shows the palette with `data` and an empty query.
    pub fn open(&mut self, data: PaletteData) {
        self.data = data;
        self.edit = None;
        self.query.clear();
        self.selected = 0;
        self.scroll = 0;
        self.items = filter_items(&self.data, &self.query);
        self.dark = system_uses_dark_theme();
        self.accent = accent_color();
        self.brushes = None;

        let (work, dpi) = cursor_monitor_work_area();
        self.scale = dpi as f32 / 96.0;
        match create_formats(&self.write_factory, self.scale) {
            Ok(formats) => self.formats = Some(formats),
            Err(error) => tracing::warn!(%error, "palette: cannot create text formats"),
        }

        let width = (WIDTH * self.scale).round() as i32;
        self.width = width;
        self.metrics = Metrics::compute(self.scale, width, self.items.len());
        self.height = self.metrics.height;

        let work_width = work.right - work.left;
        let work_height = work.bottom - work.top;
        let x = work.left + ((work_width - width) / 2).max(0);
        let max_y = (work.bottom - self.height).max(work.top);
        let preferred_y = work.top + ((work_height - self.height).max(0) as f64 * 0.20) as i32;
        let y = preferred_y.clamp(work.top, max_y);

        self.open = true;
        self.active = false;
        self.caret_visible = true;
        apply_dwm_attributes(self.hwnd, self.dark);

        // SAFETY: all handles are valid; the window is repositioned, shown and activated.
        self.activating = true;
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                width,
                self.height,
                SWP_SHOWWINDOW,
            );
            force_foreground(self.hwnd);
            if self.caret_timer {
                let _ = KillTimer(Some(self.hwnd), TIMER_CARET);
            }
            self.caret_timer = SetTimer(Some(self.hwnd), TIMER_CARET, CARET_BLINK_MS, None) != 0;
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        self.activating = false;
    }

    /// Hides the palette without destroying it and releases the resources
    /// that depend on the visible window: the Direct2D render target, brushes,
    /// DirectWrite formats and cached palette data. They are recreated on the
    /// next `open`/paint, so a closed palette does not retain a full-size
    /// software surface in memory.
    pub fn hide(&mut self) {
        if !self.open {
            return;
        }
        self.open = false;
        self.active = false;
        self.edit = None;
        // SAFETY: hides our topmost window and stops the caret timer.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            if self.caret_timer {
                let _ = KillTimer(Some(self.hwnd), TIMER_CARET);
                self.caret_timer = false;
            }
        }
        self.target = None;
        self.target_size = (0, 0);
        self.brushes = None;
        self.formats = None;
        self.data = PaletteData::default();
        self.items = Vec::new();
        self.query = String::new();
        self.selected = 0;
        self.scroll = 0;
    }

    /// Destroys the window (called on application shutdown).
    pub fn destroy(mut self) {
        self.hide();
        // SAFETY: `self.hwnd` is the window created in `create` and not destroyed yet.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    /// Replaces only live tabs, keeping commands (session/preset menu) as-is.
    /// Periodic refreshes use this so they do not re-read disk files.
    pub fn set_tabs(&mut self, tabs: Vec<TabEntry>) {
        if self.data.tabs == tabs {
            return;
        }
        self.data.tabs = tabs;
        self.refresh_filter();
    }

    fn refresh_filter(&mut self) {
        if self.edit.is_some() {
            return;
        }
        let selected = self.selected;
        self.items = filter_items(&self.data, &self.query);
        self.selected = selected.min(self.items.len().saturating_sub(1));
        self.clamp_scroll();
        self.sync_size();
        self.invalidate();
    }

    fn refilter(&mut self) {
        self.items = filter_items(&self.data, &self.query);
        self.selected = 0;
        self.scroll = 0;
        self.sync_size();
        self.invalidate();
    }

    fn sync_size(&mut self) {
        let metrics = Metrics::compute(self.scale, self.width, self.items.len());
        self.metrics = metrics;
        if self.height != metrics.height {
            self.height = metrics.height;
            if self.open {
                // SAFETY: resizes our window in place without activating it.
                let _ = unsafe {
                    SetWindowPos(
                        self.hwnd,
                        None,
                        0,
                        0,
                        self.width,
                        self.height,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                };
            }
        }
    }

    pub fn move_selection(&mut self, delta: isize) -> bool {
        if self.items.is_empty() {
            return false;
        }
        let max = self.items.len() as isize - 1;
        let next = (self.selected as isize + delta).clamp(0, max) as usize;
        let changed = next != self.selected;
        self.selected = next;
        self.ensure_visible();
        if changed {
            self.invalidate();
        }
        changed
    }

    pub fn select_first(&mut self) {
        if self.selected != 0 && !self.items.is_empty() {
            self.selected = 0;
            self.scroll = 0;
            self.invalidate();
        }
    }

    pub fn select_last(&mut self) {
        if !self.items.is_empty() && self.selected + 1 != self.items.len() {
            self.selected = self.items.len() - 1;
            self.ensure_visible();
            self.invalidate();
        }
    }

    pub fn select_row(&mut self, row: usize) {
        if row < self.items.len() {
            self.selected = row;
            self.ensure_visible();
            self.invalidate();
        }
    }

    pub fn toggle_caret(&mut self) {
        if !self.open {
            return;
        }
        self.caret_visible = !self.caret_visible;
        self.invalidate();
    }

    fn ensure_visible(&mut self) {
        let visible = self.metrics.rows_visible.max(1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + visible {
            self.scroll = self.selected + 1 - visible;
        }
        self.clamp_scroll();
    }

    fn clamp_scroll(&mut self) {
        let visible = self.metrics.rows_visible.max(1);
        let max_scroll = self.items.len().saturating_sub(visible);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
    }

    pub(super) fn invalidate(&self) {
        // SAFETY: asks the system to repaint our window.
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }
}
