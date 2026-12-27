//! Dialog state and pointer/keyboard transitions.

use std::mem::size_of;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::{ID2D1Factory, ID2D1HwndRenderTarget};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_RETURN, VK_SPACE, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, HTCAPTION, HTCLIENT};

use super::DialogKind;
use super::hit_test::{Focus, Hit, hit_test};
use super::layout::{CLOSE_RECT, DialogLayout};
use super::render::{Brushes, Formats, create_formats};
use super::window::finish_dialog;

pub(super) struct DialogState {
    pub(super) hwnd: HWND,
    pub(super) factory: ID2D1Factory,
    pub(super) write_factory: IDWriteFactory,
    pub(super) target: Option<ID2D1HwndRenderTarget>,
    pub(super) target_size: (u32, u32),
    pub(super) formats: Option<Formats>,
    pub(super) brushes: Option<Brushes>,
    pub(super) title: String,
    pub(super) message: String,
    pub(super) confirm_label: String,
    pub(super) cancel_label: Option<String>,
    pub(super) kind: DialogKind,
    pub(super) layout: DialogLayout,
    pub(super) dark: bool,
    pub(super) accent: (f32, f32, f32),
    pub(super) scale: f32,
    pub(super) hover: Option<Hit>,
    pub(super) focus: Focus,
    pub(super) tracking_mouse: bool,
    pub(super) result: bool,
    pub(super) done: bool,
}

impl DialogState {
    pub(super) fn invalidate(&self) {
        // SAFETY: asks the system to repaint our own window.
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    fn hit_at(&self, x: i32, y: i32) -> Option<Hit> {
        hit_test(&self.layout, x, y, self.scale)
    }

    pub(super) fn mouse_move(&mut self, x: i32, y: i32) {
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
            // SAFETY: registers a one-shot WM_MOUSELEAVE for our dialog.
            let _ = unsafe { TrackMouseEvent(&mut track) };
            self.tracking_mouse = true;
        }
    }

    pub(super) fn mouse_leave(&mut self) {
        self.tracking_mouse = false;
        if self.hover.is_some() {
            self.hover = None;
            self.invalidate();
        }
    }

    pub(super) fn click(&mut self, x: i32, y: i32, hwnd: HWND) {
        match self.hit_at(x, y) {
            Some(Hit::Primary) => finish_dialog(self, hwnd, true),
            Some(Hit::Secondary) => finish_dialog(self, hwnd, false),
            Some(Hit::Close) => finish_dialog(self, hwnd, self.cancel_label.is_none()),
            None => {}
        }
    }

    pub(super) fn key(&mut self, vk: u32, hwnd: HWND) {
        if vk == u32::from(VK_ESCAPE.0) {
            let result = self.cancel_label.is_none();
            finish_dialog(self, hwnd, result);
        } else if vk == u32::from(VK_RETURN.0) {
            finish_dialog(self, hwnd, true);
        } else if vk == u32::from(VK_TAB.0) && self.layout.secondary.is_some() {
            self.focus = match self.focus {
                Focus::Primary => Focus::Secondary,
                Focus::Secondary => Focus::Primary,
            };
            self.invalidate();
        } else if vk == u32::from(VK_SPACE.0) {
            let result = self.focus == Focus::Primary;
            finish_dialog(self, hwnd, result);
        }
    }

    pub(super) fn set_dpi(&mut self, dpi: u32) {
        let scale = dpi.max(96) as f32 / 96.0;
        if (scale - self.scale).abs() > 0.001 {
            self.scale = scale;
            self.formats = create_formats(&self.write_factory, scale).ok();
            self.hover = None;
            self.invalidate();
        }
    }

    pub(super) fn nc_hit_test(&self, screen_x: i32, screen_y: i32) -> isize {
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        if unsafe { GetWindowRect(self.hwnd, &mut rect) }.is_err() {
            return HTCLIENT as isize;
        }
        let local_x = (screen_x - rect.left) as f32 / self.scale;
        let local_y = (screen_y - rect.top) as f32 / self.scale;
        if local_y < 64.0 && !CLOSE_RECT.contains(local_x, local_y) {
            return HTCAPTION as isize;
        }
        HTCLIENT as isize
    }
}
