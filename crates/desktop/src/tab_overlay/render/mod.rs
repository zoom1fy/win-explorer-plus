//! Direct2D/DirectWrite formats, brushes, folder bitmaps and painting for the tab overlay.

mod paint;
mod primitives;
mod resources;
mod tab;

use std::collections::HashMap;

use anyhow::Context;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE,
    ID2D1Factory, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use wxp_core::TabColor;

use crate::folder_icon::FolderIcons;
use crate::tab_colors::color_rgb;

use super::state::OverlayWindow;

use self::resources::create_icon_bitmap;

pub(super) use self::primitives::{
    draw_text, measure_text_width, rgba, rounded_rect, set_brush_color, set_brush_opacity, solid,
};
pub(super) use self::resources::{
    FolderBitmaps, OverlayBrushes, OverlayFormats, create_text_format, sample_titlebar_color,
};

impl OverlayWindow {
    fn ensure_formats(&mut self, write_factory: &IDWriteFactory, scale: f32) -> anyhow::Result<()> {
        if self
            .formats
            .as_ref()
            .is_some_and(|formats| (formats.scale - scale).abs() < 0.01)
        {
            return Ok(());
        }
        self.formats = Some(OverlayFormats::create(write_factory, scale)?);
        Ok(())
    }

    fn ensure_folder_bitmaps(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        icons: &FolderIcons,
    ) -> anyhow::Result<()> {
        if self
            .folder_bitmaps
            .as_ref()
            .is_some_and(|bitmaps| (bitmaps.scale - self.scale).abs() < 0.01)
        {
            return Ok(());
        }
        let source = icons.for_scale(self.scale);
        let default = create_icon_bitmap(target, source)?;
        let mut tinted = HashMap::with_capacity(TabColor::ALL.len());
        for color in TabColor::ALL {
            let variant = source.tinted(color_rgb(color));
            tinted.insert(color, create_icon_bitmap(target, &variant)?);
        }
        self.folder_bitmaps = Some(FolderBitmaps {
            scale: self.scale,
            default,
            tinted,
        });
        Ok(())
    }

    pub(super) fn render(
        &mut self,
        factory: &ID2D1Factory,
        write_factory: &IDWriteFactory,
        folder_icons: Option<&FolderIcons>,
    ) -> anyhow::Result<()> {
        let scale = self.scale;
        self.ensure_formats(write_factory, scale)?;
        if self.render_target.is_none() {
            self.create_target(factory)?;
            self.folder_bitmaps = None;
            self.brushes = None;
        }
        let Some(target) = self.render_target.clone() else {
            return Ok(());
        };
        if self.brushes.is_none() {
            let base = rgba(1.0, 1.0, 1.0, 1.0);
            self.brushes = Some(OverlayBrushes {
                text: solid(&target, base)?,
                hover: solid(&target, base)?,
                active: solid(&target, base)?,
                close: solid(&target, base)?,
            });
        }
        if let Some(icons) = folder_icons {
            if let Err(error) = self.ensure_folder_bitmaps(&target, icons) {
                tracing::debug!(%error, "tab overlay: folder icon bitmap failed");
                self.folder_bitmaps = None;
            }
        }

        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(overlay)")?;
        let width = (rect.right - rect.left).max(1) as u32;
        let height = (rect.bottom - rect.top).max(1) as u32;
        if (width, height) != self.target_size {
            let size = D2D_SIZE_U { width, height };
            // SAFETY: resizes the render target to the current client area.
            if unsafe { target.Resize(&size) }.is_ok() {
                self.target_size = (width, height);
            } else {
                self.render_target = None;
                self.folder_bitmaps = None;
                self.brushes = None;
                return Ok(());
            }
        }

        let Some(formats) = self.formats.as_ref() else {
            return Ok(());
        };
        let result = self.draw(&target, formats, width as f32, height as f32);
        if result.is_err() {
            self.render_target = None;
            self.folder_bitmaps = None;
            self.brushes = None;
            self.target_size = (0, 0);
            self.invalidate();
        }
        Ok(())
    }

    fn create_target(&mut self, factory: &ID2D1Factory) -> anyhow::Result<()> {
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(overlay)")?;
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
        // SAFETY: the window is alive and both property structs are initialized.
        let target = unsafe { factory.CreateHwndRenderTarget(&props, &hwnd_props) }
            .context("CreateHwndRenderTarget(overlay)")?;
        self.render_target = Some(target);
        self.target_size = (size.width, size.height);
        Ok(())
    }
}
