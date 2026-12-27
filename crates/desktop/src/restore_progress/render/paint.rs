//! Toast painting and Direct2D drawing primitives.

use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
    ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{DWRITE_MEASURING_MODE_NATURAL, IDWriteTextFormat};

use super::super::clamp_progress;
use super::super::layout::RectF;
use super::super::state::RestoreProgressWindow;
use super::{Brushes, Formats, Theme};

impl RestoreProgressWindow {
    pub(super) fn draw(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
        width: f32,
        height: f32,
    ) -> windows::core::Result<()> {
        let scale = self.scale;
        let card = RectF {
            x: 0.5 * scale,
            y: 0.5 * scale,
            w: (width - scale).max(1.0),
            h: (height - scale).max(1.0),
        };
        let radius = 10.0 * scale;
        fill_round(target, &brushes.shape, card, radius, theme.card, 1.0);
        stroke_round(
            target,
            &brushes.shape,
            card,
            radius,
            theme.border,
            1.0 * scale,
        );

        let text_left = 18.0 * scale;
        let text_right = (width - 18.0 * scale).max(text_left + 1.0);
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            &self.title,
            &formats.title,
            &D2D_RECT_F {
                left: text_left,
                top: 12.0 * scale,
                right: text_right,
                bottom: 37.0 * scale,
            },
            &brushes.text,
        );
        set_brush_color(&brushes.text, theme.secondary);
        draw_text(
            target,
            &self.detail,
            &formats.detail,
            &D2D_RECT_F {
                left: text_left,
                top: 37.0 * scale,
                right: text_right,
                bottom: 61.0 * scale,
            },
            &brushes.text,
        );

        let track_h = 6.0 * scale;
        let track = RectF {
            x: text_left,
            y: (height - 14.0 * scale - track_h).max(0.0),
            w: (width - 2.0 * text_left).max(1.0),
            h: track_h,
        };
        let track_radius = track_h / 2.0;
        fill_round(
            target,
            &brushes.shape,
            track,
            track_radius,
            theme.track,
            1.0,
        );
        let progress = if self.finished {
            1.0
        } else {
            clamp_progress(self.progress)
        };
        let fill_width = track.w * progress;
        if fill_width > 0.0 {
            let fill = RectF {
                x: track.x,
                y: track.y,
                w: fill_width,
                h: track.h,
            };
            let fill_radius = track_radius.min(fill_width / 2.0).max(0.0);
            let color = if self.warning {
                theme.warning
            } else {
                theme.accent
            };
            fill_round(target, &brushes.shape, fill, fill_radius, color, 1.0);
        }
        Ok(())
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

fn fill_round(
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

fn stroke_round(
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

fn rect_from(rect: RectF) -> D2D_RECT_F {
    D2D_RECT_F {
        left: rect.x,
        top: rect.y,
        right: rect.x + rect.w,
        bottom: rect.y + rect.h,
    }
}

fn set_brush_color(brush: &ID2D1SolidColorBrush, color: D2D1_COLOR_F) {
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
