//! Overlay DIP metrics, layout geometry and pure animation math.

mod insets;
mod strip;

use wxp_core::PixelRect;

pub(super) use self::insets::StripInsets;
pub(super) use self::strip::{natural_tab_width, plan_strip};

/// Width reserved on the right for the native minimize/maximize/close buttons
/// (three 46 DIP caption buttons plus a small margin), scaled per monitor.
pub(super) const CAPTION_BUTTONS_DIP: f32 = 140.0;

// Adaptive tab-strip metrics, in DIPs.
pub(super) const STRIP_SIDE_PADDING_DIP: f32 = 4.0;
pub(super) const STRIP_ITEM_GAP_DIP: f32 = 3.0;
pub(super) const STRIP_VERTICAL_INSET_DIP: f32 = 2.0;
pub(super) const TAB_NATURAL_MIN_DIP: f32 = 104.0;
pub(super) const TAB_NATURAL_MAX_DIP: f32 = 208.0;
pub(super) const TAB_FIT_MIN_DIP: f32 = 84.0;
pub(super) const TAB_OVERFLOW_MIN_DIP: f32 = 96.0;
pub(super) const TAB_OVERFLOW_MAX_DIP: f32 = 132.0;
pub(super) const TAB_TEXT_CHAR_DIP: f32 = 7.1;
pub(super) const TAB_CHROME_DIP: f32 = 58.0;
pub(super) const PLUS_SIZE_DIP: f32 = 28.0;
pub(super) const SCROLL_BUTTON_SIZE_DIP: f32 = 24.0;
pub(super) const CLOSE_SIZE_DIP: f32 = 22.0;
pub(super) const SCROLL_BUTTON_STEP_DIP: f32 = 180.0;
pub(super) const WHEEL_STEP_DIP: f32 = 120.0;

pub(super) const EDITOR_MIN_WIDTH_DIP: f32 = 148.0;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct StripPlan {
    pub(super) tabs: Vec<FloatRect>,
    pub(super) plus: FloatRect,
    pub(super) scroll_left: Option<FloatRect>,
    pub(super) scroll_right: Option<FloatRect>,
    pub(super) overflow: bool,
    pub(super) scroll_pos: f32,
    pub(super) max_scroll: f32,
    pub(super) tabs_clip_right: f32,
}

pub(super) fn overlay_bounds(tab_view: PixelRect, scale: f32) -> PixelRect {
    let reserve = ((CAPTION_BUTTONS_DIP * scale).round() as i32).min((tab_view.w - 1).max(0));
    let width = (tab_view.w - reserve).max(1);
    PixelRect {
        x: tab_view.x,
        y: tab_view.y,
        w: width,
        h: tab_view.h,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct FloatRect {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) w: f32,
    pub(super) h: f32,
}

impl FloatRect {
    pub(super) fn right(self) -> f32 {
        self.x + self.w
    }

    pub(super) fn bottom(self) -> f32 {
        self.y + self.h
    }

    pub(super) fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// Computes the screen rectangle of the inline alias editor from the overlay's
/// placed rectangle and the tab's current bounds. The editor always stays
/// inside the strip horizontally and is at least `EDITOR_MIN_WIDTH_DIP` wide.
pub(super) fn editor_rect(placed: PixelRect, tab: FloatRect, scale: f32) -> PixelRect {
    let scale = scale.max(0.5);
    let min_width = (EDITOR_MIN_WIDTH_DIP * scale).round() as i32;
    let max_width = placed.w.max(1);
    let width = (tab.w.round() as i32).max(min_width).min(max_width);
    let tab_x = placed.x.saturating_add(tab.x.round() as i32);
    let right_limit = placed.x.saturating_add(placed.w);
    let x = tab_x.min(right_limit.saturating_sub(width)).max(placed.x);
    PixelRect {
        x,
        y: placed.y,
        w: width,
        h: placed.h.max(1),
    }
}

pub(super) fn approach_f32(value: &mut f32, target: f32, factor: f32) -> bool {
    const EPSILON: f32 = 0.015;
    if (*value - target).abs() <= EPSILON {
        let moved = *value != target;
        *value = target;
        return moved;
    }
    *value = target + (*value - target) * (1.0 - factor.clamp(0.0, 1.0));
    true
}

pub(super) fn mix_color(
    from: (f32, f32, f32),
    to: (f32, f32, f32),
    factor: f32,
) -> (f32, f32, f32) {
    let factor = factor.clamp(0.0, 1.0);
    (
        from.0 + (to.0 - from.0) * factor,
        from.1 + (to.1 - from.1) * factor,
        from.2 + (to.2 - from.2) * factor,
    )
}

#[cfg(test)]
mod tests {
    use super::super::test_support::rect;
    use super::*;

    #[test]
    fn overlay_bounds_reserves_caption_buttons() {
        let view = rect(100, 50, 900, 40);
        assert_eq!(overlay_bounds(view, 1.0), rect(100, 50, 760, 40));
        assert_eq!(overlay_bounds(view, 1.5), rect(100, 50, 690, 40));
        // A very narrow strip never produces a zero/negative width.
        assert_eq!(overlay_bounds(rect(0, 0, 80, 30), 1.0).w, 1);
    }

    #[test]
    fn approach_snaps_and_reports_movement() {
        let mut value = 0.0;
        assert!(approach_f32(&mut value, 100.0, 0.2));
        assert!(value > 0.0 && value < 100.0);
        let mut near = 100.0 - 0.001;
        assert!(approach_f32(&mut near, 100.0, 0.2));
        assert_eq!(near, 100.0);
        assert!(!approach_f32(&mut near, 100.0, 0.2));
    }

    #[test]
    fn editor_rect_tracks_tab_bounds_and_dpi_scale() {
        let placed = rect(100, 50, 760, 38);
        let tab = FloatRect {
            x: 4.0,
            y: 2.0,
            w: 110.0,
            h: 34.0,
        };
        let normal = editor_rect(placed, tab, 1.0);
        assert_eq!(normal, rect(104, 50, 148, 38));

        let scaled = editor_rect(placed, tab, 1.5);
        assert_eq!(scaled.w, 222);
        assert_eq!(scaled.h, 38);

        let wide = FloatRect {
            x: 10.0,
            y: 2.0,
            w: 200.0,
            h: 34.0,
        };
        assert_eq!(editor_rect(placed, wide, 1.0).w, 200);

        let edge = FloatRect {
            x: 700.0,
            y: 2.0,
            w: 56.0,
            h: 34.0,
        };
        let clamped = editor_rect(placed, edge, 1.0);
        assert_eq!(clamped.x + clamped.w, placed.x + placed.w);
        assert_eq!(clamped.x, placed.x + placed.w - clamped.w);
    }
}
