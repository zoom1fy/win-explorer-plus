//! Overlay context menu Direct2D/DirectWrite rendering.

mod paint;

use anyhow::Context;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE,
    ID2D1Factory, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_WORD_WRAPPING_NO_WRAP,
    IDWriteFactory, IDWriteFontCollection, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::PCWSTR;

use crate::win;

use super::state::{MenuSurface, OverlayMenu};

const GLYPH_CHEVRON_RIGHT: char = '\u{E76C}';
const GLYPH_CHECK: char = '\u{E73E}';
const MENU_TEXT_SIZE_DIP: f32 = 13.0;
const MENU_ICON_SIZE_DIP: f32 = 11.5;

pub(super) struct MenuFormats {
    pub(super) text: IDWriteTextFormat,
    pub(super) icon: IDWriteTextFormat,
}

impl MenuFormats {
    fn create(factory: &IDWriteFactory, scale: f32) -> anyhow::Result<Self> {
        let text = create_text_format(
            factory,
            "Segoe UI Variable Text",
            Some("Segoe UI"),
            MENU_TEXT_SIZE_DIP * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let icon = create_text_format(
            factory,
            "Segoe Fluent Icons",
            Some("Segoe MDL2 Assets"),
            MENU_ICON_SIZE_DIP * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        )?;
        Ok(Self { text, icon })
    }
}

impl MenuSurface {
    fn create_target(&mut self, factory: &ID2D1Factory) -> anyhow::Result<()> {
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(overlay menu)")?;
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
        // SAFETY: the menu window is alive and both property structs are initialized.
        let target = unsafe { factory.CreateHwndRenderTarget(&props, &hwnd_props) }
            .context("CreateHwndRenderTarget(overlay menu)")?;
        self.render_target = Some(target);
        self.target_size = (size.width, size.height);
        Ok(())
    }

    fn render(
        &mut self,
        factory: &ID2D1Factory,
        write_factory: &IDWriteFactory,
        dark: bool,
        accent: (f32, f32, f32),
    ) -> anyhow::Result<()> {
        if self.formats.is_none() {
            self.formats = Some(MenuFormats::create(write_factory, self.scale)?);
        }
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
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(overlay menu)")?;
        let width = (rect.right - rect.left).max(1) as u32;
        let height = (rect.bottom - rect.top).max(1) as u32;
        if (width, height) != self.target_size {
            let size = D2D_SIZE_U { width, height };
            // SAFETY: resizes the menu render target to its client area.
            if unsafe { target.Resize(&size) }.is_ok() {
                self.target_size = (width, height);
                self.brush = None;
            } else {
                self.render_target = None;
                self.brush = None;
                self.target_size = (0, 0);
                return Ok(());
            }
        }
        if self.brush.is_none() {
            self.brush = Some(solid(&target, rgba(1.0, 1.0, 1.0, 1.0))?);
        }
        let Some(formats) = self.formats.as_ref() else {
            return Ok(());
        };
        let Some(brush) = self.brush.as_ref() else {
            return Ok(());
        };
        // SAFETY: BeginDraw/EndDraw are paired on our live render target.
        unsafe {
            target.BeginDraw();
            target.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));
        }
        let result = self.draw(
            &target,
            formats,
            brush,
            width as f32,
            height as f32,
            dark,
            accent,
        );
        // SAFETY: pairs with BeginDraw above.
        let end = unsafe { target.EndDraw(None, None) };
        if result.and(end).is_err() {
            self.render_target = None;
            self.brush = None;
            self.target_size = (0, 0);
            self.invalidate();
        }
        Ok(())
    }
}

impl OverlayMenu {
    pub(crate) fn render(
        &mut self,
        hwnd: HWND,
        factory: &ID2D1Factory,
        write_factory: &IDWriteFactory,
    ) -> anyhow::Result<()> {
        let dark = self.appearance.dark;
        let accent = self.appearance.accent;
        if hwnd == self.main.hwnd {
            self.main.render(factory, write_factory, dark, accent)
        } else if let Some(submenu) = self.submenu.as_mut() {
            if submenu.hwnd == hwnd {
                submenu.render(factory, write_factory, dark, accent)
            } else {
                Ok(())
            }
        } else {
            Ok(())
        }
    }
}

fn create_text_format(
    factory: &IDWriteFactory,
    family: &str,
    fallback: Option<&str>,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    alignment: DWRITE_TEXT_ALIGNMENT,
) -> anyhow::Result<IDWriteTextFormat> {
    let locale = win::wide("en-US");
    let format = match create_format_with_family(factory, family, size, weight, &locale) {
        Ok(format) => format,
        Err(_) if fallback.is_some() => {
            let fallback = fallback.unwrap_or("Segoe UI");
            create_format_with_family(factory, fallback, size, weight, &locale)?
        }
        Err(error) => return Err(error.into()),
    };
    // SAFETY: `format` is a live interface; the setters copy their arguments.
    unsafe {
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        format.SetTextAlignment(alignment)?;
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

fn solid(
    target: &ID2D1HwndRenderTarget,
    color: D2D1_COLOR_F,
) -> windows::core::Result<ID2D1SolidColorBrush> {
    // SAFETY: the target is live and `color` is a valid stack value copied by Direct2D.
    unsafe { target.CreateSolidColorBrush(&color, None) }
}

pub(super) fn rgb(r: f32, g: f32, b: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a: 1.0 }
}

pub(super) fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}
