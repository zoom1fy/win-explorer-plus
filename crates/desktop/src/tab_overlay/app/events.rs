//! Overlay worker-event handling: geometry results, refresh and focus restore.

use std::sync::Arc;
use std::time::Instant;

use crate::win;

use super::super::host::restore_target_focus;
use super::super::layout::StripInsets;
use super::super::publish_overlay_hover;
use super::super::state::OverlayEvent;
use super::super::window::SETTLE_DELAY;
use super::OverlayApp;

impl OverlayApp {
    pub(in crate::tab_overlay) fn handle_event(&mut self, event: OverlayEvent, now: Instant) {
        match event {
            OverlayEvent::Geometry {
                window_raw,
                request_rect,
                result,
                titlebar_rgb,
            } => {
                let Some(overlay) = self.windows.get_mut(&window_raw) else {
                    return;
                };
                overlay.geometry_pending = false;
                if let Some(color) = titlebar_rgb {
                    if overlay.titlebar_rgb != Some(color) {
                        overlay.titlebar_rgb = Some(color);
                        overlay.invalidate();
                    }
                }
                match result {
                    Ok(view) => {
                        let request_w = request_rect.right - request_rect.left;
                        let request_h = request_rect.bottom - request_rect.top;
                        let current_w = overlay.target_rect.right - overlay.target_rect.left;
                        let current_h = overlay.target_rect.bottom - overlay.target_rect.top;
                        if request_w != current_w || request_h != current_h {
                            // The window was resized (for example maximized or
                            // unmaximized) while this request was in flight.
                            tracing::debug!(
                                window = window_raw,
                                request_w,
                                request_h,
                                current_w,
                                current_h,
                                view_w = view.w,
                                view_h = view.h,
                                "tab overlay: discarding stale view geometry"
                            );
                            overlay.last_geometry = now;
                            // The window changed size while this request was in
                            // flight; request fresh geometry once motion settles.
                            overlay.force_geometry = true;
                            return;
                        }
                        let Some(candidate) =
                            StripInsets::from_rects(view, request_rect, overlay.scale)
                        else {
                            tracing::debug!(
                                window = window_raw,
                                view_x = view.x,
                                view_y = view.y,
                                view_w = view.w,
                                view_h = view.h,
                                "tab overlay: implausible view geometry"
                            );
                            overlay.last_geometry = now;
                            overlay.force_geometry = false;
                            return;
                        };
                        if let Some(existing) = overlay.insets {
                            if !existing.consistent_with(candidate) {
                                // XAML sometimes reports the width from the
                                // previous maximize/restore state; the cached
                                // DIP insets already give the right rect.
                                tracing::debug!(
                                    window = window_raw,
                                    view_w = view.w,
                                    view_h = view.h,
                                    "tab overlay: discarding inconsistent view geometry"
                                );
                                overlay.last_geometry = now;
                                overlay.force_geometry = false;
                                return;
                            }
                        }
                        overlay.insets = Some(candidate);
                        overlay.last_geometry = now;
                        let moved_recently =
                            now.saturating_duration_since(overlay.last_motion) < SETTLE_DELAY;
                        overlay.force_geometry = moved_recently;
                        let dimensions_changed = overlay.refresh_tab_view();
                        if dimensions_changed {
                            overlay.rebuild_layout(now, false, true);
                            let registry = Arc::clone(&self.hover);
                            let overlay_hwnd_raw = win::raw(overlay.hwnd);
                            publish_overlay_hover(
                                &registry,
                                overlay_hwnd_raw,
                                overlay.hover_info(),
                            );
                        }
                        tracing::debug!(
                            window = window_raw,
                            request_w,
                            request_h,
                            insets_left = candidate.left,
                            insets_right = candidate.right,
                            insets_top = candidate.top,
                            inset_height = candidate.height,
                            "tab overlay: geometry updated"
                        );
                        overlay.invalidate();
                    }
                    Err(error) => {
                        tracing::debug!(%error, window = window_raw, "tab overlay: view rect failed");
                        overlay.last_geometry = now;
                        overlay.force_geometry = false;
                    }
                }
            }
            OverlayEvent::Refresh { overlay_hwnd } => {
                if let Some(hwnd_raw) = overlay_hwnd {
                    if let Some(overlay) = self.overlay_by_hwnd_mut(hwnd_raw) {
                        overlay.pending_add = false;
                        overlay.invalidate();
                    }
                }
            }
            OverlayEvent::FocusTarget { target_raw } => {
                if self.editor.is_none() && self.menu.is_none() {
                    restore_target_focus(target_raw);
                }
            }
        }
    }
}
