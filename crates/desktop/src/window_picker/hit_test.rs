//! Picker focus/hit targets and DIP-aware hit testing.

use super::layout::{CLOSE_RECT, PADDING, PickerLayout, ROW_HEIGHT};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PickerFocus {
    List,
    Cancel,
    Save,
}

impl PickerFocus {
    pub(super) fn next(self) -> Self {
        match self {
            Self::List => Self::Cancel,
            Self::Cancel => Self::Save,
            Self::Save => Self::List,
        }
    }

    pub(super) fn previous(self) -> Self {
        match self {
            Self::List => Self::Save,
            Self::Save => Self::Cancel,
            Self::Cancel => Self::List,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PickerHit {
    Row(usize),
    Cancel,
    Save,
    Close,
}

impl PickerLayout {
    fn row_at(&self, candidate_count: usize, scroll: usize, x: f32, y: f32) -> Option<usize> {
        if candidate_count == 0
            || x < PADDING
            || x >= self.width - PADDING
            || y < self.list_top
            || y >= self.list_top + self.list_height
        {
            return None;
        }
        let offset = y - self.list_top;
        let pitch = Self::pitch();
        let visual = (offset / pitch).floor() as usize;
        let within = offset - visual as f32 * pitch;
        if visual >= self.visible_rows || within >= ROW_HEIGHT {
            return None;
        }
        let index = scroll + visual;
        (index < candidate_count).then_some(index)
    }

    pub(super) fn hit_test(
        &self,
        candidate_count: usize,
        scroll: usize,
        x_px: i32,
        y_px: i32,
        scale: f32,
    ) -> Option<PickerHit> {
        let scale = scale.max(0.5);
        let x = x_px as f32 / scale;
        let y = y_px as f32 / scale;
        if CLOSE_RECT.contains(x, y) {
            return Some(PickerHit::Close);
        }
        if self.cancel.contains(x, y) {
            return Some(PickerHit::Cancel);
        }
        if self.save.contains(x, y) {
            return Some(PickerHit::Save);
        }
        self.row_at(candidate_count, scroll, x, y)
            .map(PickerHit::Row)
    }
}

#[cfg(test)]
mod tests {
    use super::super::layout::{MAX_VISIBLE_ROWS, ROW_GAP};
    use super::*;

    #[test]
    fn layout_shrinks_rows_when_scrolled_and_hit_tests_rows_across_dpi() {
        let layout = PickerLayout::new(10);
        assert_eq!(layout.visible_rows, MAX_VISIBLE_ROWS);
        let first = layout.row_rect(0);
        let second = layout.row_rect(1);
        let row0_y = first.y + 10.0;
        let row1_y = second.y + 10.0;
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            let at = |x: f32, y: f32, scroll: usize| {
                layout.hit_test(
                    10,
                    scroll,
                    (x * scale).round() as i32,
                    (y * scale).round() as i32,
                    scale,
                )
            };
            assert_eq!(at(first.x + 30.0, row0_y, 0), Some(PickerHit::Row(0)));
            assert_eq!(at(second.x + 30.0, row1_y, 0), Some(PickerHit::Row(1)));
            // Gap between rows is not clickable.
            assert_eq!(
                at(first.x + 30.0, first.y + ROW_HEIGHT + ROW_GAP / 2.0, 0),
                None
            );
            // Scrolling shifts the visual rows to later candidates.
            assert_eq!(at(first.x + 30.0, row0_y, 2), Some(PickerHit::Row(2)));
            assert_eq!(at(first.x + 30.0, row0_y, 9), Some(PickerHit::Row(9)));
            // Outside the list and card.
            assert_eq!(at(5.0, 5.0, 0), None);
            assert_eq!(at(first.x - 5.0, row0_y, 0), None);
            // Buttons and close.
            assert_eq!(
                at(layout.cancel.x + 10.0, layout.cancel.y + 10.0, 0),
                Some(PickerHit::Cancel)
            );
            assert_eq!(
                at(layout.save.x + 10.0, layout.save.y + 10.0, 0),
                Some(PickerHit::Save)
            );
            assert_eq!(
                at(CLOSE_RECT.x + 5.0, CLOSE_RECT.y + 5.0, 0),
                Some(PickerHit::Close)
            );
        }
        // Last visual row maps to the scrolled candidate index.
        let last_visual = layout.visible_rows - 1;
        let last_row = layout.row_rect(last_visual);
        assert_eq!(
            layout.hit_test(
                10,
                4,
                ((last_row.x + 30.0) * 1.0) as i32,
                ((last_row.y + 10.0) * 1.0) as i32,
                1.0
            ),
            Some(PickerHit::Row(4 + last_visual))
        );
        // A scroll offset past the candidate count yields no row.
        assert_eq!(
            layout.hit_test(10, 10, (first.x + 30.0) as i32, (row0_y) as i32, 1.0),
            None
        );
    }
}
