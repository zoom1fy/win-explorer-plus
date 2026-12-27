//! Palette theme colors, brushes and Direct2D drawing primitives.

use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{DWRITE_MEASURING_MODE_NATURAL, IDWriteTextFormat};

use super::USE_BACKDROP;

pub(super) struct Theme {
    pub(super) base: D2D1_COLOR_F,
    text: D2D1_COLOR_F,
    secondary: D2D1_COLOR_F,
    hint: D2D1_COLOR_F,
    placeholder: D2D1_COLOR_F,
    separator: D2D1_COLOR_F,
    border: D2D1_COLOR_F,
    selection: D2D1_COLOR_F,
    accent: D2D1_COLOR_F,
}

impl Theme {
    pub(super) fn new(dark: bool, accent: (f32, f32, f32)) -> Self {
        let base_alpha = if USE_BACKDROP { 0.0 } else { 1.0 };
        if dark {
            Self {
                base: rgba(0.125, 0.125, 0.125, base_alpha),
                text: gray(1.0),
                secondary: gray(0.72),
                hint: gray(0.58),
                placeholder: gray(0.62),
                separator: rgba(1.0, 1.0, 1.0, 0.10),
                border: rgba(1.0, 1.0, 1.0, 0.12),
                selection: rgba(accent.0, accent.1, accent.2, 0.34),
                accent: rgb(accent.0, accent.1, accent.2),
            }
        } else {
            Self {
                base: rgba(0.953, 0.953, 0.953, base_alpha),
                text: gray(0.10),
                secondary: gray(0.38),
                hint: gray(0.42),
                placeholder: gray(0.45),
                separator: rgba(0.0, 0.0, 0.0, 0.08),
                border: rgba(0.0, 0.0, 0.0, 0.10),
                selection: rgba(accent.0, accent.1, accent.2, 0.18),
                accent: rgb(accent.0, accent.1, accent.2),
            }
        }
    }
}

pub(in crate::palette) struct PaletteBrushes {
    pub(super) text: ID2D1SolidColorBrush,
    pub(super) secondary: ID2D1SolidColorBrush,
    pub(super) hint: ID2D1SolidColorBrush,
    pub(super) placeholder: ID2D1SolidColorBrush,
    pub(super) separator: ID2D1SolidColorBrush,
    pub(super) border: ID2D1SolidColorBrush,
    pub(super) selection: ID2D1SolidColorBrush,
    pub(super) accent: ID2D1SolidColorBrush,
    pub(super) scroll_track: ID2D1SolidColorBrush,
    pub(super) scroll_thumb: ID2D1SolidColorBrush,
    pub(super) color: ID2D1SolidColorBrush,
}

impl PaletteBrushes {
    pub(super) fn new(
        target: &ID2D1HwndRenderTarget,
        theme: &Theme,
        dark: bool,
    ) -> windows::core::Result<Self> {
        let scroll_track_color = if dark {
            D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.08,
            }
        } else {
            D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.07,
            }
        };
        let scroll_thumb_color = if dark {
            D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.32,
            }
        } else {
            D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.28,
            }
        };
        // SAFETY: creates solid color brushes on our live render target.
        let (
            text,
            secondary,
            hint,
            placeholder,
            separator,
            border,
            selection,
            accent,
            scroll_track,
            scroll_thumb,
            color,
        ) = unsafe {
            (
                target.CreateSolidColorBrush(&theme.text, None)?,
                target.CreateSolidColorBrush(&theme.secondary, None)?,
                target.CreateSolidColorBrush(&theme.hint, None)?,
                target.CreateSolidColorBrush(&theme.placeholder, None)?,
                target.CreateSolidColorBrush(&theme.separator, None)?,
                target.CreateSolidColorBrush(&theme.border, None)?,
                target.CreateSolidColorBrush(&theme.selection, None)?,
                target.CreateSolidColorBrush(&theme.accent, None)?,
                target.CreateSolidColorBrush(&scroll_track_color, None)?,
                target.CreateSolidColorBrush(&scroll_thumb_color, None)?,
                target.CreateSolidColorBrush(&theme.text, None)?,
            )
        };
        Ok(Self {
            text,
            secondary,
            hint,
            placeholder,
            separator,
            border,
            selection,
            accent,
            scroll_track,
            scroll_thumb,
            color,
        })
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

pub(super) fn rounded_rect(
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

fn rgb(r: f32, g: f32, b: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a: 1.0 }
}

pub(super) fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn gray(value: f32) -> D2D1_COLOR_F {
    rgb(value, value, value)
}
