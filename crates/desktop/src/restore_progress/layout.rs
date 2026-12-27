//! Toast DIP metrics, work area, and placement geometry.

pub(super) const WIDTH_DIP: f32 = 360.0;
pub(super) const HEIGHT_DIP: f32 = 92.0;
pub(super) const MARGIN_DIP: f32 = 24.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct WorkArea {
    pub(super) left: i32,
    pub(super) top: i32,
    pub(super) right: i32,
    pub(super) bottom: i32,
}

/// Places a `width x height` toast in the bottom-right of `work`, `margin`
/// pixels from the edges, clamped so it always stays inside `work` even when
/// the work area is smaller than the toast.
pub(super) fn place_toast(work: WorkArea, width: i32, height: i32, margin: i32) -> (i32, i32) {
    let width = width.max(1);
    let height = height.max(1);
    let margin = margin.max(0);
    let max_x = (work.right - width).max(work.left);
    let max_y = (work.bottom - height).max(work.top);
    let x = (work.right - width - margin).clamp(work.left, max_x);
    let y = (work.bottom - height - margin).clamp(work.top, max_y);
    (x, y)
}

#[derive(Clone, Copy, Debug)]
pub(super) struct RectF {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) w: f32,
    pub(super) h: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_placement_is_bottom_right_with_margin() {
        let work = WorkArea {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert_eq!(place_toast(work, 360, 92, 24), (1536, 924));
        let shifted = WorkArea {
            left: -1280,
            top: -100,
            right: 0,
            bottom: 900,
        };
        assert_eq!(place_toast(shifted, 360, 92, 24), (-384, 784));
    }

    #[test]
    fn toast_placement_clamps_to_small_work_area() {
        let work = WorkArea {
            left: 10,
            top: 20,
            right: 210,
            bottom: 100,
        };
        let (x, y) = place_toast(work, 360, 92, 24);
        assert_eq!((x, y), (10, 20));
        let narrow = WorkArea {
            left: 0,
            top: 0,
            right: 100,
            bottom: 500,
        };
        let (x, y) = place_toast(narrow, 360, 92, 90);
        assert_eq!(x, 0);
        assert_eq!(y, 500 - 92 - 90);
    }
}
