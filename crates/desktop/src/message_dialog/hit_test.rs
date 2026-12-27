//! Dialog focus targets and DIP-aware hit testing.

use super::layout::{CLOSE_RECT, DialogLayout};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Focus {
    Primary,
    Secondary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hit {
    Primary,
    Secondary,
    Close,
}

pub(super) fn hit_test(layout: &DialogLayout, x: i32, y: i32, scale: f32) -> Option<Hit> {
    let scale = scale.max(0.5);
    let px = x as f32 / scale;
    let py = y as f32 / scale;
    if CLOSE_RECT.contains(px, py) {
        return Some(Hit::Close);
    }
    if layout.primary.contains(px, py) {
        return Some(Hit::Primary);
    }
    if layout
        .secondary
        .is_some_and(|secondary| secondary.contains(px, py))
    {
        return Some(Hit::Secondary);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_test_matches_buttons_close_and_empty_area_across_dpi() {
        let layout = DialogLayout::for_message(18.0, true);
        let secondary = layout.secondary.expect("secondary");
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            let at = |x: f32, y: f32| {
                hit_test(
                    &layout,
                    (x * scale).round() as i32,
                    (y * scale).round() as i32,
                    scale,
                )
            };
            assert_eq!(
                at(layout.primary.x + 10.0, layout.primary.y + 10.0),
                Some(Hit::Primary)
            );
            assert_eq!(
                at(secondary.x + 10.0, secondary.y + 10.0),
                Some(Hit::Secondary)
            );
            assert_eq!(at(CLOSE_RECT.x + 5.0, CLOSE_RECT.y + 5.0), Some(Hit::Close));
            assert_eq!(at(10.0, 10.0), None);
        }
    }
}
