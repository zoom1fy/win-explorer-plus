//! RGB palette for live tab colors and the default folder icon tint.

use wxp_core::TabColor;

/// Warm folder yellow used when a tab has no custom color.
pub(crate) const DEFAULT_FOLDER_RGB: (f32, f32, f32) = (0.91, 0.72, 0.35);

pub(crate) fn color_rgb(color: TabColor) -> (f32, f32, f32) {
    match color {
        TabColor::Red => (0.95, 0.31, 0.34),
        TabColor::Orange => (0.97, 0.51, 0.16),
        TabColor::Yellow => (0.97, 0.78, 0.25),
        TabColor::Green => (0.24, 0.76, 0.42),
        TabColor::Teal => (0.12, 0.72, 0.77),
        TabColor::Blue => (0.29, 0.55, 0.96),
        TabColor::Purple => (0.61, 0.42, 0.95),
        TabColor::Gray => (0.58, 0.60, 0.64),
    }
}
