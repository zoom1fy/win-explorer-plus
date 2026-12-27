//! Overlay context menu surface and interaction state.

use std::ffi::c_void;

use windows::Win32::Foundation::{HINSTANCE, HWND};
use windows::Win32::Graphics::Direct2D::{ID2D1HwndRenderTarget, ID2D1SolidColorBrush};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, HWND_TOPMOST, IsWindow, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos,
};
use wxp_core::PixelRect;

use crate::overlay_menu::{
    MenuEntry, MenuEntryKind, MenuLayout, SUBMENU_MIN_WIDTH_DIP, place_submenu_menu,
};
use crate::palette::force_foreground;

use super::render::MenuFormats;
use super::{MenuAppearance, MenuClickResult, apply_menu_dwm_attributes};

pub(super) struct MenuSurfaceInit {
    pub(super) entries: Vec<MenuEntry>,
    pub(super) layout: MenuLayout,
    pub(super) rect: PixelRect,
    pub(super) scale: f32,
}

pub(super) struct MenuSurface {
    pub(super) hwnd: HWND,
    pub(super) rect: PixelRect,
    pub(super) entries: Vec<MenuEntry>,
    pub(super) layout: MenuLayout,
    pub(super) hover: Option<usize>,
    pub(super) scale: f32,
    pub(super) target_size: (u32, u32),
    pub(super) formats: Option<MenuFormats>,
    pub(super) brush: Option<ID2D1SolidColorBrush>,
    pub(super) render_target: Option<ID2D1HwndRenderTarget>,
}

impl MenuSurface {
    fn show(&self, activate: bool) {
        let flags = if activate {
            SWP_SHOWWINDOW
        } else {
            SWP_NOACTIVATE | SWP_SHOWWINDOW
        };
        // SAFETY: repositions and shows our own topmost popup window.
        let _ = unsafe {
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                self.rect.x,
                self.rect.y,
                self.rect.w,
                self.rect.h,
                flags,
            )
        };
        if activate {
            force_foreground(self.hwnd);
        }
        self.invalidate();
    }

    pub(super) fn invalidate(&self) {
        // SAFETY: repaints our own live menu window.
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    fn item_at(&self, x: i32, y: i32) -> Option<usize> {
        self.layout.item_at(x, y)
    }

    fn row_rect_screen(&self, index: usize) -> Option<PixelRect> {
        let local = self.layout.row_rect(index)?;
        Some(PixelRect {
            x: self.rect.x.saturating_add(local.x),
            y: self.rect.y.saturating_add(local.y),
            w: local.w,
            h: local.h,
        })
    }
}

impl Drop for MenuSurface {
    fn drop(&mut self) {
        // SAFETY: the menu window belongs to the overlay thread; guard against
        // an already-destroyed handle.
        unsafe {
            if IsWindow(Some(self.hwnd)).as_bool() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

pub(crate) struct OverlayMenu {
    pub(super) main: MenuSurface,
    pub(super) submenu: Option<MenuSurface>,
    pub(super) submenu_anchor: Option<usize>,
    pub(super) submenu_entries: Vec<MenuEntry>,
    pub(super) app_ptr: *const c_void,
    pub(super) hinstance: HINSTANCE,
    pub(super) appearance: MenuAppearance,
    pub(super) activated: bool,
    pub(super) keyboard_submenu: bool,
}

impl OverlayMenu {
    /// Shows and activates the main menu. Called after the menu is stored in
    /// `OverlayApp` so synchronous activation/paint messages can find it.
    pub(crate) fn show(&mut self) {
        self.main.show(true);
    }
    pub(crate) fn pointer_moved(&mut self, hwnd: HWND, x: i32, y: i32) {
        if hwnd == self.main.hwnd {
            let row = self.main.item_at(x, y);
            if row != self.main.hover {
                self.main.hover = row;
                self.main.invalidate();
            }
            self.keyboard_submenu = false;
            match row {
                Some(index)
                    if self
                        .main
                        .entries
                        .get(index)
                        .is_some_and(|entry| matches!(entry.kind, MenuEntryKind::Submenu)) =>
                {
                    if self.submenu_anchor != Some(index) || self.submenu.is_none() {
                        self.open_submenu(index);
                    }
                }
                Some(_) if self.submenu.is_some() => {
                    self.submenu = None;
                    self.submenu_anchor = None;
                }
                Some(_) | None => {}
            }
            return;
        }
        let mut in_submenu = false;
        if let Some(submenu) = self.submenu.as_mut() {
            if submenu.hwnd == hwnd {
                in_submenu = true;
                let row = submenu.item_at(x, y);
                if row != submenu.hover {
                    submenu.hover = row;
                    submenu.invalidate();
                }
            }
        }
        if in_submenu {
            self.keyboard_submenu = true;
        }
    }

    pub(crate) fn click(&mut self, hwnd: HWND, x: i32, y: i32) -> MenuClickResult {
        if hwnd == self.main.hwnd {
            let Some(row) = self.main.item_at(x, y) else {
                return MenuClickResult::Dismiss;
            };
            let Some(entry) = self.main.entries.get(row) else {
                return MenuClickResult::Dismiss;
            };
            match entry.kind {
                MenuEntryKind::Action(action) => MenuClickResult::Execute(action),
                MenuEntryKind::Submenu => {
                    if self.submenu_anchor != Some(row) || self.submenu.is_none() {
                        self.open_submenu(row);
                    }
                    self.keyboard_submenu = true;
                    MenuClickResult::None
                }
                MenuEntryKind::Separator => MenuClickResult::None,
            }
        } else if let Some(submenu) = self.submenu.as_ref().filter(|submenu| submenu.hwnd == hwnd) {
            match submenu
                .item_at(x, y)
                .and_then(|row| submenu.entries.get(row))
            {
                Some(MenuEntry {
                    kind: MenuEntryKind::Action(action),
                    ..
                }) => MenuClickResult::Execute(*action),
                Some(_) => MenuClickResult::None,
                None => MenuClickResult::Dismiss,
            }
        } else {
            MenuClickResult::Dismiss
        }
    }

    pub(crate) fn key(&mut self, hwnd: HWND, vk: u32) -> MenuClickResult {
        if vk == u32::from(VK_ESCAPE.0) {
            return MenuClickResult::Dismiss;
        }
        if vk == u32::from(VK_UP.0) {
            self.move_selection(-1);
        } else if vk == u32::from(VK_DOWN.0) {
            self.move_selection(1);
        } else if vk == u32::from(VK_RIGHT.0) {
            if hwnd == self.main.hwnd {
                if let Some(row) = self.main.hover {
                    let is_submenu = self
                        .main
                        .entries
                        .get(row)
                        .is_some_and(|entry| matches!(entry.kind, MenuEntryKind::Submenu));
                    if is_submenu {
                        if self.submenu_anchor != Some(row) || self.submenu.is_none() {
                            self.open_submenu(row);
                        }
                        self.keyboard_submenu = true;
                    }
                }
            }
        } else if vk == u32::from(VK_LEFT.0) {
            if self.submenu.is_some() {
                self.submenu = None;
                self.submenu_anchor = None;
            }
            self.keyboard_submenu = false;
        } else if vk == u32::from(VK_RETURN.0) {
            return self.activate_selection();
        }
        MenuClickResult::None
    }

    pub(crate) fn activation_changed(&mut self, hwnd: HWND, active: bool) -> bool {
        if hwnd != self.main.hwnd {
            return false;
        }
        if active {
            self.activated = true;
            false
        } else {
            self.activated
        }
    }

    pub(crate) fn is_submenu(&self, hwnd: HWND) -> bool {
        self.submenu
            .as_ref()
            .is_some_and(|submenu| submenu.hwnd == hwnd)
    }

    pub(crate) fn windows_alive(&self) -> bool {
        // SAFETY: IsWindow accepts any handle and returns false for destroyed ones.
        let main = unsafe { IsWindow(Some(self.main.hwnd)) }.as_bool();
        // SAFETY: same as above.
        main && self
            .submenu
            .as_ref()
            .is_none_or(|submenu| unsafe { IsWindow(Some(submenu.hwnd)) }.as_bool())
    }

    pub(crate) fn set_dark(&mut self, dark: bool) {
        if self.appearance.dark == dark {
            return;
        }
        self.appearance.dark = dark;
        apply_menu_dwm_attributes(self.main.hwnd, dark);
        self.main.invalidate();
        if let Some(submenu) = self.submenu.as_ref() {
            apply_menu_dwm_attributes(submenu.hwnd, dark);
            submenu.invalidate();
        }
    }

    fn open_submenu(&mut self, row_index: usize) {
        let Some(anchor) = self.main.row_rect_screen(row_index) else {
            return;
        };
        self.submenu = None;
        self.submenu_anchor = None;
        let scale = self.appearance.scale.max(0.5);
        let layout = MenuLayout::build(&self.submenu_entries, scale, SUBMENU_MIN_WIDTH_DIP);
        let rect = place_submenu_menu(
            self.main.rect,
            anchor,
            &layout,
            self.appearance.work_area,
            scale,
        );
        let surface = MenuSurface::create(
            self.hinstance,
            self.app_ptr,
            MenuSurfaceInit {
                entries: self.submenu_entries.clone(),
                layout,
                rect,
                scale,
            },
            true,
            self.appearance.dark,
        );
        match surface {
            Ok(surface) => {
                self.submenu = Some(surface);
                self.submenu_anchor = Some(row_index);
                if let Some(submenu) = self.submenu.as_ref() {
                    submenu.show(false);
                }
            }
            Err(error) => {
                tracing::warn!(%error, "tab overlay: cannot create context submenu");
            }
        }
    }

    fn move_selection(&mut self, delta: isize) {
        if self.keyboard_submenu {
            if let Some(submenu) = self.submenu.as_mut() {
                let next = submenu.layout.next_item(submenu.hover, delta);
                if next != submenu.hover {
                    submenu.hover = next;
                    submenu.invalidate();
                }
                return;
            }
            self.keyboard_submenu = false;
        }
        let next = self.main.layout.next_item(self.main.hover, delta);
        if next != self.main.hover {
            self.main.hover = next;
            self.main.invalidate();
        }
        if let Some(row) = next {
            let is_submenu = self
                .main
                .entries
                .get(row)
                .is_some_and(|entry| matches!(entry.kind, MenuEntryKind::Submenu));
            if is_submenu {
                if self.submenu_anchor != Some(row) || self.submenu.is_none() {
                    self.open_submenu(row);
                }
            } else if self.submenu.is_some() {
                self.submenu = None;
                self.submenu_anchor = None;
            }
        }
    }

    fn activate_selection(&mut self) -> MenuClickResult {
        if self.keyboard_submenu {
            if let Some(submenu) = self.submenu.as_ref() {
                if let Some(entry) = submenu.hover.and_then(|row| submenu.entries.get(row)) {
                    if let MenuEntryKind::Action(action) = entry.kind {
                        return MenuClickResult::Execute(action);
                    }
                }
                return MenuClickResult::None;
            }
            self.keyboard_submenu = false;
        }
        if let Some(entry) = self.main.hover.and_then(|row| self.main.entries.get(row)) {
            match entry.kind {
                MenuEntryKind::Action(action) => return MenuClickResult::Execute(action),
                MenuEntryKind::Submenu => {
                    if let Some(row) = self.main.hover {
                        if self.submenu_anchor != Some(row) || self.submenu.is_none() {
                            self.open_submenu(row);
                        }
                        self.keyboard_submenu = true;
                    }
                }
                MenuEntryKind::Separator => {}
            }
        }
        MenuClickResult::None
    }
}
