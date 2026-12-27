//! Picker theme colors and Direct2D drawing primitives.

use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
    ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{DWRITE_MEASURING_MODE_NATURAL, IDWriteTextFormat};

use super::super::layout::RectF;

pub(super) struct Theme {
    pub(super) text: D2D1_COLOR_F,
    pub(super) secondary: D2D1_COLOR_F,
    pub(super) border: D2D1_COLOR_F,
    pub(super) accent: D2D1_COLOR_F,
    pub(super) accent_hover: D2D1_COLOR_F,
    pub(super) on_accent: D2D1_COLOR_F,
    pub(super) selection: D2D1_COLOR_F,
    pub(super) row_hover: D2D1_COLOR_F,
    pub(super) button_secondary: D2D1_COLOR_F,
    pub(super) button_secondary_hover: D2D1_COLOR_F,
    pub(super) close_hover: D2D1_COLOR_F,
    pub(super) scroll_track: D2D1_COLOR_F,
    pub(super) scroll_thumb: D2D1_COLOR_F,
    pub(super) tag_fill: D2D1_COLOR_F,
    pub(super) tag_text: D2D1_COLOR_F,
}

impl Theme {
    pub(super) fn new(dark: bool, accent: (f32, f32, f32)) -> Self {
        let accent_rgb = rgb(accent.0, accent.1, accent.2);
        if dark {
            Self {
                text: rgba(1.0, 1.0, 1.0, 0.97),
                secondary: rgba(1.0, 1.0, 1.0, 0.66),
                border: rgba(1.0, 1.0, 1.0, 0.11),
                accent: accent_rgb,
                accent_hover: mix(accent_rgb, rgba(1.0, 1.0, 1.0, 1.0), 0.12),
                on_accent: rgba(1.0, 1.0, 1.0, 1.0),
                selection: rgba(accent.0, accent.1, accent.2, 0.34),
                row_hover: rgba(1.0, 1.0, 1.0, 0.07),
                button_secondary: rgba(1.0, 1.0, 1.0, 0.07),
                button_secondary_hover: rgba(1.0, 1.0, 1.0, 0.14),
                close_hover: rgba(0.86, 0.20, 0.20, 0.88),
                scroll_track: rgba(1.0, 1.0, 1.0, 0.10),
                scroll_thumb: rgba(1.0, 1.0, 1.0, 0.34),
                tag_fill: rgba(accent.0, accent.1, accent.2, 0.22),
                tag_text: mix(accent_rgb, rgba(1.0, 1.0, 1.0, 1.0), 0.25),
            }
        } else {
            Self {
                text: rgba(0.09, 0.09, 0.09, 0.95),
                secondary: rgba(0.20, 0.20, 0.20, 0.72),
                border: rgba(0.0, 0.0, 0.0, 0.10),
                accent: accent_rgb,
                accent_hover: mix(accent_rgb, rgba(0.0, 0.0, 0.0, 1.0), 0.10),
                on_accent: rgba(1.0, 1.0, 1.0, 1.0),
                selection: rgba(accent.0, accent.1, accent.2, 0.18),
                row_hover: rgba(0.0, 0.0, 0.0, 0.05),
                button_secondary: rgba(1.0, 1.0, 1.0, 0.62),
                button_secondary_hover: rgba(1.0, 1.0, 1.0, 0.88),
                close_hover: rgba(0.86, 0.20, 0.20, 0.88),
                scroll_track: rgba(0.0, 0.0, 0.0, 0.10),
                scroll_thumb: rgba(0.0, 0.0, 0.0, 0.32),
                tag_fill: rgba(accent.0, accent.1, accent.2, 0.14),
                tag_text: mix(accent_rgb, rgba(0.0, 0.0, 0.0, 1.0), 0.10),
            }
        }
    }
}

pub(super) fn draw_text(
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

pub(super) fn draw_glyph(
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

pub(super) fn scaled_rect(rect: RectF, scale: f32) -> RectF {
    RectF {
        x: rect.x * scale,
        y: rect.y * scale,
        w: rect.w * scale,
        h: rect.h * scale,
    }
}

pub(super) fn rect_from(rect: RectF) -> D2D_RECT_F {
    D2D_RECT_F {
        left: rect.x,
        top: rect.y,
        right: rect.x + rect.w,
        bottom: rect.y + rect.h,
    }
}

pub(super) fn fill_round(
    target: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    rect: RectF,
    radius: f32,
    color: D2D1_COLOR_F,
    opacity: f32,
) {
    set_brush_color(brush, color);
    set_brush_opacity(brush, opacity);
    let rounded = D2D1_ROUNDED_RECT {
        rect: rect_from(rect),
        radiusX: radius,
        radiusY: radius,
    };
    // SAFETY: brush and render target belong to this render pass.
    unsafe {
        target.FillRoundedRectangle(&rounded, brush);
    }
}

pub(super) fn stroke_round(
    target: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    rect: RectF,
    radius: f32,
    color: D2D1_COLOR_F,
    stroke_width: f32,
) {
    set_brush_color(brush, color);
    set_brush_opacity(brush, 1.0);
    let rounded = D2D1_ROUNDED_RECT {
        rect: rect_from(rect),
        radiusX: radius,
        radiusY: radius,
    };
    // SAFETY: brush and render target belong to this render pass.
    unsafe {
        target.DrawRoundedRectangle(&rounded, brush, stroke_width, None::<&ID2D1StrokeStyle>);
    }
}

pub(super) fn set_brush_color(brush: &ID2D1SolidColorBrush, color: D2D1_COLOR_F) {
    // SAFETY: `color` is a valid stack value copied by Direct2D.
    unsafe {
        brush.SetColor(&color);
    }
}

fn set_brush_opacity(brush: &ID2D1SolidColorBrush, opacity: f32) {
    // SAFETY: adjusts our private brush only.
    unsafe {
        brush.SetOpacity(opacity.clamp(0.0, 1.0));
    }
}

fn rgb(r: f32, g: f32, b: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a: 1.0 }
}

pub(super) fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn mix(from: D2D1_COLOR_F, to: D2D1_COLOR_F, factor: f32) -> D2D1_COLOR_F {
    let factor = factor.clamp(0.0, 1.0);
    D2D1_COLOR_F {
        r: from.r + (to.r - from.r) * factor,
        g: from.g + (to.g - from.g) * factor,
        b: from.b + (to.b - from.b) * factor,
        a: from.a + (to.a - from.a) * factor,
    }
}
