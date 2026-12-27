//! Overlay context-menu opening, input dispatch and action execution.

use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

use crate::overlay_menu::{
    OverlayMenuAction, color_menu_entries, general_menu_entries, tab_menu_entries,
};
use crate::overlay_menu_view::{
    MenuAppearance, MenuClickResult, MenuOpenSpec, OverlayMenu, cursor_work_area_and_scale,
};
use crate::palette::{accent_color, system_uses_dark_theme};
use crate::win;

use super::super::app::OverlayApp;
use super::super::host::restore_target_focus;
use super::super::publish_overlay_hover;
use super::super::state::{ActiveMenu, ContextMenuTarget, MenuContext};

impl OverlayApp {
    pub(in crate::tab_overlay) fn handle_right_click(&mut self, hwnd: HWND, x: i32, y: i32) {
        let mut cursor = POINT::default();
        // SAFETY: valid out pointer.
        if unsafe { GetCursorPos(&mut cursor) }.is_err() {
            return;
        }
        self.show_context_menu(hwnd, cursor, Some(POINT { x, y }));
    }

    pub(in crate::tab_overlay) fn handle_context_menu(&mut self, hwnd: HWND, screen: POINT) {
        self.show_context_menu(hwnd, screen, None);
    }

    fn show_context_menu(&mut self, hwnd: HWND, screen: POINT, client: Option<POINT>) {
        if self.editor.is_some() {
            self.finish_editor(false, false);
        }
        if self.menu.is_some() {
            self.close_menu(false);
        }
        let overlay_hwnd_raw = win::raw(hwnd);
        let Some((target, target_raw, target_rect, menu_target, entry)) =
            self.overlay_by_hwnd(overlay_hwnd_raw).and_then(|overlay| {
                let placed = overlay.placed?;
                let local = client.unwrap_or(POINT {
                    x: screen.x - placed.x,
                    y: screen.y - placed.y,
                });
                let hit = overlay.hit_test(local.x, local.y);
                let menu_target = ContextMenuTarget::from_hit(hit);
                let entry = match menu_target {
                    ContextMenuTarget::Tab { index } => overlay
                        .tabs
                        .iter()
                        .find(|tab| tab.tab_index == index)
                        .cloned(),
                    ContextMenuTarget::General => None,
                };
                let (menu_target, entry) = match (menu_target, entry) {
                    (ContextMenuTarget::Tab { index }, Some(entry)) => {
                        (ContextMenuTarget::Tab { index }, Some(entry))
                    }
                    _ => (ContextMenuTarget::General, None),
                };
                Some((
                    overlay.target,
                    overlay.target_raw,
                    overlay.target_rect,
                    menu_target,
                    entry,
                ))
            })
        else {
            return;
        };
        if let Some(overlay) = self.overlay_by_hwnd_mut(overlay_hwnd_raw) {
            overlay.clear_hover();
            overlay.tracking_mouse = false;
            overlay.last_pointer = None;
            overlay.invalidate();
        }
        publish_overlay_hover(&self.hover, overlay_hwnd_raw, None);
        let current_color = entry.as_ref().and_then(|tab| tab.color);
        let has_alias = entry.as_ref().is_some_and(|tab| tab.alias.is_some());
        let (entries, submenu_entries) = match menu_target {
            ContextMenuTarget::Tab { .. } => (
                tab_menu_entries(current_color, has_alias),
                color_menu_entries(current_color),
            ),
            ContextMenuTarget::General => (general_menu_entries(), Vec::new()),
        };
        let (work_area, scale) = cursor_work_area_and_scale(screen);
        let appearance = MenuAppearance {
            scale,
            dark: system_uses_dark_theme(),
            accent: accent_color(),
            work_area,
        };
        let spec = MenuOpenSpec {
            app_ptr: self as *mut OverlayApp as *const c_void,
            hinstance: self.hinstance,
            entries,
            submenu_entries,
            cursor: (screen.x, screen.y),
            appearance,
        };
        let menu = match OverlayMenu::open(spec) {
            Ok(menu) => menu,
            Err(error) => {
                tracing::warn!(%error, window = target_raw, "tab overlay: cannot open context menu");
                return;
            }
        };
        self.menu = Some(ActiveMenu {
            menu,
            context: MenuContext {
                overlay_hwnd_raw,
                target,
                target_raw,
                target_rect,
                menu_target,
                entry,
            },
        });
        if let Some(active) = self.menu.as_mut() {
            active.menu.show();
        }
    }

    pub(in crate::tab_overlay) fn menu_mouse_move(&mut self, hwnd: HWND, x: i32, y: i32) {
        if let Some(active) = self.menu.as_mut() {
            active.menu.pointer_moved(hwnd, x, y);
        }
    }

    pub(in crate::tab_overlay) fn menu_left_up(&mut self, hwnd: HWND, x: i32, y: i32) {
        let result = self
            .menu
            .as_mut()
            .map(|active| active.menu.click(hwnd, x, y))
            .unwrap_or(MenuClickResult::None);
        match result {
            MenuClickResult::None => {}
            MenuClickResult::Dismiss => {
                self.close_menu(true);
            }
            MenuClickResult::Execute(action) => self.finish_menu_action(action),
        }
    }

    pub(in crate::tab_overlay) fn menu_key(&mut self, hwnd: HWND, vk: u32) {
        let result = self
            .menu
            .as_mut()
            .map(|active| active.menu.key(hwnd, vk))
            .unwrap_or(MenuClickResult::None);
        match result {
            MenuClickResult::None => {}
            MenuClickResult::Dismiss => {
                self.close_menu(true);
            }
            MenuClickResult::Execute(action) => self.finish_menu_action(action),
        }
    }

    pub(in crate::tab_overlay) fn menu_activate(&mut self, hwnd: HWND, active: bool) {
        let should_close = self
            .menu
            .as_mut()
            .is_some_and(|active_menu| active_menu.menu.activation_changed(hwnd, active));
        if should_close {
            self.close_menu(false);
        }
    }

    pub(in crate::tab_overlay) fn menu_kill_focus(&mut self, hwnd: HWND) {
        let should_close = self
            .menu
            .as_mut()
            .is_some_and(|active_menu| active_menu.menu.activation_changed(hwnd, false));
        if should_close {
            self.close_menu(false);
        }
    }

    pub(in crate::tab_overlay) fn menu_is_submenu(&self, hwnd: HWND) -> bool {
        self.menu
            .as_ref()
            .is_some_and(|active| active.menu.is_submenu(hwnd))
    }

    pub(in crate::tab_overlay) fn menu_close_request(&mut self, hwnd: HWND) {
        if self
            .menu
            .as_ref()
            .is_some_and(|active| active.menu.is_submenu(hwnd))
        {
            return;
        }
        self.close_menu(true);
    }

    pub(in crate::tab_overlay) fn menu_dpi_changed(&mut self) {
        self.close_menu(false);
    }

    pub(in crate::tab_overlay) fn close_menu(
        &mut self,
        restore_focus: bool,
    ) -> Option<MenuContext> {
        let ActiveMenu { menu, context } = self.menu.take()?;
        drop(menu);
        if restore_focus {
            restore_target_focus(context.target_raw);
        }
        Some(context)
    }

    fn finish_menu_action(&mut self, action: OverlayMenuAction) {
        let Some(context) = self.close_menu(false) else {
            return;
        };
        if !matches!(action, OverlayMenuAction::RenameAlias) {
            restore_target_focus(context.target_raw);
        }
        self.execute_menu_action(context, action);
    }

    fn execute_menu_action(&mut self, context: MenuContext, action: OverlayMenuAction) {
        let MenuContext {
            overlay_hwnd_raw,
            target_raw,
            menu_target,
            entry,
            ..
        } = context;
        match action {
            OverlayMenuAction::RenameAlias => {
                if let ContextMenuTarget::Tab { index } = menu_target {
                    self.start_alias_edit(win::hwnd(overlay_hwnd_raw), index);
                }
            }
            OverlayMenuAction::ResetAlias => {
                let Some(tab) = entry.as_ref() else {
                    return;
                };
                self.apply_tab_alias(overlay_hwnd_raw, tab, None);
            }
            OverlayMenuAction::SetColor(color) => {
                let Some(tab) = entry.as_ref() else {
                    return;
                };
                self.apply_tab_color(overlay_hwnd_raw, tab, color);
            }
            OverlayMenuAction::CopyPath => {
                let Some(tab) = entry.as_ref() else {
                    return;
                };
                let path = tab.location.as_navigate_arg();
                if let Err(error) = crate::clipboard::copy_text(path.as_ref()) {
                    tracing::warn!(
                        %error,
                        window = target_raw,
                        index = tab.tab_index,
                        "tab overlay: copy path failed"
                    );
                }
            }
            OverlayMenuAction::NewTab => self.open_tab(overlay_hwnd_raw, target_raw),
        }
    }
}
