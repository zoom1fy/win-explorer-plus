//! Overlay application state, event processing, maintenance and creation.

mod editor;
mod events;
mod update;

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Arc;
use std::time::Instant;

use anyhow::Context;
use windows::Win32::Foundation::{HINSTANCE, HWND, RECT};
use windows::Win32::Graphics::Direct2D::ID2D1Factory;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GWLP_HWNDPARENT, GetWindowLongPtrW, IsIconic, IsWindow, IsWindowVisible,
    SetWindowLongPtrW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_THICKFRAME,
};
use windows::core::PCWSTR;
use wxp_core::WindowHandle;
use wxp_explorer::ExplorerClient;
use wxp_store::Paths;

use crate::folder_icon::FolderIcons;
use crate::tab_index::TabIndex;
use crate::win;

use super::alias_editor::AliasEditor;
use super::host::{apply_dwm_attributes, disable_target_transitions, is_cloaked};
use super::state::{ActiveMenu, DesiredOverlay, EventSender, OverlayHoverRegistry, OverlayWindow};
use super::{OVERLAY_CLASS, OVERLAY_TITLE};

/// Finds an overlay by its own window handle. `OverlayApp::windows` stays
/// keyed by the target Explorer window raw handle, so lookups that start from
/// an overlay HWND must compare the stored handle instead of indexing the map.
fn overlay_by_hwnd_in(
    windows: &HashMap<isize, OverlayWindow>,
    overlay_hwnd_raw: isize,
) -> Option<&OverlayWindow> {
    windows
        .values()
        .find(|overlay| win::raw(overlay.hwnd) == overlay_hwnd_raw)
}

fn overlay_by_hwnd_in_mut(
    windows: &mut HashMap<isize, OverlayWindow>,
    overlay_hwnd_raw: isize,
) -> Option<&mut OverlayWindow> {
    windows
        .values_mut()
        .find(|overlay| win::raw(overlay.hwnd) == overlay_hwnd_raw)
}

fn rect_matches(left: RECT, right: RECT) -> bool {
    left.left == right.left
        && left.top == right.top
        && left.right == right.right
        && left.bottom == right.bottom
}

pub(super) struct OverlayApp {
    pub(super) factory: ID2D1Factory,
    pub(super) write_factory: IDWriteFactory,
    pub(super) client: Arc<ExplorerClient>,
    pub(super) tab_index: TabIndex,
    pub(super) paths: Paths,
    pub(super) windows: HashMap<isize, OverlayWindow>,
    pub(super) desired: HashMap<isize, DesiredOverlay>,
    pub(super) editor: Option<AliasEditor>,
    pub(super) menu: Option<ActiveMenu>,
    pub(super) hinstance: HINSTANCE,
    pub(super) events_tx: EventSender,
    pub(super) hover: OverlayHoverRegistry,
    pub(super) theme_dark: bool,
    pub(super) last_theme_check: Instant,
    pub(super) cache_revision: u64,
    pub(super) folder_icons: Option<FolderIcons>,
    pub(super) wake: bool,
}

impl OverlayApp {
    /// Handles a wake-window message: `0` is a generic wake (cache change,
    /// worker event); any other handle only wakes when it is a tracked target
    /// (existing overlay or desired window awaiting creation), so unrelated
    /// global WinEvents never trigger a full update pass.
    pub(super) fn note_wake(&mut self, target_raw: isize) {
        if target_raw == 0
            || self.windows.contains_key(&target_raw)
            || self.desired.contains_key(&target_raw)
        {
            self.wake = true;
        }
    }

    pub(super) fn overlay_by_hwnd(&self, overlay_hwnd_raw: isize) -> Option<&OverlayWindow> {
        overlay_by_hwnd_in(&self.windows, overlay_hwnd_raw)
    }

    pub(super) fn overlay_by_hwnd_mut(
        &mut self,
        overlay_hwnd_raw: isize,
    ) -> Option<&mut OverlayWindow> {
        overlay_by_hwnd_in_mut(&mut self.windows, overlay_hwnd_raw)
    }

    fn create_overlay(&mut self, window: WindowHandle) -> anyhow::Result<()> {
        let class_name = win::wide(OVERLAY_CLASS);
        let title = win::wide(OVERLAY_TITLE);
        let app_ptr: *mut OverlayApp = self;
        // SAFETY: creates a hidden borderless popup; the class is registered and
        // `app_ptr` is stored through WM_NCCREATE.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP | WS_THICKFRAME,
                0,
                0,
                100,
                32,
                None,
                None,
                Some(self.hinstance),
                Some(app_ptr as *const c_void),
            )
        }
        .context("CreateWindowExW(tab overlay)")?;
        let dark = self.theme_dark;
        apply_dwm_attributes(hwnd, dark);
        let target = win::hwnd(window.get());
        // Make the overlay an owned window of the Explorer frame so Windows
        // keeps it above the frame during activation/raise/close animations
        // without making it topmost over other applications.
        // SAFETY: both handles are live top-level windows; setting the owner of
        // a top-level window across processes is allowed.
        let applied = unsafe {
            let _ = SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, target.0 as isize);
            GetWindowLongPtrW(hwnd, GWLP_HWNDPARENT) == target.0 as isize
        };
        let mut overlay = OverlayWindow::new(hwnd, target);
        overlay.dark = dark;
        // Windows hides an owned popup immediately when its owner minimizes,
        // and DWM only animates the native Explorer frame — revealing the
        // native tab strip during the minimize/restore animation. Forcing
        // transitions off for the owner makes minimize/restore instant instead.
        let transitions_forced = disable_target_transitions(target);
        overlay.transitions_forced = transitions_forced;
        if !applied {
            tracing::debug!(window = %window, "tab overlay: owner assignment unavailable, using Z-order fallback");
        }
        self.windows.insert(window.get(), overlay);
        tracing::debug!(
            window = %window,
            owned = applied,
            transitions_forced,
            "tab overlay: created"
        );
        Ok(())
    }

    pub(super) fn render(&mut self, hwnd: HWND) {
        let factory = self.factory.clone();
        let write_factory = self.write_factory.clone();
        let folder_icons = self.folder_icons.as_ref();
        let Some(overlay) = self
            .windows
            .values_mut()
            .find(|overlay| overlay.hwnd == hwnd)
        else {
            return;
        };
        if let Err(error) = overlay.render(&factory, &write_factory, folder_icons) {
            tracing::debug!(%error, "tab overlay: render failed");
        }
    }

    pub(super) fn render_menu(&mut self, hwnd: HWND) {
        let factory = self.factory.clone();
        let write_factory = self.write_factory.clone();
        let Some(active) = self.menu.as_mut() else {
            return;
        };
        if let Err(error) = active.menu.render(hwnd, &factory, &write_factory) {
            tracing::debug!(%error, "tab overlay: context menu render failed");
        }
    }

    pub(super) fn render_editor(&mut self, hwnd: HWND) {
        let factory = self.factory.clone();
        let write_factory = self.write_factory.clone();
        let Some(editor) = self.editor.as_mut().filter(|editor| editor.hwnd == hwnd) else {
            return;
        };
        if let Err(error) = editor.render(&factory, &write_factory) {
            tracing::debug!(%error, "tab overlay: alias editor render failed");
        }
    }

    fn maintain_menu(&mut self) {
        let Some(active) = self.menu.as_ref() else {
            return;
        };
        let alive = active.menu.windows_alive();
        let target = active.context.target;
        let overlay_hwnd_raw = active.context.overlay_hwnd_raw;
        let anchor_rect = active.context.target_rect;
        // SAFETY: predicates accept any handle and return false for invalid ones.
        let target_ok = unsafe { IsWindow(Some(target)) }.as_bool()
            && unsafe { IsWindowVisible(target).as_bool() && !IsIconic(target).as_bool() }
            && !is_cloaked(target);
        if !alive || !target_ok {
            self.close_menu(false);
            return;
        }
        if self.editor.is_some() {
            self.close_menu(false);
            return;
        }
        let overlay_ok = self
            .overlay_by_hwnd(overlay_hwnd_raw)
            .is_some_and(|overlay| {
                !overlay.suspended
                    && overlay.placed.is_some()
                    && rect_matches(overlay.target_rect, anchor_rect)
            });
        if !overlay_ok {
            self.close_menu(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_lookup_by_hwnd_does_not_confuse_target_map_key() {
        let target_raw = 0x100isize;
        let overlay_raw = 0x200isize;
        let overlay = OverlayWindow::new(win::hwnd(overlay_raw), win::hwnd(target_raw));
        let mut windows = HashMap::new();
        windows.insert(target_raw, overlay);
        assert_eq!(
            overlay_by_hwnd_in(&windows, overlay_raw).map(|item| win::raw(item.hwnd)),
            Some(overlay_raw)
        );
        assert!(overlay_by_hwnd_in_mut(&mut windows, overlay_raw).is_some());
        // Looking up by the target map key must not find the overlay.
        assert!(overlay_by_hwnd_in(&windows, target_raw).is_none());
        assert!(overlay_by_hwnd_in_mut(&mut windows, target_raw).is_none());
    }
}
