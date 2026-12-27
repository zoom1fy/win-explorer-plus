//! Direct2D/DirectWrite drawing primitives shared by overlay and alias editor painting.

use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_TEXT_METRICS, IDWriteFactory, IDWriteTextFormat,
};

use super::super::layout::FloatRect;

pub(in crate::tab_overlay) fn draw_text(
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

pub(in crate::tab_overlay) fn set_brush_color(brush: &ID2D1SolidColorBrush, color: D2D1_COLOR_F) {
    // SAFETY: `color` is a valid stack value copied by Direct2D.
    unsafe {
        brush.SetColor(&color);
    }
}

pub(in crate::tab_overlay) fn set_brush_opacity(brush: &ID2D1SolidColorBrush, opacity: f32) {
    // SAFETY: adjusts our private brush only.
    unsafe {
        brush.SetOpacity(opacity.clamp(0.0, 1.0));
    }
}

pub(super) fn paint_pill(
    target: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    rect: FloatRect,
    radius: f32,
    color: D2D1_COLOR_F,
    opacity: f32,
) {
    if opacity <= 0.004 || rect.w <= 0.0 || rect.h <= 0.0 {
        return;
    }
    // SAFETY: brush and render target belong to this render pass.
    unsafe {
        brush.SetColor(&color);
        brush.SetOpacity(opacity.clamp(0.0, 1.0));
        let pill = rounded_rect(
            rect.x,
            rect.y,
            rect.right(),
            rect.bottom(),
            radius.min(rect.h / 2.0).min(rect.w / 2.0),
        );
        target.FillRoundedRectangle(&pill, brush);
    }
}

pub(super) fn paint_rect(
    target: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    rect: FloatRect,
    radius: f32,
    color: D2D1_COLOR_F,
    opacity: f32,
) {
    paint_pill(target, brush, rect, radius, color, opacity);
}

pub(in crate::tab_overlay) fn solid(
    target: &ID2D1HwndRenderTarget,
    color: D2D1_COLOR_F,
) -> windows::core::Result<ID2D1SolidColorBrush> {
    // SAFETY: creates a solid color brush on our live render target.
    unsafe { target.CreateSolidColorBrush(&color, None) }
}

pub(in crate::tab_overlay) fn rounded_rect(
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    radius: f32,
) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left,
            top,
            right,
            bottom,
        },
        radiusX: radius,
        radiusY: radius,
    }
}

pub(super) fn rgb((r, g, b): (f32, f32, f32)) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a: 1.0 }
}

pub(in crate::tab_overlay) fn measure_text_width(
    factory: &IDWriteFactory,
    text: &str,
    format: &IDWriteTextFormat,
    scale: f32,
) -> f32 {
    let buffer = text.encode_utf16().collect::<Vec<u16>>();
    // SAFETY: creates a temporary layout from live factories/formats and reads its metrics.
    unsafe {
        if let Ok(layout) = factory.CreateTextLayout(&buffer, format, 10_000.0, 100.0) {
            let mut metrics = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut metrics).is_ok() {
                return metrics.widthIncludingTrailingWhitespace;
            }
        }
    }
    text.chars().count() as f32 * 7.0 * scale.max(0.5)
}

pub(in crate::tab_overlay) fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}
