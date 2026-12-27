//! Overlay mouse movement, clicks, wheel scrolling and hover tracking.

use std::mem::size_of;
use std::sync::Arc;
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, HTCAPTION, IsZoomed, PostMessageW, SC_MAXIMIZE, SC_RESTORE, WM_NCLBUTTONDOWN,
    WM_SYSCOMMAND,
};

use crate::win;

use super::super::app::OverlayApp;
use super::super::hit_test::Hit;
use super::super::host::restore_target_focus;
use super::super::layout::{SCROLL_BUTTON_STEP_DIP, WHEEL_STEP_DIP};
use super::super::publish_overlay_hover;

impl OverlayApp {
    pub(in crate::tab_overlay) fn handle_mouse_move(&mut self, hwnd: HWND, x: i32, y: i32) {
        if self.menu.is_some() {
            return;
        }
        let registry = Arc::clone(&self.hover);
        let Some(overlay) = self.overlay_by_hwnd_mut(win::raw(hwnd)) else {
            return;
        };
        overlay.last_pointer = Some((x, y));
        let changed = overlay.update_hover_at(x, y);
        if !overlay.tracking_mouse {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            // SAFETY: registers a one-shot WM_MOUSELEAVE for our overlay window.
            let _ = unsafe { TrackMouseEvent(&mut track) };
            overlay.tracking_mouse = true;
        }
        if changed {
            overlay.invalidate();
        }
        publish_overlay_hover(&registry, win::raw(hwnd), overlay.hover_info());
    }

    pub(in crate::tab_overlay) fn handle_mouse_leave(&mut self, hwnd: HWND) {
        let registry = Arc::clone(&self.hover);
        let Some(overlay) = self.overlay_by_hwnd_mut(win::raw(hwnd)) else {
            return;
        };
        overlay.tracking_mouse = false;
        overlay.last_pointer = None;
        if overlay.hover_tab.is_some()
            || overlay.hover_close.is_some()
            || overlay.hover_plus
            || overlay.hover_scroll.is_some()
        {
            overlay.clear_hover();
            overlay.invalidate();
        }
        publish_overlay_hover(&registry, win::raw(hwnd), None);
    }

    pub(in crate::tab_overlay) fn handle_left_down(&mut self, hwnd: HWND, x: i32, y: i32) {
        if self.menu.is_some() {
            self.close_menu(false);
            return;
        }
        if self.editor.is_some() {
            self.finish_editor(false, false);
        }
        let Some(overlay) = self.overlay_by_hwnd_mut(win::raw(hwnd)) else {
            return;
        };
        let hit = overlay.hit_test(x, y);
        let target_raw = overlay.target_raw;
        let target = overlay.target;
        let overlay_hwnd_raw = win::raw(hwnd);
        let active = match hit {
            Hit::Tab {
                index,
                close: false,
            } => overlay
                .tabs
                .iter()
                .find(|tab| tab.tab_index == index)
                .is_some_and(|tab| tab.active),
            _ => false,
        };
        match hit {
            Hit::Tab { index, close: true } => self.close_tab(target_raw, index),
            Hit::Tab {
                index,
                close: false,
            } => {
                if active {
                    // Clicking the already active tab only focuses Explorer.
                    let _ = win::focus(win::hwnd(target_raw));
                } else {
                    self.select_tab(target_raw, index);
                }
            }
            Hit::Plus => self.open_tab(overlay_hwnd_raw, target_raw),
            Hit::Scroll(direction) => self.scroll_overlay(overlay_hwnd_raw, direction),
            Hit::Empty => {
                // Clicking the empty tab-strip area behaves like the native
                // caption: activate Explorer first so its modal move loop gets
                // live mouse updates even while another window (for example
                // our own palette) currently owns the foreground.
                restore_target_focus(target_raw);
                let mut cursor = POINT::default();
                // SAFETY: valid out pointer.
                if unsafe { GetCursorPos(&mut cursor) }.is_err() {
                    return;
                }
                let lparam = LPARAM(
                    ((((cursor.y as u16 as u32) << 16) | (cursor.x as u16 as u32)) as i32) as isize,
                );
                // SAFETY: forwards a caption drag to the live Explorer window
                // without blocking our overlay thread.
                let _ = unsafe {
                    PostMessageW(
                        Some(target),
                        WM_NCLBUTTONDOWN,
                        WPARAM(HTCAPTION as usize),
                        lparam,
                    )
                };
            }
        }
    }

    fn scroll_overlay(&mut self, overlay_hwnd_raw: isize, direction: i32) {
        let now = Instant::now();
        let registry = Arc::clone(&self.hover);
        if let Some(overlay) = self.overlay_by_hwnd_mut(overlay_hwnd_raw) {
            let scale = overlay.scale;
            overlay.scroll_by(direction as f32 * SCROLL_BUTTON_STEP_DIP * scale, now);
            if let Some((x, y)) = overlay.last_pointer {
                if overlay.update_hover_at_target(x, y) {
                    overlay.invalidate();
                }
            }
            overlay.invalidate();
            publish_overlay_hover(&registry, overlay_hwnd_raw, overlay.hover_info());
        }
    }

    pub(in crate::tab_overlay) fn handle_mouse_wheel(&mut self, hwnd: HWND, delta: i16) {
        if self.menu.is_some() {
            return;
        }
        let now = Instant::now();
        let registry = Arc::clone(&self.hover);
        let Some(overlay) = self.overlay_by_hwnd_mut(win::raw(hwnd)) else {
            return;
        };
        if !overlay.overflow || delta == 0 {
            return;
        }
        let steps = -(delta as f32 / 120.0).clamp(-3.0, 3.0);
        let scale = overlay.scale;
        overlay.scroll_by(steps * WHEEL_STEP_DIP * scale, now);
        if let Some((x, y)) = overlay.last_pointer {
            if overlay.update_hover_at_target(x, y) {
                overlay.invalidate();
            }
        }
        publish_overlay_hover(&registry, win::raw(hwnd), overlay.hover_info());
    }

    pub(in crate::tab_overlay) fn handle_middle_down(&mut self, hwnd: HWND, x: i32, y: i32) {
        if self.menu.is_some() {
            self.close_menu(false);
            return;
        }
        if self.editor.is_some() {
            self.finish_editor(false, false);
        }
        let Some(overlay) = self.overlay_by_hwnd_mut(win::raw(hwnd)) else {
            return;
        };
        let hit = overlay.hit_test(x, y);
        let target_raw = overlay.target_raw;
        if let Hit::Tab { index, .. } = hit {
            self.close_tab(target_raw, index);
        }
    }

    pub(in crate::tab_overlay) fn handle_left_double_click(&mut self, hwnd: HWND, x: i32, y: i32) {
        if self.menu.is_some() {
            self.close_menu(false);
            return;
        }
        let Some((hit, target, target_raw)) = self
            .overlay_by_hwnd(win::raw(hwnd))
            .map(|overlay| (overlay.hit_test(x, y), overlay.target, overlay.target_raw))
        else {
            return;
        };
        match hit {
            Hit::Tab {
                index,
                close: false,
            } => self.start_alias_edit(hwnd, index),
            Hit::Empty => {
                restore_target_focus(target_raw);
                // SAFETY: queries/toggles the live Explorer window asynchronously.
                let zoomed = unsafe { IsZoomed(target).as_bool() };
                let command = if zoomed { SC_RESTORE } else { SC_MAXIMIZE };
                let _ = unsafe {
                    PostMessageW(
                        Some(target),
                        WM_SYSCOMMAND,
                        WPARAM(command as usize),
                        LPARAM(0),
                    )
                };
            }
            Hit::Tab { .. } | Hit::Plus | Hit::Scroll(_) => {}
        }
    }
}
