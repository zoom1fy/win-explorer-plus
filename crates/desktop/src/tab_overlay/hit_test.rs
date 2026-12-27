//! Overlay tab-strip hit testing and hover target resolution.

use super::layout::{CLOSE_SIZE_DIP, FloatRect};
use super::state::OverlayWindow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hit {
    Tab { index: u32, close: bool },
    Plus,
    Scroll(i32),
    Empty,
}

impl OverlayWindow {
    pub(super) fn close_rect_for(bounds: FloatRect, scale: f32) -> Option<FloatRect> {
        let size = (CLOSE_SIZE_DIP * scale)
            .min(bounds.h - 4.0 * scale)
            .max(12.0 * scale);
        if size <= 0.0 || bounds.w < 44.0 * scale {
            return None;
        }
        let right = bounds.right() - 4.0 * scale;
        Some(FloatRect {
            x: right - size,
            y: bounds.y + (bounds.h - size) / 2.0,
            w: size,
            h: size,
        })
    }

    /// Updates the hovered target from local coordinates and returns whether
    /// any hover state changed.
    pub(super) fn update_hover_at(&mut self, x: i32, y: i32) -> bool {
        self.update_hover_at_inner(x, y, false)
    }

    /// Recomputes hover against the post-scroll target layout, so a stationary
    /// pointer highlights the tab that will end up under it.
    pub(super) fn update_hover_at_target(&mut self, x: i32, y: i32) -> bool {
        self.update_hover_at_inner(x, y, true)
    }

    fn update_hover_at_inner(&mut self, x: i32, y: i32, use_target: bool) -> bool {
        let original_tab = self.hover_tab;
        let original_close = self.hover_close;
        let original_plus = self.hover_plus;
        let original_scroll = self.hover_scroll;
        let initial = self.hit_test_inner(x, y, use_target);
        let hit = match initial {
            Hit::Tab {
                index,
                close: false,
            } if original_tab != Some(index) => {
                // Re-run the hit test so entering an inactive tab's close
                // button highlights it immediately, without requiring motion.
                self.hover_tab = Some(index);
                self.hit_test_inner(x, y, use_target)
            }
            other => other,
        };
        let (hover_tab, hover_close, hover_plus, hover_scroll) = match hit {
            Hit::Tab { index, close: true } => (Some(index), Some(index), false, None),
            Hit::Tab {
                index,
                close: false,
            } => (Some(index), None, false, None),
            Hit::Plus => (None, None, true, None),
            Hit::Scroll(direction) => (None, None, false, Some(direction)),
            Hit::Empty => (None, None, false, None),
        };
        let changed = original_tab != hover_tab
            || original_close != hover_close
            || original_plus != hover_plus
            || original_scroll != hover_scroll;
        self.hover_tab = hover_tab;
        self.hover_close = hover_close;
        self.hover_plus = hover_plus;
        self.hover_scroll = hover_scroll;
        changed
    }

    pub(super) fn hit_test(&self, x: i32, y: i32) -> Hit {
        self.hit_test_inner(x, y, false)
    }

    fn hit_test_inner(&self, x: i32, y: i32, use_target: bool) -> Hit {
        let px = x as f32;
        let py = y as f32;
        let add_rect = if use_target {
            self.add_target.or(self.add_rect)
        } else {
            self.add_rect
        };
        if add_rect.is_some_and(|rect| rect.contains(px, py)) {
            return Hit::Plus;
        }
        if self.scroll_left.is_some_and(|rect| rect.contains(px, py)) {
            return Hit::Scroll(-1);
        }
        if self.scroll_right.is_some_and(|rect| rect.contains(px, py)) {
            return Hit::Scroll(1);
        }
        if px >= self.tabs_clip_right {
            return Hit::Empty;
        }
        for visual in &self.layout {
            let bounds = if use_target {
                visual.target
            } else {
                visual.bounds
            };
            if bounds.w <= 1.0 || !bounds.contains(px, py) {
                continue;
            }
            let close_visible =
                visual.active_target > 0.5 || self.hover_tab == Some(visual.tab_index);
            if close_visible {
                if let Some(close) = Self::close_rect_for(bounds, self.scale) {
                    if close.contains(px, py) {
                        return Hit::Tab {
                            index: visual.tab_index,
                            close: true,
                        };
                    }
                }
            }
            return Hit::Tab {
                index: visual.tab_index,
                close: false,
            };
        }
        Hit::Empty
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use windows::Win32::Foundation::HWND;

    use super::super::layout::SCROLL_BUTTON_STEP_DIP;
    use super::super::test_support::{entry, rect, tabs};
    use super::*;

    #[test]
    fn hit_test_uses_layout_and_visible_controls() {
        let mut overlay = OverlayWindow::new(HWND::default(), HWND::default());
        overlay.tab_view = Some(rect(0, 0, 900, 38));
        overlay.tabs = vec![
            entry(0, "Alpha", true),
            entry(1, "Beta", false),
            entry(2, "Gamma", false),
        ];
        let now = Instant::now();
        overlay.rebuild_layout(now, false, true);
        assert_eq!(overlay.layout.len(), 3);

        let first = overlay.layout[0].bounds;
        let close0 = OverlayWindow::close_rect_for(first, overlay.scale).expect("close");
        assert_eq!(
            overlay.hit_test(
                (close0.x + close0.w / 2.0) as i32,
                (close0.y + close0.h / 2.0) as i32
            ),
            Hit::Tab {
                index: 0,
                close: true
            }
        );
        assert_eq!(
            overlay.hit_test((first.x + 20.0) as i32, (first.y + 10.0) as i32),
            Hit::Tab {
                index: 0,
                close: false
            }
        );

        let second = overlay.layout[1].bounds;
        let close1 = OverlayWindow::close_rect_for(second, overlay.scale).expect("close");
        let close1_x = (close1.x + close1.w / 2.0) as i32;
        let close1_y = (close1.y + close1.h / 2.0) as i32;
        // The inactive tab only shows its close button while hovered.
        assert_eq!(
            overlay.hit_test(close1_x, close1_y),
            Hit::Tab {
                index: 1,
                close: false
            }
        );
        overlay.hover_tab = Some(1);
        assert_eq!(
            overlay.hit_test(close1_x, close1_y),
            Hit::Tab {
                index: 1,
                close: true
            }
        );

        let plus = overlay.add_rect.expect("plus");
        assert_eq!(
            overlay.hit_test(
                (plus.x + plus.w / 2.0) as i32,
                (plus.y + plus.h / 2.0) as i32
            ),
            Hit::Plus
        );
        assert_eq!(overlay.hit_test(700, 19), Hit::Empty);
    }

    #[test]
    fn overflow_hit_test_exposes_scroll_buttons() {
        let mut overlay = OverlayWindow::new(HWND::default(), HWND::default());
        overlay.tab_view = Some(rect(0, 0, 900, 38));
        overlay.tabs = tabs(20, 2);
        overlay.rebuild_layout(Instant::now(), false, true);
        let right = overlay.scroll_right.expect("scroll right");
        assert_eq!(
            overlay.hit_test(
                (right.x + right.w / 2.0) as i32,
                (right.y + right.h / 2.0) as i32
            ),
            Hit::Scroll(1)
        );
        let left = overlay.scroll_left.expect("scroll left");
        assert_eq!(
            overlay.hit_test(
                (left.x + left.w / 2.0) as i32,
                (left.y + left.h / 2.0) as i32
            ),
            Hit::Scroll(-1)
        );
        overlay.scroll_by(SCROLL_BUTTON_STEP_DIP, Instant::now());
        assert!(overlay.scroll_pos > 0.0);
        assert!(
            overlay
                .layout
                .iter()
                .any(|visual| visual.target.x < visual.bounds.x + 0.01)
        );
    }

    #[test]
    fn hover_recomputes_against_target_layout_after_scroll() {
        let mut overlay = OverlayWindow::new(HWND::default(), HWND::default());
        overlay.tab_view = Some(rect(0, 0, 900, 38));
        overlay.tabs = tabs(20, 0);
        let now = Instant::now();
        overlay.rebuild_layout(now, false, true);
        let first = overlay.layout[0].bounds;
        let x = (first.x + 10.0) as i32;
        let y = (first.y + first.h / 2.0) as i32;
        overlay.last_pointer = Some((x, y));
        assert!(overlay.update_hover_at(x, y));
        assert_eq!(overlay.hover_tab, Some(0));
        overlay.scroll_by(SCROLL_BUTTON_STEP_DIP, now);
        assert!(overlay.update_hover_at_target(x, y));
        assert_ne!(overlay.hover_tab, Some(0));
    }
}
