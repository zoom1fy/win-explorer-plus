//! Settings Direct2D/DirectWrite resources, theme and render target setup.

mod formats;
mod prims;

use std::ffi::c_void;

use anyhow::Context;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_PROPERTIES, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_RENDER_TARGET_USAGE_NONE, ID2D1Bitmap, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

use crate::app_icon;

use super::state::SettingsWindow;

use self::prims::{mix, rgb};

pub(super) use self::formats::create_formats;
pub(super) use self::prims::{
    accent_color, draw_glyph, draw_text, fill_round, rect_from, rgba, set_brush_color, stroke_round,
};

pub(super) const GLYPH_CLOSE: char = '\u{E8BB}';
pub(super) const GLYPH_INFO: char = '\u{E946}';

pub(super) struct Formats {
    pub(super) title: IDWriteTextFormat,
    pub(super) section: IDWriteTextFormat,
    pub(super) card_title: IDWriteTextFormat,
    pub(super) card_desc: IDWriteTextFormat,
    pub(super) hint: IDWriteTextFormat,
    pub(super) button: IDWriteTextFormat,
    pub(super) hotkey: IDWriteTextFormat,
    pub(super) badge: IDWriteTextFormat,
    pub(super) icon: IDWriteTextFormat,
    pub(super) info_icon: IDWriteTextFormat,
}

pub(super) struct Brushes {
    pub(super) shape: ID2D1SolidColorBrush,
    pub(super) text: ID2D1SolidColorBrush,
}

pub(super) struct Theme {
    pub(super) text: D2D1_COLOR_F,
    pub(super) secondary: D2D1_COLOR_F,
    pub(super) hint: D2D1_COLOR_F,
    pub(super) error: D2D1_COLOR_F,
    pub(super) card: D2D1_COLOR_F,
    pub(super) card_hover: D2D1_COLOR_F,
    pub(super) border: D2D1_COLOR_F,
    pub(super) accent: D2D1_COLOR_F,
    pub(super) accent_hover: D2D1_COLOR_F,
    pub(super) on_accent: D2D1_COLOR_F,
    pub(super) toggle_off: D2D1_COLOR_F,
    pub(super) knob_off: D2D1_COLOR_F,
    pub(super) button_secondary: D2D1_COLOR_F,
    pub(super) button_secondary_hover: D2D1_COLOR_F,
    pub(super) close_hover: D2D1_COLOR_F,
}

impl Theme {
    fn new(dark: bool, accent: (f32, f32, f32)) -> Self {
        if dark {
            Self {
                text: rgba(1.0, 1.0, 1.0, 0.97),
                secondary: rgba(1.0, 1.0, 1.0, 0.68),
                hint: rgba(1.0, 1.0, 1.0, 0.52),
                error: rgba(1.0, 0.45, 0.45, 1.0),
                card: rgba(1.0, 1.0, 1.0, 0.055),
                card_hover: rgba(1.0, 1.0, 1.0, 0.09),
                border: rgba(1.0, 1.0, 1.0, 0.11),
                accent: rgb(accent.0, accent.1, accent.2),
                accent_hover: mix(
                    rgb(accent.0, accent.1, accent.2),
                    rgba(1.0, 1.0, 1.0, 1.0),
                    0.12,
                ),
                on_accent: rgba(1.0, 1.0, 1.0, 1.0),
                toggle_off: rgba(1.0, 1.0, 1.0, 0.16),
                knob_off: rgba(1.0, 1.0, 1.0, 0.78),
                button_secondary: rgba(1.0, 1.0, 1.0, 0.07),
                button_secondary_hover: rgba(1.0, 1.0, 1.0, 0.13),
                close_hover: rgba(0.86, 0.20, 0.20, 0.88),
            }
        } else {
            Self {
                text: rgba(0.09, 0.09, 0.09, 0.95),
                secondary: rgba(0.20, 0.20, 0.20, 0.72),
                hint: rgba(0.22, 0.22, 0.22, 0.58),
                error: rgba(0.78, 0.12, 0.12, 1.0),
                card: rgba(1.0, 1.0, 1.0, 0.58),
                card_hover: rgba(1.0, 1.0, 1.0, 0.82),
                border: rgba(0.0, 0.0, 0.0, 0.09),
                accent: rgb(accent.0, accent.1, accent.2),
                accent_hover: mix(
                    rgb(accent.0, accent.1, accent.2),
                    rgba(0.0, 0.0, 0.0, 1.0),
                    0.10,
                ),
                on_accent: rgba(1.0, 1.0, 1.0, 1.0),
                toggle_off: rgba(0.0, 0.0, 0.0, 0.18),
                knob_off: rgba(1.0, 1.0, 1.0, 0.96),
                button_secondary: rgba(1.0, 1.0, 1.0, 0.62),
                button_secondary_hover: rgba(1.0, 1.0, 1.0, 0.86),
                close_hover: rgba(0.86, 0.20, 0.20, 0.88),
            }
        }
    }
}

impl SettingsWindow {
    fn create_target(&mut self) -> anyhow::Result<()> {
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(settings)")?;
        let size = D2D_SIZE_U {
            width: (rect.right - rect.left).max(1) as u32,
            height: (rect.bottom - rect.top).max(1) as u32,
        };
        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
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
        // SAFETY: the window is alive and both property structs are fully initialized.
        let target = unsafe { self.factory.CreateHwndRenderTarget(&rt_props, &hwnd_props) }
            .context("CreateHwndRenderTarget(settings)")?;
        self.target = Some(target);
        self.target_size = (size.width, size.height);
        self.brushes = None;
        self.logo = None;
        Ok(())
    }

    /// Paints the window into its client area. Safe to call from WM_PAINT.
    pub fn render(&mut self) {
        if let Err(error) = self.render_inner() {
            tracing::debug!(%error, "settings: render failed; recreating target");
            self.target = None;
            self.logo = None;
            self.brushes = None;
            self.target_size = (0, 0);
            self.invalidate();
        }
    }

    fn render_inner(&mut self) -> anyhow::Result<()> {
        if self.target.is_none() {
            self.create_target()?;
        }
        let Some(target) = self.target.clone() else {
            return Ok(());
        };
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(settings)")?;
        let width = (rect.right - rect.left).max(1) as u32;
        let height = (rect.bottom - rect.top).max(1) as u32;
        if (width, height) != self.target_size {
            let size = D2D_SIZE_U { width, height };
            // SAFETY: resizes the render target to the current client area.
            if unsafe { target.Resize(&size) }.is_ok() {
                self.target_size = (width, height);
            } else {
                self.target = None;
                self.logo = None;
                self.brushes = None;
                return Ok(());
            }
        }
        if self.formats.is_none() {
            self.formats = create_formats(&self.write_factory, self.scale).ok();
        }
        if self.brushes.is_none() {
            let base = rgba(1.0, 1.0, 1.0, 1.0);
            // SAFETY: creates solid brushes on our live render target.
            let brushes = (|| -> windows::core::Result<Brushes> {
                Ok(Brushes {
                    shape: unsafe { target.CreateSolidColorBrush(&base, None) }?,
                    text: unsafe { target.CreateSolidColorBrush(&base, None) }?,
                })
            })();
            let brushes = brushes?;
            self.brushes = Some(brushes);
        }
        let Some(formats) = self.formats.as_ref() else {
            return Ok(());
        };
        let logo_px = (40.0 * self.scale).ceil() as u32;
        if !matches!(&self.logo, Some((px, _)) if *px == logo_px) {
            self.logo = app_icon::AppIconPixels::load(logo_px).and_then(|pixels| {
                create_logo_bitmap(&target, &pixels)
                    .ok()
                    .map(|bitmap| (logo_px, bitmap))
            });
        }
        let Some(brushes) = self.brushes.as_ref() else {
            return Ok(());
        };
        let theme = Theme::new(self.dark, self.accent);
        // SAFETY: BeginDraw/Clear/EndDraw are paired on our own render target.
        unsafe {
            target.BeginDraw();
            target.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));
        }
        let result = self.draw(
            &target,
            formats,
            brushes,
            &theme,
            width as f32,
            height as f32,
        );
        // SAFETY: pairs with BeginDraw above.
        let end = unsafe { target.EndDraw(None, None) };
        result.and(end).map_err(Into::into)
    }
}

fn create_logo_bitmap(
    target: &ID2D1HwndRenderTarget,
    icon: &app_icon::AppIconPixels,
) -> windows::core::Result<ID2D1Bitmap> {
    let properties = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    let size = D2D_SIZE_U {
        width: icon.width(),
        height: icon.height(),
    };
    // SAFETY: the pixel buffer is alive for the call and its pitch/size match
    // the icon dimensions; the render target is live.
    unsafe {
        target.CreateBitmap(
            size,
            Some(icon.premultiplied_bgra().as_ptr().cast::<c_void>()),
            icon.width() * 4,
            &properties,
        )
    }
}
