//! Overlay context menu painting.

use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
    ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{DWRITE_MEASURING_MODE_NATURAL, IDWriteTextFormat};

use crate::overlay_menu::{
    CARD_RADIUS_DIP, ITEM_PADDING_X_DIP, ITEM_RADIUS_DIP, LEADING_COLUMN_DIP, MenuEntry,
    MenuEntryKind, MenuRow, SWATCH_SIZE_DIP, TRAILING_COLUMN_DIP,
};
use crate::tab_colors::color_rgb;

use super::super::state::MenuSurface;
use super::{GLYPH_CHECK, GLYPH_CHEVRON_RIGHT, MenuFormats, rgb, rgba};

struct MenuColors {
    text: D2D1_COLOR_F,
    muted: D2D1_COLOR_F,
    border: D2D1_COLOR_F,
    separator: D2D1_COLOR_F,
    hover: D2D1_COLOR_F,
    accent: D2D1_COLOR_F,
}

impl MenuColors {
    fn new(dark: bool, accent: (f32, f32, f32)) -> Self {
        let text = if dark {
            rgba(1.0, 1.0, 1.0, 0.97)
        } else {
            rgba(0.09, 0.09, 0.09, 0.95)
        };
        let muted = if dark {
            rgba(1.0, 1.0, 1.0, 0.64)
        } else {
            rgba(0.20, 0.20, 0.20, 0.66)
        };
        let border = if dark {
            rgba(1.0, 1.0, 1.0, 0.12)
        } else {
            rgba(0.0, 0.0, 0.0, 0.10)
        };
        let separator = if dark {
            rgba(1.0, 1.0, 1.0, 0.10)
        } else {
            rgba(0.0, 0.0, 0.0, 0.08)
        };
        let hover = if dark {
            rgba(accent.0, accent.1, accent.2, 0.30)
        } else {
            rgba(accent.0, accent.1, accent.2, 0.16)
        };
        let accent_color = rgb(accent.0, accent.1, accent.2);
        Self {
            text,
            muted,
            border,
            separator,
            hover,
            accent: accent_color,
        }
    }
}

impl MenuSurface {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &MenuFormats,
        brush: &ID2D1SolidColorBrush,
        width: f32,
        height: f32,
        dark: bool,
        accent: (f32, f32, f32),
    ) -> windows::core::Result<()> {
        let scale = self.scale.max(0.5);
        let colors = MenuColors::new(dark, accent);

        set_brush_color(brush, colors.border);
        let card = round_rect(0.5, 0.5, width - 1.0, height - 1.0, CARD_RADIUS_DIP * scale);
        // SAFETY: brush and render target belong to this paint pass.
        unsafe {
            target.DrawRoundedRectangle(&card, brush, 1.0, None::<&ID2D1StrokeStyle>);
        }

        for (index, entry) in self.entries.iter().enumerate() {
            let Some(row) = self.layout.rows.get(index) else {
                continue;
            };
            self.draw_row(target, formats, brush, &colors, scale, index, entry, *row);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_row(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &MenuFormats,
        brush: &ID2D1SolidColorBrush,
        colors: &MenuColors,
        scale: f32,
        index: usize,
        entry: &MenuEntry,
        row: MenuRow,
    ) {
        let x = row.x as f32;
        let y = row.y as f32;
        let w = row.w as f32;
        let h = row.h as f32;
        if row.separator {
            let inset = x + 8.0 * scale;
            let right = (x + w - 8.0 * scale).max(inset + 1.0);
            let mid = y + (h - 1.0) / 2.0;
            set_brush_color(brush, colors.separator);
            // SAFETY: draws the separator line into our render target.
            unsafe {
                target.FillRectangle(
                    &D2D_RECT_F {
                        left: inset,
                        top: mid,
                        right,
                        bottom: mid + 1.0,
                    },
                    brush,
                );
            }
            return;
        }
        if self.hover == Some(index) {
            set_brush_color(brush, colors.hover);
            let highlight = round_rect(x, y, w, h, ITEM_RADIUS_DIP * scale);
            // SAFETY: draws the rounded hover highlight into our render target.
            unsafe {
                target.FillRoundedRectangle(&highlight, brush);
            }
        }
        let leading_x = x + ITEM_PADDING_X_DIP * scale;
        let leading_w = LEADING_COLUMN_DIP * scale;
        if let Some(color) = entry.swatch {
            let (red, green, blue) = color_rgb(color);
            let swatch = (SWATCH_SIZE_DIP * scale).max(1.0);
            let sx = leading_x + (leading_w - swatch) / 2.0;
            let sy = y + (h - swatch) / 2.0;
            let swatch_rect = round_rect(sx, sy, swatch, swatch, swatch / 2.0);
            set_brush_color(brush, rgb(red, green, blue));
            // SAFETY: draws the color swatch into our render target.
            unsafe {
                target.FillRoundedRectangle(&swatch_rect, brush);
            }
            set_brush_color(brush, colors.border);
            // SAFETY: strokes a subtle ring around the color swatch.
            unsafe {
                target.DrawRoundedRectangle(
                    &swatch_rect,
                    brush,
                    scale.max(1.0),
                    None::<&ID2D1StrokeStyle>,
                );
            }
        }
        let label_left = x + (ITEM_PADDING_X_DIP + LEADING_COLUMN_DIP) * scale;
        let label_right =
            (x + w - (ITEM_PADDING_X_DIP + TRAILING_COLUMN_DIP) * scale).max(label_left + 1.0);
        set_brush_color(brush, colors.text);
        let label_rect = D2D_RECT_F {
            left: label_left,
            top: y,
            right: label_right,
            bottom: y + h,
        };
        draw_text(target, entry.label, &formats.text, &label_rect, brush);

        let trailing_left = x + w - (ITEM_PADDING_X_DIP + TRAILING_COLUMN_DIP) * scale;
        let trailing_right = x + w - ITEM_PADDING_X_DIP * scale;
        let icon_rect = D2D_RECT_F {
            left: trailing_left,
            top: y,
            right: trailing_right,
            bottom: y + h,
        };
        if matches!(entry.kind, MenuEntryKind::Submenu) {
            set_brush_color(brush, colors.muted);
            draw_glyph(
                target,
                GLYPH_CHEVRON_RIGHT,
                &formats.icon,
                &icon_rect,
                brush,
            );
        } else if entry.checked {
            set_brush_color(brush, colors.accent);
            draw_glyph(target, GLYPH_CHECK, &formats.icon, &icon_rect, brush);
        }
    }
}

fn draw_text(
    target: &ID2D1HwndRenderTarget,
    text: &str,
    format: &IDWriteTextFormat,
    rect: &D2D_RECT_F,
    brush: &ID2D1SolidColorBrush,
) {
    let mut stack = [0u16; 128];
    let heap;
    let buffer: &[u16] = if text.len() <= stack.len() {
        let mut len = 0;
        for (slot, unit) in stack.iter_mut().zip(text.encode_utf16()) {
            *slot = unit;
            len += 1;
        }
        &stack[..len]
    } else {
        heap = text.encode_utf16().collect::<Vec<u16>>();
        &heap
    };
    // SAFETY: all references are valid for the call; DrawText draws synchronously.
    unsafe {
        target.DrawText(
            buffer,
            format,
            rect,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
}

fn draw_glyph(
    target: &ID2D1HwndRenderTarget,
    glyph: char,
    format: &IDWriteTextFormat,
    rect: &D2D_RECT_F,
    brush: &ID2D1SolidColorBrush,
) {
    let mut buffer = [0u16; 2];
    let encoded = glyph.encode_utf16(&mut buffer);
    // SAFETY: all references are valid for the call; DrawText draws synchronously.
    unsafe {
        target.DrawText(
            encoded,
            format,
            rect,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
}

fn round_rect(x: f32, y: f32, w: f32, h: f32, radius: f32) -> D2D1_ROUNDED_RECT {
    let radius = radius.max(0.0);
    D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        },
        radiusX: radius,
        radiusY: radius,
    }
}

fn set_brush_color(brush: &ID2D1SolidColorBrush, color: D2D1_COLOR_F) {
    // SAFETY: `color` is a valid stack value copied by Direct2D.
    unsafe {
        brush.SetColor(&color);
    }
}
