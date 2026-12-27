//! Adaptive tab-strip width allocation, scrolling and control placement.

use crate::tab_index::TabEntry;

use super::{
    FloatRect, PLUS_SIZE_DIP, SCROLL_BUTTON_SIZE_DIP, STRIP_ITEM_GAP_DIP, STRIP_SIDE_PADDING_DIP,
    STRIP_VERTICAL_INSET_DIP, StripPlan, TAB_CHROME_DIP, TAB_FIT_MIN_DIP, TAB_NATURAL_MAX_DIP,
    TAB_NATURAL_MIN_DIP, TAB_OVERFLOW_MAX_DIP, TAB_OVERFLOW_MIN_DIP, TAB_TEXT_CHAR_DIP,
};

pub(in crate::tab_overlay) fn natural_tab_width(title: &str, scale: f32) -> f32 {
    let chars = title.chars().count() as f32;
    let width = (TAB_CHROME_DIP + chars * TAB_TEXT_CHAR_DIP) * scale;
    width.clamp(TAB_NATURAL_MIN_DIP * scale, TAB_NATURAL_MAX_DIP * scale)
}

/// Lays the tabs out in the overlay's local coordinate space. Up to the fit
/// threshold the tabs shrink proportionally so all of them stay visible; with
/// more tabs the strip switches to compact tabs with horizontal scrolling and
/// dedicated chevron buttons. The "+" button sits right after the last tab
/// when everything fits, and is pinned to the right in overflow mode.
pub(in crate::tab_overlay) fn plan_strip(
    tabs: &[TabEntry],
    view_w: i32,
    view_h: i32,
    scale: f32,
    scroll_pos: f32,
    reveal_active: bool,
) -> StripPlan {
    let view_w = view_w.max(1) as f32;
    let view_h = view_h.max(1) as f32;
    let scale = scale.max(0.5);
    let left = STRIP_SIDE_PADDING_DIP * scale;
    let right = STRIP_SIDE_PADDING_DIP * scale;
    let gap = STRIP_ITEM_GAP_DIP * scale;
    let inset = (STRIP_VERTICAL_INSET_DIP * scale).min(view_h * 0.25);
    let tab_h = (view_h - inset * 2.0).max(1.0);
    let tab_y = (view_h - tab_h) / 2.0;
    let plus_w = (PLUS_SIZE_DIP * scale).min((view_h - 4.0 * scale).max(8.0));
    let plus_y = (view_h - plus_w) / 2.0;
    let plus_right_x = (view_w - right - plus_w).max(left);

    let count = tabs.len();
    if count == 0 {
        return StripPlan {
            tabs: Vec::new(),
            plus: FloatRect {
                x: left,
                y: plus_y,
                w: plus_w,
                h: plus_w,
            },
            scroll_left: None,
            scroll_right: None,
            overflow: false,
            scroll_pos: 0.0,
            max_scroll: 0.0,
            tabs_clip_right: view_w,
        };
    }

    let natural: Vec<f32> = tabs
        .iter()
        .map(|tab| natural_tab_width(tab.display_title(), scale))
        .collect();
    let gaps = gap * (count.saturating_sub(1)) as f32;
    let total_natural = natural.iter().sum::<f32>() + gaps;
    let fits_natural = left + total_natural + gap + plus_w + right <= view_w;

    let mut widths = Vec::with_capacity(count);
    let mut overflow = false;
    if fits_natural {
        widths.extend_from_slice(&natural);
    } else {
        let available_tabs = (view_w - left - right - plus_w - gap - gap).max(0.0);
        let target_w = ((available_tabs - gaps) / count as f32).max(0.0);
        let fit_min = TAB_FIT_MIN_DIP * scale;
        if target_w >= fit_min {
            widths.extend(natural.iter().map(|width| width.min(target_w)));
        } else {
            overflow = true;
            let compact_min = TAB_OVERFLOW_MIN_DIP * scale;
            let compact_max = TAB_OVERFLOW_MAX_DIP * scale;
            widths.extend(
                natural
                    .iter()
                    .map(|width| width.clamp(compact_min, compact_max)),
            );
        }
    }

    let total_tabs = widths.iter().sum::<f32>() + gaps;
    let (plus, scroll_left, scroll_right, clip_right, viewport_left, viewport_w) = if overflow {
        let button = (SCROLL_BUTTON_SIZE_DIP * scale).min(tab_h);
        let button_y = (view_h - button) / 2.0;
        let plus_x = plus_right_x;
        let right_x = plus_x - gap - button;
        let left_x = right_x - gap - button;
        let clip_right = (left_x - gap).max(left + 1.0);
        let scroll_left = FloatRect {
            x: left_x,
            y: button_y,
            w: button,
            h: button,
        };
        let scroll_right = FloatRect {
            x: right_x,
            y: button_y,
            w: button,
            h: button,
        };
        (
            FloatRect {
                x: plus_x,
                y: plus_y,
                w: plus_w,
                h: plus_w,
            },
            Some(scroll_left),
            Some(scroll_right),
            clip_right,
            left,
            (clip_right - left).max(1.0),
        )
    } else {
        let plus_x = (left + total_tabs + gap).min(plus_right_x).max(left);
        (
            FloatRect {
                x: plus_x,
                y: plus_y,
                w: plus_w,
                h: plus_w,
            },
            None,
            None,
            view_w,
            left,
            (view_w - left).max(1.0),
        )
    };

    let max_scroll = if overflow {
        (total_tabs - viewport_w).max(0.0)
    } else {
        0.0
    };
    let mut scroll = scroll_pos.clamp(0.0, max_scroll);
    if overflow && reveal_active {
        if let Some(active_index) = tabs.iter().position(|tab| tab.active) {
            let mut start = 0.0;
            for (index, width) in widths.iter().enumerate() {
                if index == active_index {
                    let end = start + *width;
                    if start - scroll < 0.0 {
                        scroll = start;
                    } else if end - scroll > viewport_w {
                        scroll = end - viewport_w;
                    }
                    break;
                }
                start += *width + gap;
            }
            scroll = scroll.clamp(0.0, max_scroll);
        }
    }

    let mut rects = Vec::with_capacity(count);
    let mut cursor = 0.0;
    for width in &widths {
        let x = if overflow {
            viewport_left + cursor - scroll
        } else {
            left + cursor
        };
        rects.push(FloatRect {
            x,
            y: tab_y,
            w: *width,
            h: tab_h,
        });
        cursor += *width + gap;
    }

    StripPlan {
        tabs: rects,
        plus,
        scroll_left,
        scroll_right,
        overflow,
        scroll_pos: scroll,
        max_scroll,
        tabs_clip_right: clip_right,
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::test_support::tabs;
    use super::*;

    #[test]
    fn plus_button_follows_tabs_and_shifts_left_after_close() {
        let three = plan_strip(&tabs(3, 0), 764, 38, 1.0, 0.0, true);
        let two = plan_strip(&tabs(2, 0), 764, 38, 1.0, 0.0, true);
        assert!(!three.overflow);
        assert!(!two.overflow);
        let last_three = three.tabs[2];
        assert!((three.plus.x - (last_three.right() + STRIP_ITEM_GAP_DIP)).abs() < 0.05);
        let last_two = two.tabs[1];
        assert!(two.plus.x < three.plus.x);
        assert!((two.plus.x - (last_two.right() + STRIP_ITEM_GAP_DIP)).abs() < 0.05);
    }

    #[test]
    fn many_tabs_fit_then_switch_to_scrollable_compact_strip() {
        // Six long tabs shrink proportionally but stay fully visible.
        let six = plan_strip(&tabs(6, 5), 764, 38, 1.0, 0.0, true);
        assert!(!six.overflow);
        assert_eq!(six.tabs.len(), 6);
        assert!(six.scroll_left.is_none());
        for pair in six.tabs.windows(2) {
            assert!(pair[1].x >= pair[0].right());
        }
        assert!(six.plus.x > six.tabs[5].right() - 0.01);
        assert!(six.tabs[5].w >= TAB_FIT_MIN_DIP);

        // Twenty tabs overflow: pinned "+", chevrons, active tab revealed.
        let twenty = plan_strip(&tabs(20, 18), 764, 38, 1.0, 0.0, true);
        assert!(twenty.overflow);
        assert!(twenty.scroll_left.is_some());
        assert!(twenty.scroll_right.is_some());
        assert!(twenty.scroll_pos > 0.0);
        assert_eq!(
            twenty.plus.x.round() as i32,
            764 - STRIP_SIDE_PADDING_DIP as i32 - PLUS_SIZE_DIP as i32
        );
        let active = twenty.tabs[18];
        assert!(active.x >= STRIP_SIDE_PADDING_DIP);
        assert!(active.right() <= twenty.tabs_clip_right + 0.05);
        assert!(
            twenty
                .tabs
                .iter()
                .all(|tab| { tab.w >= TAB_OVERFLOW_MIN_DIP && tab.w <= TAB_OVERFLOW_MAX_DIP })
        );
    }

    #[test]
    fn scroll_pos_is_clamped_and_manual_scroll_does_not_snap_to_active() {
        let tabs = tabs(20, 2);
        let start = plan_strip(&tabs, 764, 38, 1.0, 0.0, true);
        assert_eq!(start.scroll_pos, 0.0);
        let scrolled = plan_strip(&tabs, 764, 38, 1.0, 10_000.0, false);
        assert!((scrolled.scroll_pos - scrolled.max_scroll).abs() < 0.01);
        let clamped = plan_strip(&tabs, 764, 38, 1.0, -50.0, false);
        assert_eq!(clamped.scroll_pos, 0.0);
    }
}
