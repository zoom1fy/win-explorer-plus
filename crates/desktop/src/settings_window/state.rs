//! Settings window state and pointer/keyboard interaction.

use std::mem::size_of;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE,
    VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, GetWindowRect, HTCAPTION, HTCLIENT};
use wxp_core::{
    AUTOSAVE_INTERVAL_OPTIONS_MS, Hotkey, MAX_SNAPSHOT_LIMIT, MIN_SNAPSHOT_LIMIT,
    normalize_autosave_interval_ms,
};

use crate::hotkey::HeldModifiers;

use super::hit_test::{Focus, Hit, hit_test};
use super::layout::{CLOSE_RECT, INFO_RECT};
use super::render::{Brushes, Formats, create_formats};
use super::{SettingsAction, SettingsKeyAction};

/// Validation feedback while the hotkey capture field is active.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HotkeyCaptureError {
    UnsupportedKey,
    MissingModifier,
}

impl HotkeyCaptureError {
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::UnsupportedKey => "Unsupported key — try another",
            Self::MissingModifier => "Add Ctrl, Alt, Shift or Win",
        }
    }
}

/// Custom borderless settings dialog and its Direct2D resources.
pub struct SettingsWindow {
    pub hwnd: HWND,
    pub(super) factory: ID2D1Factory,
    pub(super) write_factory: IDWriteFactory,
    pub(super) target: Option<ID2D1HwndRenderTarget>,
    pub(super) logo: Option<(u32, ID2D1Bitmap)>,
    pub(super) target_size: (u32, u32),
    pub(super) formats: Option<Formats>,
    pub(super) brushes: Option<Brushes>,
    pub(super) autostart_enabled: bool,
    pub(super) start_minimized_enabled: bool,
    pub(super) prompt_restore_enabled: bool,
    pub(super) autosave_enabled: bool,
    pub(super) autosave_interval_ms: u64,
    pub(super) history_limit: usize,
    pub(super) hotkey: Hotkey,
    pub(super) capturing_hotkey: bool,
    pub(super) hotkey_error: Option<HotkeyCaptureError>,
    pub(super) focus: Focus,
    pub(super) hover: Option<Hit>,
    pub(super) dark: bool,
    pub(super) accent: (f32, f32, f32),
    pub(super) scale: f32,
    pub(super) tracking_mouse: bool,
    pub(super) data_path: String,
    pub(super) show_about: bool,
    pub(super) available_update: Option<String>,
}

impl SettingsWindow {
    /// Updates the "update available" hint shown next to the version in About.
    pub(crate) fn set_available_update(&mut self, version: Option<String>) {
        if self.available_update != version {
            self.available_update = version;
            self.invalidate();
        }
    }

    pub fn autostart_checked(&self) -> bool {
        self.autostart_enabled
    }

    pub fn autosave_checked(&self) -> bool {
        self.autosave_enabled
    }

    pub(crate) fn start_minimized_checked(&self) -> bool {
        self.start_minimized_enabled
    }

    pub(crate) fn prompt_restore_checked(&self) -> bool {
        self.prompt_restore_enabled
    }

    pub(crate) fn autosave_interval_ms(&self) -> u64 {
        self.autosave_interval_ms
    }

    pub(crate) fn history_limit(&self) -> usize {
        self.history_limit
    }

    pub(crate) fn hotkey(&self) -> Hotkey {
        self.hotkey.clone()
    }

    pub(crate) fn is_capturing_hotkey(&self) -> bool {
        self.capturing_hotkey
    }

    pub(crate) fn focus_lost(&mut self) {
        if self.capturing_hotkey {
            self.cancel_hotkey_capture();
        }
    }

    fn start_hotkey_capture(&mut self) {
        self.capturing_hotkey = true;
        self.hotkey_error = None;
        self.focus = Focus::Hotkey;
        self.invalidate();
    }

    fn cancel_hotkey_capture(&mut self) {
        self.capturing_hotkey = false;
        self.hotkey_error = None;
        self.invalidate();
    }

    fn capture_hotkey_key(&mut self, vk: u32, modifiers: HeldModifiers) {
        if vk == u32::from(VK_ESCAPE.0) {
            self.cancel_hotkey_capture();
            return;
        }
        if crate::hotkey::is_modifier_vk(vk) {
            return;
        }
        let Some(key) = crate::hotkey::key_from_vk(vk) else {
            self.hotkey_error = Some(HotkeyCaptureError::UnsupportedKey);
            self.invalidate();
            return;
        };
        let Some(hotkey) = Hotkey::new(
            modifiers.ctrl,
            modifiers.alt,
            modifiers.shift,
            modifiers.win,
            key,
        ) else {
            self.hotkey_error = Some(HotkeyCaptureError::MissingModifier);
            self.invalidate();
            return;
        };
        self.hotkey = hotkey;
        self.capturing_hotkey = false;
        self.hotkey_error = None;
        self.invalidate();
    }

    /// Destroys the window and releases Direct2D resources.
    pub fn destroy(mut self) {
        self.target = None;
        self.brushes = None;
        // SAFETY: `self.hwnd` is the window created in `create` and not destroyed yet.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    pub(super) fn invalidate(&self) {
        // SAFETY: asks the system to repaint our own window.
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    fn hit_at(&self, x: i32, y: i32) -> Option<Hit> {
        hit_test(x, y, self.scale, self.show_about)
    }

    pub(crate) fn mouse_move(&mut self, x: i32, y: i32) {
        let hover = self.hit_at(x, y);
        if hover != self.hover {
            self.hover = hover;
            self.invalidate();
        }
        if !self.tracking_mouse {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            // SAFETY: registers a one-shot WM_MOUSELEAVE for our window.
            let _ = unsafe { TrackMouseEvent(&mut track) };
            self.tracking_mouse = true;
        }
    }

    pub(crate) fn mouse_leave(&mut self) {
        self.tracking_mouse = false;
        if self.hover.is_some() {
            self.hover = None;
            self.invalidate();
        }
    }

    pub(crate) fn click(&mut self, x: i32, y: i32) -> SettingsAction {
        let hit = self.hit_at(x, y);
        if self.capturing_hotkey && !matches!(hit, Some(Hit::Hotkey)) {
            self.cancel_hotkey_capture();
        }
        match hit {
            Some(Hit::Info) => {
                self.toggle_about();
                SettingsAction::None
            }
            Some(Hit::Repo) => {
                self.focus = Focus::Repo;
                self.invalidate();
                SettingsAction::OpenRepository
            }
            Some(Hit::Update) => {
                self.focus = Focus::Update;
                self.invalidate();
                SettingsAction::Update
            }
            Some(Hit::Back) => {
                self.set_about(false);
                SettingsAction::None
            }
            Some(Hit::Autostart) => {
                self.autostart_enabled = !self.autostart_enabled;
                self.focus = Focus::Autostart;
                self.invalidate();
                SettingsAction::None
            }
            Some(Hit::StartMinimized) => {
                self.start_minimized_enabled = !self.start_minimized_enabled;
                self.focus = Focus::StartMinimized;
                self.invalidate();
                SettingsAction::None
            }
            Some(Hit::PromptRestore) => {
                self.prompt_restore_enabled = !self.prompt_restore_enabled;
                self.focus = Focus::PromptRestore;
                self.invalidate();
                SettingsAction::None
            }
            Some(Hit::Hotkey) => {
                self.start_hotkey_capture();
                SettingsAction::None
            }
            Some(Hit::Autosave) => {
                self.autosave_enabled = !self.autosave_enabled;
                self.focus = Focus::Autosave;
                self.invalidate();
                SettingsAction::None
            }
            Some(Hit::IntervalDecrease) => {
                self.autosave_interval_ms = adjust_interval(self.autosave_interval_ms, -1);
                self.focus = Focus::AutosaveInterval;
                self.invalidate();
                SettingsAction::None
            }
            Some(Hit::IntervalIncrease) => {
                self.autosave_interval_ms = adjust_interval(self.autosave_interval_ms, 1);
                self.focus = Focus::AutosaveInterval;
                self.invalidate();
                SettingsAction::None
            }
            Some(Hit::HistoryDecrease) => {
                self.history_limit = adjust_history_limit(self.history_limit, -1);
                self.focus = Focus::HistoryLimit;
                self.invalidate();
                SettingsAction::None
            }
            Some(Hit::HistoryIncrease) => {
                self.history_limit = adjust_history_limit(self.history_limit, 1);
                self.focus = Focus::HistoryLimit;
                self.invalidate();
                SettingsAction::None
            }
            Some(Hit::DataOpen) => {
                self.focus = Focus::DataOpen;
                self.invalidate();
                SettingsAction::OpenDataFolder
            }
            Some(Hit::DataCopy) => {
                self.focus = Focus::DataCopy;
                self.invalidate();
                SettingsAction::CopyDataPath
            }
            Some(Hit::Save) => {
                self.focus = Focus::Save;
                self.invalidate();
                SettingsAction::Save
            }
            Some(Hit::Cancel) => SettingsAction::Cancel,
            Some(Hit::Close) => SettingsAction::Cancel,
            None => SettingsAction::None,
        }
    }

    fn toggle_about(&mut self) {
        self.set_about(!self.show_about);
    }

    pub(super) fn set_about(&mut self, about: bool) {
        self.show_about = about;
        self.hover = None;
        self.focus = Focus::Info;
        self.invalidate();
    }

    pub(crate) fn key(&mut self, vk: u32, modifiers: HeldModifiers) -> SettingsKeyAction {
        if self.capturing_hotkey {
            self.capture_hotkey_key(vk, modifiers);
            return SettingsKeyAction::None;
        }
        let backwards = modifiers.shift;
        if vk == u32::from(VK_ESCAPE.0) {
            if self.show_about {
                self.set_about(false);
                return SettingsKeyAction::None;
            }
            return SettingsKeyAction::Cancel;
        }
        if vk == u32::from(VK_RETURN.0) {
            if self.show_about {
                return match self.focus {
                    Focus::Update => SettingsKeyAction::Update,
                    Focus::Repo => SettingsKeyAction::OpenRepository,
                    _ => {
                        self.set_about(false);
                        SettingsKeyAction::None
                    }
                };
            }
            if self.focus == Focus::Hotkey {
                self.start_hotkey_capture();
                return SettingsKeyAction::None;
            }
            return SettingsKeyAction::Save;
        }
        if vk == u32::from(VK_TAB.0) {
            self.focus = self.focus.next(backwards, self.show_about);
            self.invalidate();
            return SettingsKeyAction::None;
        }
        if vk == u32::from(VK_LEFT.0) || vk == u32::from(VK_RIGHT.0) {
            let direction = if vk == u32::from(VK_LEFT.0) { -1 } else { 1 };
            match self.focus {
                Focus::AutosaveInterval => {
                    self.autosave_interval_ms =
                        adjust_interval(self.autosave_interval_ms, direction);
                    self.invalidate();
                }
                Focus::HistoryLimit => {
                    self.history_limit = adjust_history_limit(self.history_limit, direction);
                    self.invalidate();
                }
                _ => {}
            }
            return SettingsKeyAction::None;
        }
        if vk == u32::from(VK_SPACE.0) {
            match self.focus {
                Focus::Info => self.toggle_about(),
                Focus::Update => return SettingsKeyAction::Update,
                Focus::Repo => return SettingsKeyAction::OpenRepository,
                Focus::Back => self.set_about(false),
                Focus::Autostart => {
                    self.autostart_enabled = !self.autostart_enabled;
                    self.invalidate();
                }
                Focus::StartMinimized => {
                    self.start_minimized_enabled = !self.start_minimized_enabled;
                    self.invalidate();
                }
                Focus::PromptRestore => {
                    self.prompt_restore_enabled = !self.prompt_restore_enabled;
                    self.invalidate();
                }
                Focus::Hotkey => self.start_hotkey_capture(),
                Focus::Autosave => {
                    self.autosave_enabled = !self.autosave_enabled;
                    self.invalidate();
                }
                Focus::AutosaveInterval | Focus::HistoryLimit => {}
                Focus::DataOpen => return SettingsKeyAction::OpenDataFolder,
                Focus::DataCopy => return SettingsKeyAction::CopyDataPath,
                Focus::Save => return SettingsKeyAction::Save,
                Focus::Cancel => return SettingsKeyAction::Cancel,
            }
        }
        SettingsKeyAction::None
    }

    pub(crate) fn set_dpi(&mut self, dpi: u32) {
        let scale = dpi.max(96) as f32 / 96.0;
        if (scale - self.scale).abs() > 0.001 {
            self.scale = scale;
            self.formats = create_formats(&self.write_factory, scale).ok();
            self.hover = None;
            self.invalidate();
        }
    }

    pub(crate) fn nc_hit_test(&self, screen_x: i32, screen_y: i32) -> isize {
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        if unsafe { GetWindowRect(self.hwnd, &mut rect) }.is_err() {
            return HTCLIENT as isize;
        }
        let local_x = (screen_x - rect.left) as f32 / self.scale;
        let local_y = (screen_y - rect.top) as f32 / self.scale;
        // Header is draggable except the header buttons.
        if local_y < 64.0
            && !CLOSE_RECT.contains(local_x, local_y)
            && !INFO_RECT.contains(local_x, local_y)
        {
            return HTCAPTION as isize;
        }
        HTCLIENT as isize
    }
}

fn adjust_interval(current_ms: u64, direction: i64) -> u64 {
    let current = normalize_autosave_interval_ms(current_ms);
    let index = AUTOSAVE_INTERVAL_OPTIONS_MS
        .iter()
        .position(|option| *option == current)
        .unwrap_or(0) as i64;
    let next = (index + direction).clamp(0, AUTOSAVE_INTERVAL_OPTIONS_MS.len() as i64 - 1);
    AUTOSAVE_INTERVAL_OPTIONS_MS[next as usize]
}

fn adjust_history_limit(current: usize, delta: i64) -> usize {
    let next = (current as i64 + delta).clamp(MIN_SNAPSHOT_LIMIT as i64, MAX_SNAPSHOT_LIMIT as i64);
    next as usize
}

pub(super) fn format_interval(ms: u64) -> String {
    if ms >= 120_000 && ms % 60_000 == 0 {
        return format!("{} min", ms / 60_000);
    }
    if ms % 1000 == 0 {
        return format!("{} s", ms / 1000);
    }
    let seconds = ms as f64 / 1000.0;
    let text = format!("{seconds:.2}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    format!("{trimmed} s")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steppers_clamp_values_and_format_the_interval() {
        assert_eq!(adjust_interval(30_000, 1), 60_000);
        assert_eq!(adjust_interval(30_000, -1), 10_000);
        assert_eq!(adjust_interval(16_000, 1), 30_000);
        assert_eq!(adjust_interval(10_000, -1), 10_000);
        assert_eq!(adjust_interval(300_000, 1), 300_000);
        assert_eq!(adjust_history_limit(5, -1), 4);
        assert_eq!(
            adjust_history_limit(MIN_SNAPSHOT_LIMIT, -1),
            MIN_SNAPSHOT_LIMIT
        );
        assert_eq!(
            adjust_history_limit(MAX_SNAPSHOT_LIMIT, 1),
            MAX_SNAPSHOT_LIMIT
        );
        assert_eq!(format_interval(10_000), "10 s");
        assert_eq!(format_interval(30_000), "30 s");
        assert_eq!(format_interval(60_000), "60 s");
        assert_eq!(format_interval(300_000), "5 min");
    }
}
