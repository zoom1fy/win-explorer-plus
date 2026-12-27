//! Palette result rows and scrollbar painting.

use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget;

use crate::location_text::display_location;
use crate::tab_colors::color_rgb;
use crate::tab_index::PaletteItem;

use super::super::layout::PADDING_X;
use super::super::state::Palette;
use super::theme::{PaletteBrushes, draw_text, rounded_rect};
use super::{EMPTY_COMMANDS, EMPTY_PRESET_RENAME, EMPTY_TABS, Formats};

impl Palette {
    pub(super) fn draw_results(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &PaletteBrushes,
        width: f32,
    ) {
        let scale = self.scale;
        let m = self.metrics;
        let pad = PADDING_X * scale;
        let row_h = m.row_h as f32;
        let list_top = m.list_top as f32;
        let editing = self.edit.is_some();
        let preset_rename = self.is_editing_preset();
        let command_mode = !editing && self.query.starts_with('>');
        if self.items.is_empty() {
            let message = if preset_rename {
                EMPTY_PRESET_RENAME
            } else if command_mode {
                EMPTY_COMMANDS
            } else {
                EMPTY_TABS
            };
            let empty_rect = D2D_RECT_F {
                left: pad + 8.0 * scale,
                top: list_top,
                right: width - pad,
                bottom: list_top + row_h,
            };
            draw_text(
                target,
                message,
                &formats.empty,
                &empty_rect,
                &brushes.placeholder,
            );
        } else {
            let end = (self.scroll + m.rows_visible).min(self.items.len());
            for index in self.scroll..end {
                let slot = (index - self.scroll) as f32;
                let top = list_top + slot * row_h;
                self.draw_row(target, formats, brushes, width, index, top);
            }
        }
        self.draw_scrollbar(target, brushes, width);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_row(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &PaletteBrushes,
        width: f32,
        index: usize,
        top: f32,
    ) {
        let scale = self.scale;
        let m = self.metrics;
        let pad = PADDING_X * scale;
        let row_h = m.row_h as f32;
        let selected = index == self.selected;
        if selected {
            let highlight = rounded_rect(
                8.0 * scale,
                top + 3.0 * scale,
                width - 8.0 * scale,
                top + row_h - 3.0 * scale,
                6.0 * scale,
            );
            let bar = rounded_rect(
                14.0 * scale,
                top + 13.0 * scale,
                17.0 * scale,
                top + row_h - 13.0 * scale,
                1.5 * scale,
            );
            // SAFETY: draws selection background and accent bar.
            unsafe {
                target.FillRoundedRectangle(&highlight, &brushes.selection);
                target.FillRoundedRectangle(&bar, &brushes.accent);
            }
        }
        match &self.items[index] {
            PaletteItem::Tab(tab) => self.draw_tab_row(target, formats, brushes, width, top, tab),
            PaletteItem::Command(command) => {
                let command_rect = D2D_RECT_F {
                    left: 28.0 * scale,
                    top: top + 3.0 * scale,
                    right: width - pad,
                    bottom: top + row_h - 3.0 * scale,
                };
                draw_text(
                    target,
                    &command.label,
                    &formats.title,
                    &command_rect,
                    &brushes.text,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_tab_row(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &PaletteBrushes,
        width: f32,
        top: f32,
        tab: &crate::tab_index::TabEntry,
    ) {
        let scale = self.scale;
        let m = self.metrics;
        let pad = PADDING_X * scale;
        let row_h = m.row_h as f32;
        let left = 28.0 * scale;
        let right = width - pad - 29.0 * scale;
        let location_text = display_location(&tab.location);
        let combined;
        let secondary: &str = if tab.alias.is_some() {
            match location_text.as_deref() {
                Some(location) => {
                    combined = format!("{}  ·  {}", tab.title, location);
                    &combined
                }
                None => tab.title.as_str(),
            }
        } else {
            location_text.as_deref().unwrap_or("")
        };
        let title_top = if secondary.is_empty() {
            top + ((row_h - 20.0 * scale) / 2.0).max(0.0)
        } else {
            top + 3.0 * scale
        };
        let title_rect = D2D_RECT_F {
            left,
            top: title_top,
            right,
            bottom: title_top + 20.0 * scale,
        };
        draw_text(
            target,
            tab.display_title(),
            &formats.title,
            &title_rect,
            &brushes.text,
        );
        if !secondary.is_empty() {
            let path_rect = D2D_RECT_F {
                left,
                top: top + 22.0 * scale,
                right,
                bottom: top + row_h - 3.0 * scale,
            };
            draw_text(
                target,
                secondary,
                &formats.path,
                &path_rect,
                &brushes.secondary,
            );
        }
        if let Some(color) = tab.color {
            let (red, green, blue) = color_rgb(color);
            let swatch_color = windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
                r: red,
                g: green,
                b: blue,
                a: 1.0,
            };
            let swatch = rounded_rect(
                width - pad - 23.0 * scale,
                top + row_h / 2.0 - 5.0 * scale,
                width - pad - 13.0 * scale,
                top + row_h / 2.0 + 5.0 * scale,
                2.5 * scale,
            );
            // SAFETY: recolors our private brush and fills the swatch.
            unsafe {
                brushes.color.SetColor(&swatch_color);
                brushes.color.SetOpacity(1.0);
                target.FillRoundedRectangle(&swatch, &brushes.color);
            }
        }
        if tab.active {
            let dot = rounded_rect(
                width - pad - 8.0 * scale,
                top + row_h / 2.0 - 3.0 * scale,
                width - pad - 2.0 * scale,
                top + row_h / 2.0 + 3.0 * scale,
                3.0 * scale,
            );
            // SAFETY: marks the currently active tab with an accent dot.
            unsafe {
                target.FillRoundedRectangle(&dot, &brushes.accent);
            }
        }
    }

    fn draw_scrollbar(&self, target: &ID2D1HwndRenderTarget, brushes: &PaletteBrushes, width: f32) {
        let scale = self.scale;
        let m = self.metrics;
        if self.items.len() > m.rows_visible {
            let row_h = m.row_h as f32;
            let list_top = m.list_top as f32;
            let list_height = m.rows_visible as f32 * row_h;
            let track_left = width - 5.0 * scale;
            let track_right = width - 2.0 * scale;
            let track_top = list_top + 6.0 * scale;
            let track_bottom = list_top + list_height - 6.0 * scale;
            let track_height = (track_bottom - track_top).max(1.0);
            let track = rounded_rect(
                track_left,
                track_top,
                track_right,
                track_bottom,
                1.5 * scale,
            );
            let thumb_height = (track_height * m.rows_visible as f32 / self.items.len() as f32)
                .max((22.0 * scale).min(track_height))
                .min(track_height);
            let max_scroll = self.items.len().saturating_sub(m.rows_visible);
            let fraction = if max_scroll == 0 {
                0.0
            } else {
                self.scroll as f32 / max_scroll as f32
            };
            let thumb_top = track_top + (track_height - thumb_height) * fraction;
            let thumb = rounded_rect(
                track_left,
                thumb_top,
                track_right,
                thumb_top + thumb_height,
                1.5 * scale,
            );
            // SAFETY: draws the scrollbar track and thumb into our render target.
            unsafe {
                target.FillRoundedRectangle(&track, &brushes.scroll_track);
                target.FillRoundedRectangle(&thumb, &brushes.scroll_thumb);
            }
        }
    }
}
