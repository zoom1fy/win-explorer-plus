//! Overlay window state, events, hover registry and menu state.

mod events;
mod layout;
mod model;
mod window;

use std::time::Instant;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, IsWindow, SW_HIDE, ShowWindow};
use wxp_core::PixelRect;

use crate::palette::system_uses_dark_theme;
use crate::tab_index::TabEntry;
use crate::win;

use super::host::restore_target_transitions;
use super::layout::{FloatRect, StripInsets};
use super::render::{FolderBitmaps, OverlayBrushes, OverlayFormats};
use super::window::GEOMETRY_FALLBACK;

pub(super) use self::events::{EventSender, OverlayEvent};
pub(crate) use self::events::{OverlayHoverInfo, OverlayHoverRegistry, publish_overlay_hover};
pub(super) use self::model::{
    ActiveMenu, ContextMenuTarget, DesiredOverlay, MenuContext, TabLayout,
};

pub(super) struct OverlayWindow {
    pub(super) hwnd: HWND,
    pub(super) target: HWND,
    pub(super) target_raw: isize,
    pub(super) tabs: Vec<TabEntry>,
    pub(super) tab_view: Option<PixelRect>,
    pub(super) insets: Option<StripInsets>,
    pub(super) titlebar_rgb: Option<(u8, u8, u8)>,
    pub(super) layout: Vec<TabLayout>,
    pub(super) add_rect: Option<FloatRect>,
    pub(super) add_target: Option<FloatRect>,
    pub(super) scroll_left: Option<FloatRect>,
    pub(super) scroll_right: Option<FloatRect>,
    pub(super) overflow: bool,
    pub(super) scroll_pos: f32,
    pub(super) max_scroll: f32,
    pub(super) tabs_clip_right: f32,
    pub(super) force_geometry: bool,
    pub(super) geometry_pending: bool,
    pub(super) last_geometry: Instant,
    pub(super) last_tick: Instant,
    pub(super) target_rect: RECT,
    pub(super) last_motion: Instant,
    pub(super) suspended: bool,
    pub(super) placed: Option<PixelRect>,
    pub(super) scale: f32,
    pub(super) dark: bool,
    pub(super) hover_tab: Option<u32>,
    pub(super) hover_close: Option<u32>,
    pub(super) hover_plus: bool,
    pub(super) hover_scroll: Option<i32>,
    pub(super) plus_hover: f32,
    pub(super) scroll_left_hover: f32,
    pub(super) scroll_right_hover: f32,
    pub(super) last_pointer: Option<(i32, i32)>,
    pub(super) tracking_mouse: bool,
    pub(super) transitions_forced: bool,
    pub(super) pending_add: bool,
    pub(super) formats: Option<OverlayFormats>,
    pub(super) folder_bitmaps: Option<FolderBitmaps>,
    pub(super) brushes: Option<OverlayBrushes>,
    pub(super) render_target: Option<ID2D1HwndRenderTarget>,
    pub(super) target_size: (u32, u32),
}

impl Drop for OverlayWindow {
    fn drop(&mut self) {
        // SAFETY: `hwnd` belongs to this thread; an owned window may already
        // have been destroyed by Windows when its Explorer owner closed.
        unsafe {
            if self.transitions_forced && IsWindow(Some(self.target)).as_bool() {
                restore_target_transitions(self.target);
                self.transitions_forced = false;
            }
            if IsWindow(Some(self.hwnd)).as_bool() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

impl OverlayWindow {
    pub(super) fn new(hwnd: HWND, target: HWND) -> Self {
        let now = Instant::now();
        let initial = now.checked_sub(GEOMETRY_FALLBACK).unwrap_or(now);
        Self {
            hwnd,
            target,
            target_raw: win::raw(target),
            tabs: Vec::new(),
            tab_view: None,
            insets: None,
            titlebar_rgb: None,
            layout: Vec::new(),
            add_rect: None,
            add_target: None,
            scroll_left: None,
            scroll_right: None,
            overflow: false,
            scroll_pos: 0.0,
            max_scroll: 0.0,
            tabs_clip_right: 0.0,
            force_geometry: true,
            geometry_pending: false,
            last_geometry: initial,
            last_tick: now,
            target_rect: RECT::default(),
            last_motion: initial,
            suspended: false,
            placed: None,
            scale: 1.0,
            dark: system_uses_dark_theme(),
            hover_tab: None,
            hover_close: None,
            hover_plus: false,
            hover_scroll: None,
            plus_hover: 0.0,
            scroll_left_hover: 0.0,
            scroll_right_hover: 0.0,
            last_pointer: None,
            tracking_mouse: false,
            transitions_forced: false,
            pending_add: false,
            formats: None,
            folder_bitmaps: None,
            brushes: None,
            render_target: None,
            target_size: (0, 0),
        }
    }

    pub(super) fn invalidate(&self) {
        // SAFETY: repaints our own live overlay window.
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    pub(super) fn hide(&mut self) {
        // SAFETY: hides our own overlay window.
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        self.placed = None;
    }
}
