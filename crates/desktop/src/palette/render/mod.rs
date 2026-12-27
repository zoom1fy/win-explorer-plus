//! Palette Direct2D/DirectWrite formats, theme and painting.

mod paint;
mod results;
mod theme;

use anyhow::Context;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE,
    ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, IDWriteFactory, IDWriteFontCollection, IDWriteInlineObject,
    IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::PCWSTR;

use crate::win;

use super::state::Palette;

pub(super) use self::theme::PaletteBrushes;
use self::theme::Theme;

/// When true the palette clears to transparent and lets the DWM flyout
/// backdrop (acrylic) show through; when false it paints an opaque background.
const USE_BACKDROP: bool = true;

const HINT_TABS: &str = "↑↓ move   Enter open   Ctrl+Del close   F2 alias   F3 color   Esc close";
const HINT_COMMANDS: &str = "↑↓ move    Enter run    Esc close";
const HINT_PRESETS: &str = "↑↓ move   Enter restore   F2 rename   Del delete   Esc close";
const HINT_ALIAS: &str = "Enter save alias    Esc cancel    empty clears alias";
const HINT_PRESET_RENAME: &str = "Enter save name    Esc cancel";
const PLACEHOLDER_TABS: &str = "Search tabs or type > for commands";
const PLACEHOLDER_ALIAS: &str = "New alias (empty clears)";
const PLACEHOLDER_PRESET_NAME: &str = "New preset name";
const EMPTY_TABS: &str = "No Explorer tabs found";
const EMPTY_COMMANDS: &str = "No matching commands";
const EMPTY_PRESET_RENAME: &str = "Type a new preset name";

pub(super) struct Formats {
    title: IDWriteTextFormat,
    path: IDWriteTextFormat,
    query: IDWriteTextFormat,
    hint: IDWriteTextFormat,
    empty: IDWriteTextFormat,
}

impl Palette {
    fn create_target(&mut self) -> anyhow::Result<()> {
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(palette)")?;
        let size = D2D_SIZE_U {
            width: (rect.right - rect.left).max(1) as u32,
            height: (rect.bottom - rect.top).max(1) as u32,
        };
        // The software rasterizer avoids allocating a D3D11 hardware device
        // (~45 MB private bytes on this machine) for a small transient popup;
        // rendering itself still goes through Direct2D/DirectWrite and the
        // Win11 backdrop/rounded corners.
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
            .context("CreateHwndRenderTarget")?;
        self.target = Some(target);
        self.target_size = (size.width, size.height);
        self.brushes = None;
        Ok(())
    }

    /// Paints the palette into its window. Safe to call from WM_PAINT.
    pub fn render(&mut self) {
        if !self.open {
            return;
        }
        if self.target.is_none() {
            if let Err(error) = self.create_target() {
                tracing::warn!(%error, "palette: cannot create the render target");
                return;
            }
        }
        let Some(target) = self.target.clone() else {
            return;
        };

        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        if unsafe { GetClientRect(self.hwnd, &mut rect) }.is_ok() {
            let width = (rect.right - rect.left).max(1) as u32;
            let height = (rect.bottom - rect.top).max(1) as u32;
            if (width, height) != self.target_size {
                let size = D2D_SIZE_U { width, height };
                // Brushes are bound to the target; rebuild them for the resized one.
                self.brushes = None;
                // SAFETY: resizes the render target to the new client area.
                if unsafe { target.Resize(&size) }.is_ok() {
                    self.target_size = (width, height);
                } else {
                    self.target = None;
                    return;
                }
            }
        }

        let theme = Theme::new(self.dark, self.accent);
        if let Err(error) = self.ensure_brushes(&target, &theme) {
            tracing::warn!(%error, "palette: cannot create the solid color brushes");
            self.target = None;
            self.target_size = (0, 0);
            self.brushes = None;
            self.invalidate();
            return;
        }
        let result = (|| -> windows::core::Result<()> {
            // SAFETY: BeginDraw/Clear/EndDraw are paired on our own render target.
            unsafe {
                target.BeginDraw();
                target.Clear(Some(&theme.base));
            }
            self.draw(&target)?;
            // SAFETY: pairs with BeginDraw above.
            unsafe { target.EndDraw(None, None) }
        })();
        if result.is_err() {
            self.target = None;
            self.target_size = (0, 0);
            self.brushes = None;
            self.invalidate();
        }
    }

    fn ensure_brushes(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        theme: &Theme,
    ) -> windows::core::Result<()> {
        if self.brushes.is_none() {
            self.brushes = Some(PaletteBrushes::new(target, theme, self.dark)?);
        }
        Ok(())
    }

    fn measure_text_width(&self, text: &str, format: &IDWriteTextFormat) -> f32 {
        let buffer = utf16(text);
        // SAFETY: creates a temporary layout from live factories/formats and reads its metrics.
        unsafe {
            if let Ok(layout) = self
                .write_factory
                .CreateTextLayout(&buffer, format, 10_000.0, 100.0)
            {
                let mut metrics = DWRITE_TEXT_METRICS::default();
                if layout.GetMetrics(&mut metrics).is_ok() {
                    return metrics.widthIncludingTrailingWhitespace;
                }
            }
        }
        text.chars().count() as f32 * 10.0 * self.scale
    }
}

pub(super) fn create_formats(factory: &IDWriteFactory, scale: f32) -> anyhow::Result<Formats> {
    Ok(Formats {
        title: create_format(factory, 14.5 * scale, DWRITE_FONT_WEIGHT_SEMI_BOLD, true)?,
        path: create_format(factory, 11.5 * scale, DWRITE_FONT_WEIGHT_NORMAL, true)?,
        query: create_format(factory, 19.0 * scale, DWRITE_FONT_WEIGHT_NORMAL, false)?,
        hint: create_format(factory, 11.5 * scale, DWRITE_FONT_WEIGHT_NORMAL, false)?,
        empty: create_format(factory, 13.0 * scale, DWRITE_FONT_WEIGHT_NORMAL, false)?,
    })
}

fn create_format(
    factory: &IDWriteFactory,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    ellipsis: bool,
) -> anyhow::Result<IDWriteTextFormat> {
    let locale = win::wide("en-US");
    let format =
        match create_format_with_family(factory, "Segoe UI Variable Text", size, weight, &locale) {
            Ok(format) => format,
            Err(_) => create_format_with_family(factory, "Segoe UI", size, weight, &locale)?,
        };
    // SAFETY: `format` is a live interface; the setters copy their arguments.
    unsafe {
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        if ellipsis {
            let sign: IDWriteInlineObject = factory.CreateEllipsisTrimmingSign(&format)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            format.SetTrimming(&trimming, &sign)?;
        }
    }
    Ok(format)
}

fn create_format_with_family(
    factory: &IDWriteFactory,
    family: &str,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    locale: &[u16],
) -> windows::core::Result<IDWriteTextFormat> {
    let family = win::wide(family);
    // SAFETY: the wide strings outlive the call; the factory creates a new format object.
    unsafe {
        factory.CreateTextFormat(
            PCWSTR(family.as_ptr()),
            None::<&IDWriteFontCollection>,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            PCWSTR(locale.as_ptr()),
        )
    }
}

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}
