//! Overlay DirectWrite formats, Direct2D brushes, folder bitmaps and titlebar sampling.

use std::collections::HashMap;
use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_PROPERTIES, ID2D1Bitmap, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    IDWriteFactory, IDWriteFontCollection, IDWriteInlineObject, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetPixel, HGDIOBJ,
    ReleaseDC, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::core::PCWSTR;
use wxp_core::{PixelRect, TabColor};

use crate::folder_icon::FolderIcon;
use crate::win;

pub(in crate::tab_overlay) struct FolderBitmaps {
    pub(super) scale: f32,
    pub(super) default: ID2D1Bitmap,
    pub(super) tinted: HashMap<TabColor, ID2D1Bitmap>,
}

pub(in crate::tab_overlay) struct OverlayBrushes {
    pub(super) text: ID2D1SolidColorBrush,
    pub(super) hover: ID2D1SolidColorBrush,
    pub(super) active: ID2D1SolidColorBrush,
    pub(super) close: ID2D1SolidColorBrush,
}

pub(in crate::tab_overlay) struct OverlayFormats {
    pub(super) scale: f32,
    pub(super) title: IDWriteTextFormat,
    pub(super) folder: IDWriteTextFormat,
    pub(super) small: IDWriteTextFormat,
    pub(super) plus: IDWriteTextFormat,
    pub(super) chevron: IDWriteTextFormat,
}

impl OverlayFormats {
    pub(super) fn create(factory: &IDWriteFactory, scale: f32) -> anyhow::Result<Self> {
        let title = create_text_format(
            factory,
            "Segoe UI Variable Text",
            Some("Segoe UI"),
            12.5 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_LEADING,
            true,
        )?;
        let folder = create_icon_format(factory, 16.0 * scale)?;
        let small = create_icon_format(factory, 10.0 * scale)?;
        let plus = create_icon_format(factory, 14.0 * scale)?;
        let chevron = create_icon_format(factory, 11.0 * scale)?;
        Ok(Self {
            scale,
            title,
            folder,
            small,
            plus,
            chevron,
        })
    }
}

fn create_icon_format(factory: &IDWriteFactory, size: f32) -> anyhow::Result<IDWriteTextFormat> {
    create_text_format(
        factory,
        "Segoe Fluent Icons",
        Some("Segoe MDL2 Assets"),
        size,
        DWRITE_FONT_WEIGHT_NORMAL,
        DWRITE_TEXT_ALIGNMENT_CENTER,
        false,
    )
}

pub(in crate::tab_overlay) fn create_text_format(
    factory: &IDWriteFactory,
    family: &str,
    fallback: Option<&str>,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    alignment: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
    ellipsis: bool,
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
    // SAFETY: `format` is a live interface; setters copy their arguments.
    unsafe {
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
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

pub(super) fn create_icon_bitmap(
    target: &ID2D1HwndRenderTarget,
    icon: &FolderIcon,
) -> anyhow::Result<ID2D1Bitmap> {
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
    let bitmap = unsafe {
        target.CreateBitmap(
            size,
            Some(icon.premultiplied_bgra().as_ptr().cast::<c_void>()),
            icon.width() * 4,
            &properties,
        )
    }?;
    Ok(bitmap)
}

/// Samples the Explorer titlebar background just below the native caption
/// buttons (the thin strip under minimise/maximise/close). Keeping this a
/// solid colour avoids a visible seam between our overlay and native caption
/// area when DWM picks a different backdrop tint for the small owned popup.
pub(in crate::tab_overlay) fn sample_titlebar_color(
    target: HWND,
    target_rect: RECT,
    view: PixelRect,
    scale: f32,
) -> Option<(u8, u8, u8)> {
    let width = target_rect.right - target_rect.left;
    let height = target_rect.bottom - target_rect.top;
    if width <= 0 || height <= 0 {
        return None;
    }
    let scale = scale.max(0.5);
    let sample_y = ((view.y - target_rect.top) as f32 + view.h as f32 - 4.0 * scale).round() as i32;
    let sample_y = sample_y.clamp(0, height - 1);
    let xs: Vec<i32> = [18.0f32, 26.0, 34.0]
        .into_iter()
        .map(|offset| width - (offset * scale).round() as i32)
        .filter(|x| *x >= 0 && *x < width)
        .collect();
    if xs.is_empty() {
        return None;
    }
    // SAFETY: all GDI objects are created and released in this scope; the
    // target handle is a live Explorer window during the PrintWindow call.
    unsafe {
        let screen = GetDC(None);
        if screen.0.is_null() {
            return None;
        }
        let memory = CreateCompatibleDC(Some(screen));
        if memory.0.is_null() {
            let _ = ReleaseDC(None, screen);
            return None;
        }
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        if bitmap.0.is_null() {
            let _ = DeleteDC(memory);
            let _ = ReleaseDC(None, screen);
            return None;
        }
        let old = SelectObject(memory, HGDIOBJ(bitmap.0));
        let printed = PrintWindow(target, memory, PRINT_WINDOW_FLAGS(2)).as_bool();
        let mut sums = (0u32, 0u32, 0u32);
        let mut count = 0u32;
        if printed {
            for x in xs {
                let color = GetPixel(memory, x, sample_y);
                if color.0 != u32::MAX {
                    sums.0 += color.0 & 0xFF;
                    sums.1 += (color.0 >> 8) & 0xFF;
                    sums.2 += (color.0 >> 16) & 0xFF;
                    count += 1;
                }
            }
        }
        let _ = SelectObject(memory, old);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(memory);
        let _ = ReleaseDC(None, screen);
        Some((
            sums.0.checked_div(count)? as u8,
            sums.1.checked_div(count)? as u8,
            sums.2.checked_div(count)? as u8,
        ))
    }
}
