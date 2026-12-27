//! Direct2D/DirectWrite formats, theme, and picker painting.

mod paint;
mod theme;

use anyhow::Context;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE,
    ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, IDWriteFactory, IDWriteFontCollection, IDWriteInlineObject,
    IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::PCWSTR;

use super::state::PickerState;
use crate::win;

use self::theme::{Theme, rgba};

pub(super) struct Formats {
    title: IDWriteTextFormat,
    subtitle: IDWriteTextFormat,
    primary: IDWriteTextFormat,
    secondary: IDWriteTextFormat,
    tag: IDWriteTextFormat,
    button: IDWriteTextFormat,
    icon: IDWriteTextFormat,
}

pub(super) struct Brushes {
    shape: ID2D1SolidColorBrush,
    text: ID2D1SolidColorBrush,
}

impl PickerState {
    fn create_target(&mut self) -> anyhow::Result<()> {
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(window picker)")?;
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
        // SAFETY: window is alive and both property structs are initialized.
        let target = unsafe { self.factory.CreateHwndRenderTarget(&rt_props, &hwnd_props) }
            .context("CreateHwndRenderTarget(window picker)")?;
        self.target = Some(target);
        self.target_size = (size.width, size.height);
        self.brushes = None;
        Ok(())
    }

    pub(super) fn render(&mut self) {
        if let Err(error) = self.render_inner() {
            tracing::debug!(%error, "window picker: render failed; recreating target");
            self.target = None;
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
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(window picker)")?;
        let width = (rect.right - rect.left).max(1) as u32;
        let height = (rect.bottom - rect.top).max(1) as u32;
        if (width, height) != self.target_size {
            let size = D2D_SIZE_U { width, height };
            // SAFETY: resizes the render target to the current client area.
            if unsafe { target.Resize(&size) }.is_ok() {
                self.target_size = (width, height);
            } else {
                self.target = None;
                self.brushes = None;
                return Ok(());
            }
        }
        if self.formats.is_none() {
            self.formats = create_formats(&self.write_factory, self.scale).ok();
        }
        if self.brushes.is_none() {
            let base = rgba(1.0, 1.0, 1.0, 1.0);
            // SAFETY: creates solid color brushes on the live render target.
            let brushes = (|| -> windows::core::Result<Brushes> {
                Ok(Brushes {
                    shape: unsafe { target.CreateSolidColorBrush(&base, None) }?,
                    text: unsafe { target.CreateSolidColorBrush(&base, None) }?,
                })
            })();
            self.brushes = Some(brushes?);
        }
        let Some(formats) = self.formats.as_ref() else {
            return Ok(());
        };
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

pub(super) fn create_formats(factory: &IDWriteFactory, scale: f32) -> anyhow::Result<Formats> {
    Ok(Formats {
        title: create_format(
            factory,
            "Segoe UI Variable Display",
            "Segoe UI",
            20.0 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        )?,
        subtitle: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            12.5 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            true,
        )?,
        primary: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            13.5 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            true,
        )?,
        secondary: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            11.5 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            true,
        )?,
        tag: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            10.5 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        )?,
        button: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            13.0 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        )?,
        icon: create_format(
            factory,
            "Segoe Fluent Icons",
            "Segoe MDL2 Assets",
            11.0 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        )?,
    })
}

#[allow(clippy::too_many_arguments)]
fn create_format(
    factory: &IDWriteFactory,
    family: &str,
    fallback: &str,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    alignment: DWRITE_TEXT_ALIGNMENT,
    paragraph: DWRITE_PARAGRAPH_ALIGNMENT,
    ellipsis: bool,
) -> anyhow::Result<IDWriteTextFormat> {
    let locale = win::wide("en-US");
    let format = match create_format_with_family(factory, family, size, weight, &locale) {
        Ok(format) => format,
        Err(_) => create_format_with_family(factory, fallback, size, weight, &locale)?,
    };
    // SAFETY: `format` is a live interface; setters copy their arguments.
    unsafe {
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        format.SetParagraphAlignment(paragraph)?;
        format.SetTextAlignment(alignment)?;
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
