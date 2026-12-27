//! Palette DIP metrics and layout math.

pub(super) const WIDTH: f32 = 660.0;
pub(super) const SEARCH_HEIGHT: f32 = 56.0;
pub(super) const ROW_HEIGHT: f32 = 46.0;
pub(super) const FOOTER_HEIGHT: f32 = 34.0;
pub(super) const MAX_ROWS: usize = 8;
pub(super) const PADDING_X: f32 = 20.0;
pub(super) const CORNER_RADIUS: f32 = 10.0;

/// Logical-to-physical layout for the current window size and item count.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Metrics {
    pub(super) search_h: i32,
    pub(super) row_h: i32,
    pub(super) footer_h: i32,
    pub(super) list_top: i32,
    pub(super) rows_visible: usize,
    pub(super) width: i32,
    pub(super) height: i32,
}

impl Metrics {
    pub(super) fn compute(scale: f32, width: i32, items: usize) -> Self {
        let search_h = (SEARCH_HEIGHT * scale).round() as i32;
        let row_h = (ROW_HEIGHT * scale).round() as i32;
        let footer_h = (FOOTER_HEIGHT * scale).round() as i32;
        let rows_visible = items.clamp(1, MAX_ROWS);
        let height = search_h + rows_visible as i32 * row_h + footer_h;
        Self {
            search_h,
            row_h,
            footer_h,
            list_top: search_h,
            rows_visible,
            width,
            height,
        }
    }
}
