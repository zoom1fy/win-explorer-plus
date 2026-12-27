//! Palette row hit testing.

use super::state::Palette;

impl Palette {
    pub fn row_at(&self, x: i32, y: i32) -> Option<usize> {
        let m = self.metrics;
        if x < 0 || x >= m.width || self.items.is_empty() {
            return None;
        }
        let list_bottom = m.list_top + m.rows_visible as i32 * m.row_h;
        if y < m.list_top || y >= list_bottom {
            return None;
        }
        let row = self.scroll + ((y - m.list_top) / m.row_h) as usize;
        (row < self.items.len()).then_some(row)
    }
}
