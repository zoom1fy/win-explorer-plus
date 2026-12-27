//! Cached Explorer frame-to-TabView insets in DIPs.

use windows::Win32::Foundation::RECT;
use wxp_core::PixelRect;

/// Offsets between the Explorer window frame and its native `TabView`, kept
/// in DIPs so the overlay can track window moves, resizes, maximize/restore
/// and DPI changes without waiting for a new UIA round-trip. UIA reports one
/// of these rects for validation; while XAML catches up after a maximize it
/// can briefly return the previous width, which must not overwrite the cache.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::tab_overlay) struct StripInsets {
    pub(in crate::tab_overlay) left: f32,
    pub(in crate::tab_overlay) right: f32,
    pub(in crate::tab_overlay) top: f32,
    pub(in crate::tab_overlay) height: f32,
}

impl StripInsets {
    pub(in crate::tab_overlay) fn from_rects(
        view: PixelRect,
        target: RECT,
        scale: f32,
    ) -> Option<Self> {
        let scale = scale.max(0.5);
        let left = (view.x - target.left) as f32 / scale;
        let right = (target.right - (view.x + view.w)) as f32 / scale;
        let top = (view.y - target.top) as f32 / scale;
        let height = view.h as f32 / scale;
        let plausible = (0.0..=48.0).contains(&left)
            && (0.0..=48.0).contains(&right)
            && (0.0..=48.0).contains(&top)
            && (16.0..=96.0).contains(&height);
        plausible.then_some(Self {
            left,
            right,
            top,
            height,
        })
    }

    pub(in crate::tab_overlay) fn apply(self, target: RECT, scale: f32) -> PixelRect {
        let scale = scale.max(0.5);
        let left = (self.left * scale).round() as i32;
        let right = (self.right * scale).round() as i32;
        let top = (self.top * scale).round() as i32;
        let height = (self.height * scale).round().max(12.0) as i32;
        let width = ((target.right - target.left) - left - right).max(32);
        PixelRect {
            x: target.left.saturating_add(left),
            y: target.top.saturating_add(top),
            w: width,
            h: height,
        }
    }

    pub(in crate::tab_overlay) fn consistent_with(self, other: Self) -> bool {
        (self.left - other.left).abs() <= 2.0
            && (self.right - other.right).abs() <= 2.0
            && (self.top - other.top).abs() <= 2.0
            && (self.height - other.height).abs() <= 2.0
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::test_support::rect;
    use super::*;

    #[test]
    fn strip_insets_track_maximize_and_restore_without_stale_rects() {
        let normal = RECT {
            left: 570,
            top: 276,
            right: 1470,
            bottom: 856,
        };
        let maximized = RECT {
            left: -8,
            top: -8,
            right: 1928,
            bottom: 1040,
        };
        let normal_view = rect(578, 278, 884, 38);
        let insets = StripInsets::from_rects(normal_view, normal, 1.0).expect("normal insets");
        assert_eq!(
            insets,
            StripInsets {
                left: 8.0,
                right: 8.0,
                top: 2.0,
                height: 38.0,
            }
        );
        assert_eq!(insets.apply(maximized, 1.0), rect(0, -6, 1920, 38));
        assert_eq!(insets.apply(normal, 1.0), normal_view);

        // A stale width from the opposite maximize state is implausible and
        // must not overwrite the derived rect.
        assert!(StripInsets::from_rects(rect(0, -6, 884, 38), maximized, 1.0).is_none());
        assert!(StripInsets::from_rects(rect(578, 278, 1920, 38), normal, 1.0).is_none());
        // A fresh maximized rect maps back to the same insets.
        let fresh_max =
            StripInsets::from_rects(rect(0, -6, 1920, 38), maximized, 1.0).expect("max insets");
        assert!(insets.consistent_with(fresh_max));
    }
}
