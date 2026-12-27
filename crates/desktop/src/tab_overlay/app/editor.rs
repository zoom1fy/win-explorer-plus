//! Inline alias editor input, focus handling and positioning.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_BACK, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_TOPMOST, IsIconic, IsWindow, IsWindowVisible, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos,
};
use wxp_core::PixelRect;

use crate::tab_index::{persist_aliases, set_tab_alias};

use super::super::alias_editor::EditorOutcome;
use super::super::host::{is_cloaked, restore_target_focus};
use super::super::layout::editor_rect;
use super::OverlayApp;

impl OverlayApp {
    pub(in crate::tab_overlay) fn editor_input_char(&mut self, hwnd: HWND, unit: u32) {
        let Some(editor) = self.editor.as_mut().filter(|editor| editor.hwnd == hwnd) else {
            return;
        };
        if unit > u32::from(u16::MAX) {
            return;
        }
        if editor.push_utf16(unit as u16) {
            editor.caret_visible = true;
            editor.invalidate();
        }
    }

    pub(in crate::tab_overlay) fn editor_key(&mut self, hwnd: HWND, vk: u32) {
        if !self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.hwnd == hwnd)
        {
            return;
        }
        if vk == u32::from(VK_RETURN.0) {
            self.finish_editor(true, true);
        } else if vk == u32::from(VK_ESCAPE.0) {
            self.finish_editor(false, true);
        } else if vk == u32::from(VK_BACK.0) {
            if let Some(editor) = self.editor.as_mut().filter(|editor| editor.hwnd == hwnd) {
                if editor.backspace() {
                    editor.caret_visible = true;
                    editor.invalidate();
                }
            }
        }
    }

    pub(in crate::tab_overlay) fn finish_editor(&mut self, save: bool, restore_focus: bool) {
        if self.editor.is_none() {
            return;
        }
        let outcome = if save {
            let result = self.editor.as_ref().map(|editor| editor.buffer.commit());
            match result {
                Some(Ok(alias)) => EditorOutcome::Save(alias),
                Some(Err(error)) => {
                    tracing::warn!(%error, "tab overlay: alias rejected");
                    if let Some(editor) = self.editor.as_mut() {
                        editor.caret_visible = true;
                        editor.invalidate();
                    }
                    return;
                }
                None => return,
            }
        } else {
            EditorOutcome::Cancel
        };
        let Some(editor) = self.editor.take() else {
            return;
        };
        let overlay_hwnd_raw = editor.overlay_hwnd;
        let window = editor.window;
        let tab_index = editor.tab_index;
        let location = editor.location.clone();
        let target_raw = editor.target_raw;
        drop(editor);
        if let EditorOutcome::Save(alias) = outcome {
            let updated = set_tab_alias(&self.tab_index, window, tab_index, &location, alias);
            if updated {
                persist_aliases(&self.paths, &self.tab_index);
            } else {
                tracing::warn!(
                    window = %window,
                    index = tab_index,
                    "tab overlay: alias target tab no longer exists"
                );
            }
            self.invalidate_overlay_hwnd(overlay_hwnd_raw);
        }
        if restore_focus {
            restore_target_focus(target_raw);
        }
    }

    pub(super) fn maintain_editor(&mut self) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let hwnd = editor.hwnd;
        let target = editor.target;
        let overlay_hwnd_raw = editor.overlay_hwnd;
        let tab_index = editor.tab_index;
        // SAFETY: predicates accept any handle and return false for invalid ones.
        let alive = unsafe { IsWindow(Some(hwnd)) }.as_bool();
        if !alive {
            self.editor = None;
            return;
        }
        if editor.focus_lost {
            self.finish_editor(false, false);
            return;
        }
        // SAFETY: visibility predicates accept any handle; target was live when
        // the editor opened and is revalidated every tick.
        let target_ok = unsafe { IsWindow(Some(target)) }.as_bool()
            && unsafe { IsWindowVisible(target).as_bool() && !IsIconic(target).as_bool() }
            && !is_cloaked(target);
        if !target_ok || self.overlay_by_hwnd(overlay_hwnd_raw).is_none() {
            self.finish_editor(false, false);
            return;
        }
        let Some(desired) = self.editor_rect_for(overlay_hwnd_raw, tab_index) else {
            self.finish_editor(false, false);
            return;
        };
        if let Some(editor) = self.editor.as_mut() {
            if editor.placed == Some(desired) {
                return;
            }
            // SAFETY: repositions our own topmost editor window without activating it.
            let _ = unsafe {
                SetWindowPos(
                    editor.hwnd,
                    Some(HWND_TOPMOST),
                    desired.x,
                    desired.y,
                    desired.w,
                    desired.h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                )
            };
            editor.placed = Some(desired);
        }
    }

    fn editor_rect_for(&self, overlay_hwnd_raw: isize, tab_index: u32) -> Option<PixelRect> {
        let overlay = self.overlay_by_hwnd(overlay_hwnd_raw)?;
        let placed = overlay.placed?;
        let visual = overlay
            .layout
            .iter()
            .find(|visual| visual.tab_index == tab_index)?;
        Some(editor_rect(placed, visual.bounds, overlay.scale))
    }
}
