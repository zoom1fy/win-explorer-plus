//! Periodic overlay update: theme/cache reconciliation, overlay lifecycle and geometry requests.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use windows::Win32::Foundation::RECT;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsIconic, IsWindow, IsWindowVisible};
use wxp_core::WindowHandle;

use crate::palette::system_uses_dark_theme;
use crate::tab_index::TabEntry;
use crate::win;

use super::super::host::{apply_dwm_attributes, is_cloaked, target_is_overlayable};
use super::super::publish_overlay_hover;
use super::super::render::sample_titlebar_color;
use super::super::state::{DesiredOverlay, OverlayEvent};
use super::super::window::{GEOMETRY_RETRY, MOTION_HOLD, SETTLE_DELAY, THEME_CHECK_INTERVAL};
use super::OverlayApp;

impl OverlayApp {
    /// Refreshes overlay state; returns `true` while motion or animation is
    /// active so the thread should poll at the faster tick rate.
    pub(in crate::tab_overlay) fn update(&mut self, now: Instant) -> bool {
        self.maintain_editor();
        self.maintain_menu();
        let mut busy = false;
        let hover_registry = Arc::clone(&self.hover);
        if now.saturating_duration_since(self.last_theme_check) >= THEME_CHECK_INTERVAL {
            self.last_theme_check = now;
            let dark = system_uses_dark_theme();
            if dark != self.theme_dark {
                self.theme_dark = dark;
                for overlay in self.windows.values_mut() {
                    overlay.dark = dark;
                    apply_dwm_attributes(overlay.hwnd, dark);
                    overlay.invalidate();
                    busy = true;
                }
                if let Some(active) = self.menu.as_mut() {
                    active.menu.set_dark(dark);
                }
                if let Some(editor) = self.editor.as_mut() {
                    editor.dark = dark;
                    editor.invalidate();
                }
            }
        }

        let revision = {
            let cache = self
                .tab_index
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            cache.revision()
        };

        if revision != self.cache_revision {
            self.cache_revision = revision;
            let entries = {
                let cache = self
                    .tab_index
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                cache.entries().to_vec()
            };
            let mut by_window: Vec<(WindowHandle, Vec<TabEntry>)> = Vec::new();
            for entry in entries {
                if let Some((_, tabs)) = by_window
                    .iter_mut()
                    .find(|(window, _)| *window == entry.window)
                {
                    tabs.push(entry);
                } else {
                    by_window.push((entry.window, vec![entry]));
                }
            }
            let live: HashSet<isize> = by_window.iter().map(|(window, _)| window.get()).collect();
            let stale: Vec<isize> = self
                .windows
                .keys()
                .copied()
                .filter(|raw| !live.contains(raw))
                .collect();
            for raw in stale {
                if let Some(overlay) = self.windows.get(&raw) {
                    publish_overlay_hover(&hover_registry, win::raw(overlay.hwnd), None);
                }
                self.windows.remove(&raw);
            }
            let mut desired = HashMap::with_capacity(by_window.len());
            for (window, tabs) in by_window {
                let raw = window.get();
                if self
                    .windows
                    .get(&raw)
                    .is_some_and(|overlay| overlay.tabs != tabs)
                {
                    if let Some(overlay) = self.windows.get_mut(&raw) {
                        overlay.apply_tabs(tabs.clone(), now);
                        let overlay_hwnd_raw = win::raw(overlay.hwnd);
                        publish_overlay_hover(
                            &hover_registry,
                            overlay_hwnd_raw,
                            overlay.hover_info(),
                        );
                        busy = true;
                    }
                }
                desired.insert(raw, DesiredOverlay { window, tabs });
            }
            self.desired = desired;
        }

        // Overlay windows may only be created for targets on the current
        // virtual desktop: a popup created while the target is cloaked would
        // stay on the current desktop and float over unrelated windows. Keep
        // the desired tabs cached and create the overlay once it becomes
        // visible on this desktop.
        let missing: Vec<isize> = self
            .desired
            .keys()
            .copied()
            .filter(|raw| !self.windows.contains_key(raw))
            .filter(|raw| target_is_overlayable(win::hwnd(*raw)))
            .collect();
        for raw in missing {
            let Some(desired) = self.desired.get(&raw) else {
                continue;
            };
            let window = desired.window;
            let tabs = desired.tabs.clone();
            if let Err(error) = self.create_overlay(window) {
                tracing::debug!(%error, window = %window, "tab overlay: cannot create window");
                continue;
            }
            if let Some(overlay) = self.windows.get_mut(&raw) {
                overlay.apply_tabs(tabs, now);
                let overlay_hwnd_raw = win::raw(overlay.hwnd);
                publish_overlay_hover(&hover_registry, overlay_hwnd_raw, overlay.hover_info());
            }
            busy = true;
        }

        let client_for_requests = Arc::clone(&self.client);
        let tx_for_requests = self.events_tx.clone();
        let theme_dark = self.theme_dark;
        let raws: Vec<isize> = self.windows.keys().copied().collect();
        let mut gone = Vec::new();

        for raw in raws {
            let Some(overlay) = self.windows.get_mut(&raw) else {
                continue;
            };
            let target = overlay.target;
            // SAFETY: handles are checked with IsWindow before use.
            if !unsafe { IsWindow(Some(target)) }.as_bool() || is_cloaked(target) {
                let overlay_hwnd_raw = win::raw(overlay.hwnd);
                gone.push(raw);
                publish_overlay_hover(&hover_registry, overlay_hwnd_raw, None);
                continue;
            }
            let visible =
                unsafe { IsWindowVisible(target).as_bool() && !IsIconic(target).as_bool() };
            if !visible {
                if !overlay.suspended {
                    overlay.suspended = true;
                    overlay.hide();
                    overlay.clear_hover();
                    let overlay_hwnd_raw = win::raw(overlay.hwnd);
                    publish_overlay_hover(&hover_registry, overlay_hwnd_raw, None);
                    overlay.force_geometry = overlay.tab_view.is_none();
                }
                continue;
            }
            if overlay.suspended {
                overlay.suspended = false;
                overlay.placed = None;
                overlay.force_geometry = true;
                // A restore is not a drag: allow the geometry request on the
                // first visible tick instead of waiting for the settle delay.
                overlay.last_motion = now.checked_sub(SETTLE_DELAY).unwrap_or(now);
                overlay.last_tick = now;
                overlay.invalidate();
                busy = true;
            }

            // SAFETY: `target` is a live Explorer window; DPI query falls back to 96.
            let dpi = unsafe { GetDpiForWindow(target) }.max(96);
            let scale = dpi as f32 / 96.0;
            if (overlay.scale - scale).abs() > 0.001 {
                overlay.scale = scale;
                overlay.force_geometry = true;
                overlay.refresh_tab_view();
                overlay.rebuild_layout(now, false, true);
                overlay.invalidate();
            }
            if overlay.dark != theme_dark {
                overlay.dark = theme_dark;
                overlay.titlebar_rgb = None;
                overlay.force_geometry = true;
                apply_dwm_attributes(overlay.hwnd, theme_dark);
                overlay.invalidate();
            }

            let mut rect = RECT::default();
            // SAFETY: valid window handle and out pointer.
            if unsafe { GetWindowRect(target, &mut rect) }.is_err() {
                continue;
            }
            let width = rect.right - rect.left;
            let height = rect.bottom - rect.top;
            if rect.left <= -20000 || rect.top <= -20000 || width < 64 || height < 32 {
                // Minimized/restoring windows briefly report an off-screen or
                // degenerate rectangle; keep the overlay hidden until it settles.
                overlay.last_motion = now;
                if overlay.placed.is_some() {
                    overlay.hide();
                }
                continue;
            }
            if overlay.target_rect.right == 0 && overlay.target_rect.bottom == 0 {
                overlay.target_rect = rect;
                if overlay.refresh_tab_view() {
                    overlay.rebuild_layout(now, false, true);
                    overlay.invalidate();
                }
            } else if rect.left != overlay.target_rect.left
                || rect.top != overlay.target_rect.top
                || rect.right != overlay.target_rect.right
                || rect.bottom != overlay.target_rect.bottom
            {
                let old_w = overlay.target_rect.right - overlay.target_rect.left;
                let old_h = overlay.target_rect.bottom - overlay.target_rect.top;
                let dw = width - old_w;
                let dh = height - old_h;
                overlay.target_rect = rect;
                overlay.last_motion = now;
                if overlay.refresh_tab_view() {
                    // Local tab layout is relative to the overlay: only a
                    // width/height change needs a reflow while the window moves.
                    overlay.rebuild_layout(now, false, false);
                    overlay.invalidate();
                }
                if overlay.hover_tab.is_some() {
                    let overlay_hwnd_raw = win::raw(overlay.hwnd);
                    publish_overlay_hover(&hover_registry, overlay_hwnd_raw, overlay.hover_info());
                }
                if dw != 0 || dh != 0 {
                    overlay.force_geometry = true;
                }
            }

            if now.saturating_duration_since(overlay.last_motion) < MOTION_HOLD {
                busy = true;
            }

            let stable = now.saturating_duration_since(overlay.last_motion) >= SETTLE_DELAY;
            // Retry only until geometry is known. Once cached, explicit triggers
            // (move/resize, DPI, theme, restore) refresh it; periodic UIA
            // revalidation of a static overlay just wastes CPU.
            let retry_due =
                overlay.tab_view.is_none() && overlay.last_geometry.elapsed() >= GEOMETRY_RETRY;
            let needs_geometry =
                !overlay.geometry_pending && stable && (retry_due || overlay.force_geometry);
            if needs_geometry {
                overlay.geometry_pending = true;
                let request_rect = overlay.target_rect;
                let client = Arc::clone(&client_for_requests);
                let tx = tx_for_requests.clone();
                let window = WindowHandle::new(raw);
                let scale = overlay.scale;
                let sample_color = overlay.titlebar_rgb.is_none();
                thread::spawn(move || {
                    let Some(window) = window else {
                        return;
                    };
                    let result = client
                        .tab_view_rect(window)
                        .map_err(|error| error.to_string());
                    let titlebar_rgb = match (&result, sample_color) {
                        (Ok(view), true) => {
                            sample_titlebar_color(win::hwnd(raw), request_rect, *view, scale)
                        }
                        _ => None,
                    };
                    tx.send(OverlayEvent::Geometry {
                        window_raw: raw,
                        request_rect,
                        result,
                        titlebar_rgb,
                    });
                });
            }

            if overlay.tab_view.is_some() {
                overlay.sync_position_and_zorder();
            } else if overlay.placed.is_some() {
                overlay.hide();
            }
            if overlay.animate(now) {
                busy = true;
            }
        }

        for raw in gone {
            self.windows.remove(&raw);
        }
        busy
    }
}
