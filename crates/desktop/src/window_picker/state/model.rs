//! Picker candidate selection, scroll and focus model.

use wxp_core::WindowHandle;

use super::super::WindowCandidate;
use super::super::hit_test::PickerFocus;
use super::super::layout::{MAX_VISIBLE_ROWS, PickerLayout, SCROLL_STEP_ROWS};

pub(in crate::window_picker) struct WindowPickerModel {
    candidates: Vec<WindowCandidate>,
    selected: usize,
    scroll: usize,
    pub(super) focus: PickerFocus,
}

impl WindowPickerModel {
    pub(in crate::window_picker) fn new(candidates: Vec<WindowCandidate>) -> Self {
        Self {
            candidates,
            selected: 0,
            scroll: 0,
            focus: PickerFocus::List,
        }
    }

    pub(in crate::window_picker) fn len(&self) -> usize {
        self.candidates.len()
    }

    pub(in crate::window_picker) fn visible_rows(&self) -> usize {
        self.candidates.len().clamp(1, MAX_VISIBLE_ROWS)
    }

    pub(in crate::window_picker) fn max_scroll(&self) -> usize {
        self.candidates.len().saturating_sub(self.visible_rows())
    }

    pub(in crate::window_picker) fn layout(&self) -> PickerLayout {
        PickerLayout::new(self.candidates.len())
    }

    pub(in crate::window_picker) fn selected_index(&self) -> usize {
        self.selected
    }

    pub(in crate::window_picker) fn scroll(&self) -> usize {
        self.scroll
    }

    pub(in crate::window_picker) fn focus(&self) -> PickerFocus {
        self.focus
    }

    pub(in crate::window_picker) fn selected_handle(&self) -> Option<WindowHandle> {
        self.candidates
            .get(self.selected)
            .map(|candidate| candidate.handle)
    }

    pub(in crate::window_picker) fn candidate(&self, index: usize) -> Option<&WindowCandidate> {
        self.candidates.get(index)
    }

    pub(in crate::window_picker) fn select(&mut self, index: usize) {
        if self.candidates.is_empty() {
            return;
        }
        self.selected = index.min(self.candidates.len() - 1);
        self.focus = PickerFocus::List;
        self.ensure_visible();
    }

    pub(in crate::window_picker) fn move_by(&mut self, delta: isize) {
        if self.candidates.is_empty() {
            return;
        }
        let max = self.candidates.len() - 1;
        let next = self.selected as isize + delta;
        self.selected = next.clamp(0, max as isize) as usize;
        self.ensure_visible();
    }

    pub(in crate::window_picker) fn first(&mut self) {
        self.selected = 0;
        self.ensure_visible();
    }

    pub(in crate::window_picker) fn last(&mut self) {
        self.selected = self.candidates.len().saturating_sub(1);
        self.ensure_visible();
    }

    pub(in crate::window_picker) fn page(&mut self, direction: isize) {
        let step = self.visible_rows() as isize;
        self.move_by(direction * step);
    }

    fn scroll_by(&mut self, delta: isize) {
        let next = self.scroll as isize + delta;
        self.scroll = next.clamp(0, self.max_scroll() as isize) as usize;
    }

    /// Scrolls the viewport by mouse wheel delta (multiples of 120 per notch).
    pub(in crate::window_picker) fn wheel(&mut self, delta: i32) {
        if delta == 0 {
            return;
        }
        let notches = delta / 120;
        let rows = if notches == 0 {
            SCROLL_STEP_ROWS
        } else {
            (notches.unsigned_abs() as usize).max(1) * SCROLL_STEP_ROWS
        };
        let direction = if delta > 0 { -1 } else { 1 };
        self.scroll_by(direction * rows as isize);
    }

    pub(in crate::window_picker) fn cycle_focus(&mut self, backwards: bool) {
        self.focus = if backwards {
            self.focus.previous()
        } else {
            self.focus.next()
        };
    }

    fn ensure_visible(&mut self) {
        let visible = self.visible_rows();
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll.saturating_add(visible) {
            self.scroll = self.selected + 1 - visible;
        }
        self.scroll = self.scroll.min(self.max_scroll());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::super::hit_test::PickerHit;
    use super::super::super::test_support::{candidate, handle};

    #[test]
    fn picker_defaults_to_topmost_candidate() {
        let model = WindowPickerModel::new(vec![
            candidate(0x100, "Top", Some(r"C:\Top"), 2, false),
            candidate(0x110, "Second", Some(r"C:\Second"), 1, false),
        ]);
        assert_eq!(model.selected_index(), 0);
        assert_eq!(model.selected_handle(), Some(handle(0x100)));
        assert_eq!(model.focus(), PickerFocus::List);
    }

    #[test]
    fn selection_clamps_pages_and_keeps_it_visible() {
        let candidates = (1..=10)
            .map(|index| {
                candidate(
                    0x100 + index,
                    &format!("Window {index}"),
                    Some(r"C:\Work"),
                    index as usize,
                    false,
                )
            })
            .collect();
        let mut model = WindowPickerModel::new(candidates);
        assert_eq!(model.visible_rows(), MAX_VISIBLE_ROWS);
        assert_eq!(model.max_scroll(), 4);

        model.move_by(-5);
        assert_eq!(model.selected_index(), 0);
        assert_eq!(model.scroll(), 0);

        model.move_by(1);
        assert_eq!(model.selected_index(), 1);

        model.last();
        assert_eq!(model.selected_index(), 9);
        assert_eq!(model.scroll(), 4);

        model.move_by(100);
        assert_eq!(model.selected_index(), 9);
        assert_eq!(model.scroll(), 4);

        model.first();
        assert_eq!(model.selected_index(), 0);
        assert_eq!(model.scroll(), 0);

        model.page(1);
        assert_eq!(model.selected_index(), 6);
        assert_eq!(model.scroll(), 1);

        model.page(1);
        assert_eq!(model.selected_index(), 9);
        assert_eq!(model.scroll(), 4);

        model.page(-1);
        assert_eq!(model.selected_index(), 3);
        assert_eq!(model.scroll(), 3);

        model.select(100);
        assert_eq!(model.selected_index(), 9);
        assert_eq!(model.scroll(), 4);
        assert_eq!(model.focus(), PickerFocus::List);
    }

    #[test]
    fn wheel_scrolls_viewport_without_changing_selection() {
        let candidates = (1..=10)
            .map(|index| candidate(0x100 + index, "Window", None, 1, false))
            .collect();
        let mut model = WindowPickerModel::new(candidates);
        model.select(3);
        assert_eq!(model.scroll(), 0);

        model.wheel(120);
        assert_eq!(model.scroll(), 0);
        model.wheel(-120);
        assert_eq!(model.scroll(), 3);
        assert_eq!(model.selected_index(), 3);

        model.wheel(-120);
        assert_eq!(model.scroll(), 4);
        model.wheel(-240);
        assert_eq!(model.scroll(), 4);

        model.wheel(120);
        assert_eq!(model.scroll(), 1);
        model.wheel(0);
        assert_eq!(model.scroll(), 1);
        assert_eq!(model.selected_index(), 3);
    }

    #[test]
    fn focus_cycles_forward_and_backward_through_controls() {
        let mut model = WindowPickerModel::new(vec![
            candidate(0x100, "A", None, 1, false),
            candidate(0x110, "B", None, 1, false),
        ]);
        assert_eq!(model.focus(), PickerFocus::List);
        model.cycle_focus(false);
        assert_eq!(model.focus(), PickerFocus::Cancel);
        model.cycle_focus(false);
        assert_eq!(model.focus(), PickerFocus::Save);
        model.cycle_focus(false);
        assert_eq!(model.focus(), PickerFocus::List);
        model.cycle_focus(true);
        assert_eq!(model.focus(), PickerFocus::Save);
        model.cycle_focus(true);
        assert_eq!(model.focus(), PickerFocus::Cancel);
        model.cycle_focus(true);
        assert_eq!(model.focus(), PickerFocus::List);
        model.cycle_focus(false);
        model.select(1);
        assert_eq!(model.focus(), PickerFocus::List);
        assert_eq!(model.selected_handle(), Some(handle(0x110)));
    }

    #[test]
    fn hundred_candidates_keep_fixed_viewport_and_scroll_bounds() {
        let candidates: Vec<WindowCandidate> = (0..100)
            .map(|index| {
                candidate(
                    0x1000 + index,
                    &format!("Window {index}"),
                    Some(r"C:\Work"),
                    1,
                    false,
                )
            })
            .collect();
        let mut model = WindowPickerModel::new(candidates);
        let layout = model.layout();
        assert_eq!(layout.visible_rows, MAX_VISIBLE_ROWS);
        assert_eq!(layout.height, PickerLayout::new(MAX_VISIBLE_ROWS).height);
        assert_eq!(model.max_scroll(), 94);

        model.last();
        assert_eq!(model.selected_index(), 99);
        assert_eq!(model.scroll(), 94);
        let last_visual = layout.row_rect(MAX_VISIBLE_ROWS - 1);
        assert_eq!(
            layout.hit_test(
                100,
                94,
                (last_visual.x + 30.0) as i32,
                (last_visual.y + 10.0) as i32,
                1.0
            ),
            Some(PickerHit::Row(99))
        );

        model.first();
        assert_eq!(model.selected_index(), 0);
        assert_eq!(model.scroll(), 0);
        model.wheel(-120);
        assert_eq!(model.scroll(), 3);
        model.wheel(-100_000);
        assert_eq!(model.scroll(), 94);
        model.wheel(100_000);
        assert_eq!(model.scroll(), 0);
    }
}
