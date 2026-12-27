//! Overlay tab mutations: aliases, colors and Explorer tab operations.

use std::sync::Arc;
use std::thread;

use wxp_core::{Explorer, TabColor, TabSlot, WindowHandle};

use crate::tab_index::{
    TabEntry, persist_aliases, refresh_index, remove_tab, set_active_tab, set_tab_alias,
    set_tab_color,
};

use super::super::app::OverlayApp;
use super::super::state::OverlayEvent;

impl OverlayApp {
    pub(super) fn apply_tab_alias(
        &mut self,
        overlay_hwnd_raw: isize,
        tab: &TabEntry,
        alias: Option<String>,
    ) {
        let updated = set_tab_alias(
            &self.tab_index,
            tab.window,
            tab.tab_index,
            &tab.location,
            alias,
        );
        if updated {
            persist_aliases(&self.paths, &self.tab_index);
        } else {
            tracing::warn!(
                window = %tab.window,
                index = tab.tab_index,
                "tab overlay: alias change target tab no longer exists"
            );
        }
        self.invalidate_overlay_hwnd(overlay_hwnd_raw);
    }

    pub(super) fn apply_tab_color(
        &mut self,
        overlay_hwnd_raw: isize,
        tab: &TabEntry,
        color: Option<TabColor>,
    ) {
        let updated = set_tab_color(
            &self.tab_index,
            tab.window,
            tab.tab_index,
            &tab.location,
            color,
        );
        if updated {
            persist_aliases(&self.paths, &self.tab_index);
        } else {
            tracing::warn!(
                window = %tab.window,
                index = tab.tab_index,
                "tab overlay: color change target tab no longer exists"
            );
        }
        self.invalidate_overlay_hwnd(overlay_hwnd_raw);
    }

    pub(in crate::tab_overlay) fn invalidate_overlay_hwnd(&self, overlay_hwnd_raw: isize) {
        if let Some(overlay) = self.overlay_by_hwnd(overlay_hwnd_raw) {
            overlay.invalidate();
        }
    }

    pub(super) fn select_tab(&mut self, target_raw: isize, tab_index: u32) {
        let client = Arc::clone(&self.client);
        let tab_index_cache = Arc::clone(&self.tab_index);
        let tx = self.events_tx.clone();
        if let Some(window) = WindowHandle::new(target_raw) {
            // Optimistically move the highlight before UIA confirms it.
            let _ = set_active_tab(&tab_index_cache, window, tab_index);
        }
        thread::spawn(move || {
            let Some(window) = WindowHandle::new(target_raw) else {
                return;
            };
            let slot = TabSlot {
                window,
                index: tab_index,
            };
            match client.activate(slot) {
                Ok(()) => {
                    // Focus is restored on the overlay thread after activation
                    // so a newly opened inline alias editor is not defocused.
                    tx.send(OverlayEvent::FocusTarget { target_raw });
                }
                Err(error) => {
                    tracing::warn!(%error, window = %window, index = tab_index, "tab overlay: activate failed");
                    let _ = refresh_index(client.as_ref(), &tab_index_cache);
                }
            }
            tx.send(OverlayEvent::Refresh { overlay_hwnd: None });
        });
    }

    pub(super) fn close_tab(&mut self, target_raw: isize, tab_index: u32) {
        let client = Arc::clone(&self.client);
        let tab_index_cache = Arc::clone(&self.tab_index);
        let paths = self.paths.clone();
        let tx = self.events_tx.clone();
        thread::spawn(move || {
            let Some(window) = WindowHandle::new(target_raw) else {
                return;
            };
            let slot = TabSlot {
                window,
                index: tab_index,
            };
            match client.close(slot) {
                Ok(()) => {
                    remove_tab(&tab_index_cache, window, tab_index);
                    persist_aliases(&paths, &tab_index_cache);
                }
                Err(error) => {
                    tracing::warn!(%error, window = %window, index = tab_index, "tab overlay: close failed");
                }
            }
            tx.send(OverlayEvent::Refresh { overlay_hwnd: None });
        });
    }

    pub(super) fn open_tab(&mut self, overlay_hwnd_raw: isize, target_raw: isize) {
        let Some(overlay) = self.overlay_by_hwnd_mut(overlay_hwnd_raw) else {
            return;
        };
        if overlay.pending_add {
            return;
        }
        overlay.pending_add = true;
        overlay.invalidate();
        let client = Arc::clone(&self.client);
        let tab_index = Arc::clone(&self.tab_index);
        let tx = self.events_tx.clone();
        thread::spawn(move || {
            let Some(window) = WindowHandle::new(target_raw) else {
                tx.send(OverlayEvent::Refresh {
                    overlay_hwnd: Some(overlay_hwnd_raw),
                });
                return;
            };
            match client.open_tab(window) {
                Ok(_) => {
                    let _ = refresh_index(client.as_ref(), &tab_index);
                }
                Err(error) => {
                    tracing::warn!(%error, window = %window, "tab overlay: open tab failed");
                }
            }
            tx.send(OverlayEvent::Refresh {
                overlay_hwnd: Some(overlay_hwnd_raw),
            });
        });
    }
}
