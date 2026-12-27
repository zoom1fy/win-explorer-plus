//! Inline alias editor popup creation and activation.

use std::ffi::c_void;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, HWND_TOPMOST, SWP_SHOWWINDOW, SetTimer, SetWindowPos, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::PCWSTR;

use crate::palette::{accent_color, force_foreground};
use crate::win;

use super::super::alias_editor::{
    AliasEditor, AliasEditorSpec, EDITOR_CARET_BLINK_MS, EDITOR_CARET_TIMER_ID,
};
use super::super::app::OverlayApp;
use super::super::layout::editor_rect;
use super::super::publish_overlay_hover;
use super::super::{ALIAS_EDITOR_CLASS, ALIAS_EDITOR_TITLE};

impl OverlayApp {
    pub(super) fn start_alias_edit(&mut self, overlay_hwnd: HWND, tab_index: u32) {
        if self.menu.is_some() {
            self.close_menu(false);
        }
        if self.editor.is_some() {
            self.finish_editor(false, false);
        }
        let overlay_hwnd_raw = win::raw(overlay_hwnd);
        let Some((placed, target, target_raw, scale, dark, visual_bounds, entry)) =
            self.overlay_by_hwnd(overlay_hwnd_raw).and_then(|overlay| {
                let placed = overlay.placed?;
                let visual = overlay
                    .layout
                    .iter()
                    .find(|visual| visual.tab_index == tab_index)?;
                let entry = overlay
                    .tabs
                    .iter()
                    .find(|tab| tab.tab_index == tab_index)?
                    .clone();
                Some((
                    placed,
                    overlay.target,
                    overlay.target_raw,
                    overlay.scale,
                    overlay.dark,
                    visual.bounds,
                    entry,
                ))
            })
        else {
            return;
        };
        let rect = editor_rect(placed, visual_bounds, scale);
        if let Some(overlay) = self.overlay_by_hwnd_mut(overlay_hwnd_raw) {
            overlay.clear_hover();
            overlay.tracking_mouse = false;
            overlay.last_pointer = None;
            overlay.invalidate();
        }
        publish_overlay_hover(&self.hover, overlay_hwnd_raw, None);
        let class_name = win::wide(ALIAS_EDITOR_CLASS);
        let title = win::wide(ALIAS_EDITOR_TITLE);
        let app_ptr: *mut OverlayApp = self;
        // SAFETY: creates a hidden topmost tool popup owned by this thread; the
        // OverlayApp pointer is stored through WM_NCCREATE before it is used.
        let editor_hwnd = match unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                None,
                None,
                Some(self.hinstance),
                Some(app_ptr as *const c_void),
            )
        } {
            Ok(hwnd) => hwnd,
            Err(error) => {
                tracing::warn!(%error, window = target_raw, "tab overlay: cannot create alias editor");
                return;
            }
        };
        let spec = AliasEditorSpec {
            overlay_hwnd: overlay_hwnd_raw,
            window: entry.window,
            target,
            target_raw,
            tab_index,
            location: entry.location.clone(),
            initial_alias: entry.alias.clone().unwrap_or_default(),
            scale,
            dark,
            accent: accent_color(),
            placed: rect,
        };
        let mut editor = AliasEditor::new(editor_hwnd, spec);
        // SAFETY: installs a caret blink timer for our own editor window.
        let timer = unsafe {
            SetTimer(
                Some(editor_hwnd),
                EDITOR_CARET_TIMER_ID,
                EDITOR_CARET_BLINK_MS,
                None,
            )
        };
        editor.caret_timer = timer != 0;
        self.editor = Some(editor);
        // SAFETY: shows/repositions our own editor window as topmost.
        let _ = unsafe {
            SetWindowPos(
                editor_hwnd,
                Some(HWND_TOPMOST),
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                SWP_SHOWWINDOW,
            )
        };
        force_foreground(editor_hwnd);
        if let Some(editor) = self.editor.as_mut() {
            editor.caret_visible = true;
            editor.invalidate();
        }
        tracing::debug!(
            window = target_raw,
            index = tab_index,
            "tab overlay: alias editor opened"
        );
    }
}
