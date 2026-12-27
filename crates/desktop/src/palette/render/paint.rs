//! Palette chrome painting: border, search field and footer.

use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{ID2D1HwndRenderTarget, ID2D1StrokeStyle};

use super::super::layout::{CORNER_RADIUS, PADDING_X};
use super::super::state::Palette;
use super::theme::{PaletteBrushes, draw_text, rounded_rect};
use super::{Formats, HINT_ALIAS, HINT_COMMANDS, HINT_PRESET_RENAME, HINT_PRESETS, HINT_TABS};
use super::{PLACEHOLDER_ALIAS, PLACEHOLDER_PRESET_NAME, PLACEHOLDER_TABS};

impl Palette {
    pub(super) fn draw(&self, target: &ID2D1HwndRenderTarget) -> windows::core::Result<()> {
        let Some(formats) = &self.formats else {
            return Ok(());
        };
        let Some(brushes) = &self.brushes else {
            return Ok(());
        };
        let width = self.metrics.width as f32;
        let height = self.metrics.height as f32;
        self.draw_border(target, brushes, width, height);
        self.draw_search(target, formats, brushes, width);
        self.draw_results(target, formats, brushes, width);
        self.draw_footer(target, formats, brushes, width, height);
        Ok(())
    }

    fn draw_border(
        &self,
        target: &ID2D1HwndRenderTarget,
        brushes: &PaletteBrushes,
        width: f32,
        height: f32,
    ) {
        let scale = self.scale;
        let border = rounded_rect(0.5, 0.5, width - 0.5, height - 0.5, CORNER_RADIUS * scale);
        // SAFETY: all resources live during the call.
        unsafe {
            target.DrawRoundedRectangle(&border, &brushes.border, 1.0, None::<&ID2D1StrokeStyle>);
        }
    }

    fn draw_search(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &PaletteBrushes,
        width: f32,
    ) {
        let scale = self.scale;
        let m = self.metrics;
        let pad = PADDING_X * scale;
        let search_h = m.search_h as f32;
        let query_rect = D2D_RECT_F {
            left: pad,
            top: 0.0,
            right: width - pad,
            bottom: search_h,
        };
        let editing = self.edit.is_some();
        let preset_rename = self.is_editing_preset();
        let query_text_width = if self.query.is_empty() {
            0.0
        } else {
            self.measure_text_width(&self.query, &formats.query)
        };
        // Keep the caret visible by showing the tail of a very long query.
        let query_overflow =
            (query_text_width - (query_rect.right - query_rect.left - 3.0 * scale)).max(0.0);
        let mut query_draw_rect = query_rect;
        query_draw_rect.left -= query_overflow;
        if self.query.is_empty() {
            let placeholder = if preset_rename {
                PLACEHOLDER_PRESET_NAME
            } else if editing {
                PLACEHOLDER_ALIAS
            } else {
                PLACEHOLDER_TABS
            };
            draw_text(
                target,
                placeholder,
                &formats.query,
                &query_rect,
                &brushes.placeholder,
            );
        } else {
            draw_text(
                target,
                &self.query,
                &formats.query,
                &query_draw_rect,
                &brushes.text,
            );
        }
        if self.caret_visible {
            let caret_x = (pad + query_text_width).min(width - pad - 2.0 * scale);
            let caret_height = 24.0 * scale;
            let caret_top = (search_h - caret_height) / 2.0;
            // SAFETY: draws a thin caret rectangle into our render target.
            unsafe {
                target.FillRectangle(
                    &D2D_RECT_F {
                        left: caret_x,
                        top: caret_top,
                        right: caret_x + 1.5 * scale,
                        bottom: caret_top + caret_height,
                    },
                    &brushes.text,
                );
            }
        }
        // SAFETY: draws the separator or the accent underline while editing an
        // alias (independent of caret blink).
        unsafe {
            if editing {
                target.FillRectangle(
                    &D2D_RECT_F {
                        left: pad,
                        top: search_h - 2.0 * scale,
                        right: width - pad,
                        bottom: search_h,
                    },
                    &brushes.accent,
                );
            } else {
                target.FillRectangle(
                    &D2D_RECT_F {
                        left: 0.0,
                        top: search_h - 1.0,
                        right: width,
                        bottom: search_h,
                    },
                    &brushes.separator,
                );
            }
        }
    }

    fn draw_footer(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &PaletteBrushes,
        width: f32,
        height: f32,
    ) {
        let scale = self.scale;
        let m = self.metrics;
        let pad = PADDING_X * scale;
        let footer_top = height - m.footer_h as f32;
        // SAFETY: draws the separator above the hint.
        unsafe {
            target.FillRectangle(
                &D2D_RECT_F {
                    left: 0.0,
                    top: footer_top,
                    right: width,
                    bottom: footer_top + 1.0,
                },
                &brushes.separator,
            );
        }
        let editing = self.edit.is_some();
        let preset_rename = self.is_editing_preset();
        let command_mode = !editing && self.query.starts_with('>');
        let selected_preset = self.selected_item().is_some_and(|item| {
            matches!(
                item,
                crate::tab_index::PaletteItem::Command(command)
                    if matches!(command.action, crate::tab_index::PaletteCommand::RestorePreset { .. })
            )
        });
        let hint = if preset_rename {
            HINT_PRESET_RENAME
        } else if editing {
            HINT_ALIAS
        } else if command_mode && selected_preset {
            HINT_PRESETS
        } else if command_mode {
            HINT_COMMANDS
        } else {
            HINT_TABS
        };
        let hint_rect = D2D_RECT_F {
            left: pad,
            top: footer_top,
            right: width - pad,
            bottom: height,
        };
        draw_text(target, hint, &formats.hint, &hint_rect, &brushes.hint);
    }
}
