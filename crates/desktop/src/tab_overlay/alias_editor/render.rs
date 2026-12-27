//! Alias editor Direct2D surface, focus border, text, placeholder and caret.

use anyhow::Context;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE,
    ID2D1Factory, ID2D1HwndRenderTarget, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

use super::super::render::{
    create_text_format, draw_text, measure_text_width, rgba, rounded_rect, set_brush_color,
    set_brush_opacity, solid,
};
use super::{AliasEditor, EDITOR_PLACEHOLDER};

impl AliasEditor {
    fn ensure_format(&mut self, factory: &IDWriteFactory) -> anyhow::Result<()> {
        if self.text_format.is_none() {
            self.text_format = Some(create_text_format(
                factory,
                "Segoe UI Variable Text",
                Some("Segoe UI"),
                12.5 * self.scale,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                false,
            )?);
        }
        Ok(())
    }

    fn create_target(&mut self, factory: &ID2D1Factory) -> anyhow::Result<()> {
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(alias editor)")?;
        let size = D2D_SIZE_U {
            width: (rect.right - rect.left).max(1) as u32,
            height: (rect.bottom - rect.top).max(1) as u32,
        };
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd: self.hwnd,
            pixelSize: size,
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        // SAFETY: the editor window is alive and both property structs are initialized.
        let target = unsafe { factory.CreateHwndRenderTarget(&props, &hwnd_props) }
            .context("CreateHwndRenderTarget(alias editor)")?;
        self.render_target = Some(target);
        self.target_size = (size.width, size.height);
        Ok(())
    }

    pub(in crate::tab_overlay) fn render(
        &mut self,
        factory: &ID2D1Factory,
        write_factory: &IDWriteFactory,
    ) -> anyhow::Result<()> {
        self.ensure_format(write_factory)?;
        if self.render_target.is_none() {
            self.create_target(factory)?;
            self.brush = None;
        }
        let Some(target) = self.render_target.clone() else {
            return Ok(());
        };
        if self.brush.is_none() {
            self.brush = Some(solid(&target, rgba(1.0, 1.0, 1.0, 1.0))?);
        }
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(alias editor)")?;
        let width = (rect.right - rect.left).max(1) as u32;
        let height = (rect.bottom - rect.top).max(1) as u32;
        if (width, height) != self.target_size {
            let size = D2D_SIZE_U { width, height };
            // SAFETY: resizes the editor's render target to its client area.
            if unsafe { target.Resize(&size) }.is_ok() {
                self.target_size = (width, height);
            } else {
                self.render_target = None;
                self.brush = None;
                self.target_size = (0, 0);
                return Ok(());
            }
        }
        let Some(format) = self.text_format.as_ref() else {
            return Ok(());
        };
        let result = self.draw(&target, format, write_factory, width as f32, height as f32);
        if result.is_err() {
            self.render_target = None;
            self.brush = None;
            self.target_size = (0, 0);
            self.invalidate();
        }
        Ok(())
    }

    fn draw(
        &self,
        target: &ID2D1HwndRenderTarget,
        format: &IDWriteTextFormat,
        write_factory: &IDWriteFactory,
        width: f32,
        height: f32,
    ) -> windows::core::Result<()> {
        let scale = self.scale.max(0.5);
        let dark = self.dark;
        let background = if dark {
            rgba(0.16, 0.16, 0.16, 1.0)
        } else {
            rgba(0.98, 0.98, 0.98, 1.0)
        };
        // SAFETY: BeginDraw/EndDraw are paired on our live render target.
        unsafe {
            target.BeginDraw();
            target.Clear(Some(&background));
        }
        let Some(brush) = self.brush.as_ref() else {
            // SAFETY: pairs with BeginDraw above when no brush is available.
            unsafe {
                let _ = target.EndDraw(None, None);
            }
            return Ok(());
        };
        let text_color = if dark {
            (0.97, 0.97, 0.97)
        } else {
            (0.09, 0.09, 0.09)
        };
        let muted = if dark {
            (0.60, 0.60, 0.60)
        } else {
            (0.45, 0.45, 0.45)
        };
        let accent = self.accent;
        set_brush_color(brush, rgba(accent.0, accent.1, accent.2, 1.0));
        set_brush_opacity(brush, 1.0);
        let border = rounded_rect(
            1.5 * scale,
            1.5 * scale,
            (width - 1.5 * scale).max(2.0),
            (height - 1.5 * scale).max(2.0),
            6.0 * scale,
        );
        // SAFETY: draws the editor's focus border into our render target.
        unsafe {
            target.DrawRoundedRectangle(
                &border,
                brush,
                (1.5 * scale).max(1.0),
                None::<&ID2D1StrokeStyle>,
            );
        }

        let pad_x = 9.0 * scale;
        let text_rect = D2D_RECT_F {
            left: pad_x,
            top: 0.0,
            right: (width - pad_x).max(pad_x + 1.0),
            bottom: height,
        };
        let text = self.buffer.text();
        if text.is_empty() {
            set_brush_color(brush, rgba(muted.0, muted.1, muted.2, 1.0));
            set_brush_opacity(brush, 1.0);
            draw_text(target, EDITOR_PLACEHOLDER, format, &text_rect, brush);
        } else {
            set_brush_color(brush, rgba(text_color.0, text_color.1, text_color.2, 1.0));
            set_brush_opacity(brush, 1.0);
            draw_text(target, text, format, &text_rect, brush);
        }

        if self.caret_visible {
            let measured = if text.is_empty() {
                0.0
            } else {
                measure_text_width(write_factory, text, format, scale)
            };
            let max_x = (width - pad_x - 2.0 * scale).max(pad_x);
            let caret_x = (pad_x + measured).min(max_x);
            let caret_height = (height * 0.56).max(10.0 * scale).min(height - 8.0 * scale);
            let caret_top = (height - caret_height) / 2.0;
            set_brush_color(brush, rgba(text_color.0, text_color.1, text_color.2, 1.0));
            set_brush_opacity(brush, 1.0);
            // SAFETY: draws the caret rectangle into our render target.
            unsafe {
                target.FillRectangle(
                    &D2D_RECT_F {
                        left: caret_x,
                        top: caret_top,
                        right: caret_x + (1.5 * scale).max(1.0),
                        bottom: caret_top + caret_height,
                    },
                    brush,
                );
            }
        }
        // SAFETY: pairs with BeginDraw above.
        unsafe { target.EndDraw(None, None) }
    }
}
