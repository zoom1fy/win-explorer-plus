//! Picker DIP metrics, layout geometry, and rectangles.

pub(super) const WIDTH: f32 = 540.0;
pub(super) const PADDING: f32 = 24.0;
pub(super) const TITLE_TOP: f32 = 16.0;
pub(super) const SUBTITLE_TOP: f32 = 44.0;
const LIST_TOP: f32 = 76.0;
pub(super) const ROW_HEIGHT: f32 = 56.0;
pub(super) const ROW_GAP: f32 = 4.0;
pub(super) const ROW_PADDING_X: f32 = 14.0;
pub(super) const MAX_VISIBLE_ROWS: usize = 6;
pub(super) const SCROLL_STEP_ROWS: usize = 3;
const BUTTONS_GAP: f32 = 20.0;
const BUTTON_WIDTH: f32 = 104.0;
const BUTTON_HEIGHT: f32 = 36.0;
const BUTTON_GAP: f32 = 10.0;
const BOTTOM_PADDING: f32 = 24.0;
pub(super) const TOPMOST_TAG_WIDTH: f32 = 72.0;
pub(super) const TOPMOST_TAG_HEIGHT: f32 = 22.0;
pub(super) const CLOSE_RECT: RectF = RectF {
    x: WIDTH - PADDING - 32.0,
    y: 12.0,
    w: 32.0,
    h: 32.0,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct RectF {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) w: f32,
    pub(super) h: f32,
}

impl RectF {
    pub(super) fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// Logical (DIP) layout of the picker for a given number of candidates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PickerLayout {
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) list_top: f32,
    pub(super) list_height: f32,
    pub(super) visible_rows: usize,
    pub(super) cancel: RectF,
    pub(super) save: RectF,
}

impl PickerLayout {
    pub(super) fn new(candidate_count: usize) -> Self {
        let visible_rows = candidate_count.clamp(1, MAX_VISIBLE_ROWS);
        let list_height =
            visible_rows as f32 * ROW_HEIGHT + visible_rows.saturating_sub(1) as f32 * ROW_GAP;
        let buttons_top = LIST_TOP + list_height + BUTTONS_GAP;
        let height = buttons_top + BUTTON_HEIGHT + BOTTOM_PADDING;
        let save = RectF {
            x: WIDTH - PADDING - BUTTON_WIDTH,
            y: buttons_top,
            w: BUTTON_WIDTH,
            h: BUTTON_HEIGHT,
        };
        let cancel = RectF {
            x: save.x - BUTTON_GAP - BUTTON_WIDTH,
            y: buttons_top,
            w: BUTTON_WIDTH,
            h: BUTTON_HEIGHT,
        };
        Self {
            width: WIDTH,
            height,
            list_top: LIST_TOP,
            list_height,
            visible_rows,
            cancel,
            save,
        }
    }

    pub(super) fn pitch() -> f32 {
        ROW_HEIGHT + ROW_GAP
    }

    pub(super) fn row_rect(&self, visual_row: usize) -> RectF {
        RectF {
            x: PADDING,
            y: self.list_top + visual_row as f32 * Self::pitch(),
            w: self.width - PADDING * 2.0,
            h: ROW_HEIGHT,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_grows_with_visible_rows_and_handles_empty_lists() {
        let two = PickerLayout::new(2);
        assert_eq!(two.visible_rows, 2);
        assert!(two.height < PickerLayout::new(MAX_VISIBLE_ROWS).height);
        let many = PickerLayout::new(20);
        assert_eq!(many.visible_rows, MAX_VISIBLE_ROWS);
        let empty = PickerLayout::new(0);
        assert_eq!(empty.visible_rows, 1);
        assert_eq!(empty.hit_test(0, 0, 100, 90, 1.0), None);
    }
}
