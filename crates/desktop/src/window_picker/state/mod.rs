//! Picker window state and pointer/keyboard transitions.

mod model;

pub(super) use self::model::WindowPickerModel;

use std::mem::size_of;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::{ID2D1Factory, ID2D1HwndRenderTarget};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_NEXT,
    VK_PRIOR, VK_RETURN, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, HTCAPTION, HTCLIENT};
use wxp_core::WindowHandle;

use super::finish_picker;
use super::hit_test::{PickerFocus, PickerHit};
use super::layout::{CLOSE_RECT, PickerLayout};
use super::render::{Brushes, Formats, create_formats};

/// Pure picker state: candidates, selection, scroll offset and focus.
pub(super) struct PickerState {
    pub(super) hwnd: HWND,
    pub(super) factory: ID2D1Factory,
    pub(super) write_factory: IDWriteFactory,
    pub(super) target: Option<ID2D1HwndRenderTarget>,
    pub(super) target_size: (u32, u32),
    pub(super) formats: Option<Formats>,
    pub(super) brushes: Option<Brushes>,
    pub(super) model: WindowPickerModel,
    pub(super) layout: PickerLayout,
    pub(super) dark: bool,
    pub(super) accent: (f32, f32, f32),
    pub(super) scale: f32,
    pub(super) hover: Option<PickerHit>,
    pub(super) tracking_mouse: bool,
    pub(super) result: Option<WindowHandle>,
    pub(super) done: bool,
}

impl PickerState {
    pub(super) fn invalidate(&self) {
        // SAFETY: asks the system to repaint our own window.
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    fn hit_at(&self, x: i32, y: i32) -> Option<PickerHit> {
        self.layout
            .hit_test(self.model.len(), self.model.scroll(), x, y, self.scale)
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
            // SAFETY: registers a one-shot WM_MOUSELEAVE for our picker window.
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
            Some(PickerHit::Row(index)) => {
                self.model.select(index);
                self.invalidate();
            }
            Some(PickerHit::Cancel) | Some(PickerHit::Close) => {
                finish_picker(self, hwnd, None);
            }
            Some(PickerHit::Save) => {
                let handle = self.model.selected_handle();
                finish_picker(self, hwnd, handle);
            }
            None => {}
        }
    }

    pub(super) fn double_click(&mut self, x: i32, y: i32, hwnd: HWND) {
        if let Some(PickerHit::Row(index)) = self.hit_at(x, y) {
            self.model.select(index);
            let handle = self.model.selected_handle();
            finish_picker(self, hwnd, handle);
        }
    }

    pub(super) fn wheel(&mut self, delta: i32) {
        let before = self.model.scroll();
        self.model.wheel(delta);
        if self.model.scroll() != before {
            self.hover = None;
            self.invalidate();
        }
    }

    fn move_selection(&mut self, delta: isize) {
        self.model.focus = PickerFocus::List;
        self.model.move_by(delta);
        self.invalidate();
    }

    fn page_selection(&mut self, direction: isize) {
        self.model.focus = PickerFocus::List;
        self.model.page(direction);
        self.invalidate();
    }

    pub(super) fn key(&mut self, vk: u32, shift: bool, hwnd: HWND) {
        if vk == u32::from(VK_ESCAPE.0) {
            finish_picker(self, hwnd, None);
        } else if vk == u32::from(VK_RETURN.0) || vk == u32::from(VK_SPACE.0) {
            if self.model.focus() == PickerFocus::Cancel {
                finish_picker(self, hwnd, None);
            } else {
                let handle = self.model.selected_handle();
                finish_picker(self, hwnd, handle);
            }
        } else if vk == u32::from(VK_TAB.0) {
            self.model.cycle_focus(shift);
            self.invalidate();
        } else if vk == u32::from(VK_UP.0) {
            self.move_selection(-1);
        } else if vk == u32::from(VK_DOWN.0) {
            self.move_selection(1);
        } else if vk == u32::from(VK_HOME.0) {
            self.model.focus = PickerFocus::List;
            self.model.first();
            self.invalidate();
        } else if vk == u32::from(VK_END.0) {
            self.model.focus = PickerFocus::List;
            self.model.last();
            self.invalidate();
        } else if vk == u32::from(VK_PRIOR.0) {
            self.page_selection(-1);
        } else if vk == u32::from(VK_NEXT.0) {
            self.page_selection(1);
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
